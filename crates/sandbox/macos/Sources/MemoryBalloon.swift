import Foundation
import Virtualization

/// Snapshot of guest Linux `/proc/meminfo` memory counters (in KiB).
struct GuestMemoryStats: Sendable, Equatable {
    let totalKiB: UInt64
    let availableKiB: UInt64
}

/// Host macOS memory pressure level observed by `DispatchSourceMemoryPressure`.
enum HostMemoryPressure: Sendable, Equatable {
    case normal
    case warning
    case critical
}

/// Pure, testable decision policy for Apple `VZVirtioTraditionalMemoryBalloonDevice`
/// target sizing: expands immediately when guest needs memory, reclaims gently
/// after an idle cooldown or immediately under macOS memory pressure.
struct MemoryBalloonPolicy {
    static let stepBytes: UInt64 = 64 * 1024 * 1024
    static let expandHysteresisBytes: UInt64 = 128 * 1024 * 1024
    static let shrinkHysteresisBytes: UInt64 = 256 * 1024 * 1024
    static let minHeadroomBytes: UInt64 = 512 * 1024 * 1024
    static let shrinkCooldownSecs: TimeInterval = 20
    static let statsStaleAfterSecs: TimeInterval = 35

    /// Return `stats` only while it is younger than `maxAge`, otherwise `nil`
    /// so the policy falls back to safe no-telemetry caps instead of pinning
    /// the VM at a stale low-demand allocation.
    static func freshGuestStats(
        _ stats: GuestMemoryStats?,
        recordedAt: Date?,
        now: Date,
        maxAge: TimeInterval = statsStaleAfterSecs
    ) -> GuestMemoryStats? {
        guard let stats, let recordedAt, now.timeIntervalSince(recordedAt) < maxAge else { return nil }
        return stats
    }

    let minBytes: UInt64
    let maxBytes: UInt64

    /// Compute the next `targetVirtualMachineMemorySize` (or `nil` when current
    /// target should remain unchanged to avoid balloon thrashing).
    func nextTarget(
        currentBytes: UInt64,
        pressure: HostMemoryPressure,
        guest: GuestMemoryStats?,
        surplusDuration: TimeInterval
    ) -> UInt64? {
        let activeBytes = guest.map { boundedActiveBytes($0) }
        let cap = pressureCap(pressure: pressure, activeBytes: activeBytes)
        let rawDesired: UInt64
        if let active = activeBytes {
            let headroom = max(Self.minHeadroomBytes, active / 3)
            let needed = saturatingAdd(active, headroom)
            rawDesired = min(cap, max(minBytes, needed))
        } else {
            rawDesired = cap
        }
        let desired = clampAligned(rawDesired)

        // Expand immediately whenever guest demand or recovered pressure warrants it.
        if desired > currentBytes {
            if desired - currentBytes >= Self.expandHysteresisBytes || desired == maxBytes {
                return desired
            }
            return nil
        }

        // Shrink immediately under host memory pressure; wait for cooldown when idle.
        if desired < currentBytes {
            let underPressure = pressure != .normal
            let drop = currentBytes - desired
            if underPressure && drop >= Self.stepBytes {
                return desired
            }
            if drop >= Self.shrinkHysteresisBytes && surplusDuration >= Self.shrinkCooldownSecs {
                return desired
            }
        }
        return nil
    }

    /// Safely convert guest-reported KiB counters without trapping on hostile
    /// or out-of-range values from an untrusted guest.
    private func boundedActiveBytes(_ g: GuestMemoryStats) -> UInt64 {
        let maxKiB = maxBytes / 1024
        let totalKiB = min(g.totalKiB, maxKiB)
        let availKiB = min(g.availableKiB, totalKiB)
        return (totalKiB - availKiB) * 1024
    }

    private func pressureCap(pressure: HostMemoryPressure, activeBytes: UInt64?) -> UInt64 {
        switch pressure {
        case .normal:
            return maxBytes
        case .warning:
            let half = max(minBytes, maxBytes / 2)
            if let active = activeBytes {
                let withHeadroom = saturatingAdd(active, 512 * 1024 * 1024)
                return min(maxBytes, max(minBytes, min(half, withHeadroom)))
            }
            return half
        case .critical:
            if let active = activeBytes {
                let withHeadroom = saturatingAdd(active, 256 * 1024 * 1024)
                return min(max(minBytes, maxBytes / 2), max(minBytes, withHeadroom))
            }
            return minBytes
        }
    }

    private func saturatingAdd(_ a: UInt64, _ b: UInt64) -> UInt64 {
        let (sum, overflow) = a.addingReportingOverflow(b)
        return overflow ? UInt64.max : sum
    }

    private func clampAligned(_ bytes: UInt64) -> UInt64 {
        let clamped = min(maxBytes, max(minBytes, bytes))
        let padded = saturatingAdd(clamped, Self.stepBytes - 1)
        let rounded = (padded / Self.stepBytes) * Self.stepBytes
        return min(maxBytes, max(minBytes, rounded))
    }
}

/// Supervises a running VM's `VZVirtioTraditionalMemoryBalloonDevice` in
/// response to macOS memory pressure events and guest `/proc/meminfo` reports.
final class MemoryBalloonController: @unchecked Sendable {
    private let policy: MemoryBalloonPolicy
    private let vmQueue: DispatchQueue
    private weak var vm: VZVirtualMachine?
    private weak var balloon: VZVirtioTraditionalMemoryBalloonDevice?
    private let state: VmState

    private let lock = NSLock()
    private var pressure: HostMemoryPressure = .normal
    private var guestStats: GuestMemoryStats?
    private var guestStatsAt: Date?
    private var currentTargetBytes: UInt64
    private var surplusSince: Date?
    private var pressureSource: DispatchSourceMemoryPressure?
    private var staleTimer: DispatchSourceTimer?
    private var running = false
    private var targetSeq: UInt64 = 0

    init(
        vm: VZVirtualMachine,
        balloon: VZVirtioTraditionalMemoryBalloonDevice,
        minBytes: UInt64,
        maxBytes: UInt64,
        vmQueue: DispatchQueue,
        state: VmState
    ) {
        self.policy = MemoryBalloonPolicy(minBytes: minBytes, maxBytes: maxBytes)
        self.vm = vm
        self.balloon = balloon
        self.vmQueue = vmQueue
        self.state = state
        self.currentTargetBytes = maxBytes
        state.setTargetMemoryMiB(maxBytes / (1024 * 1024))
    }

    /// Start observing macOS memory pressure and telemetry staleness once running.
    func start() {
        let queue = DispatchQueue.global(qos: .utility)
        let source = DispatchSource.makeMemoryPressureSource(
            eventMask: [.normal, .warning, .critical],
            queue: queue
        )
        source.setEventHandler { [weak self] in
            self?.handlePressureEvent()
        }
        let timer = DispatchSource.makeTimerSource(queue: queue)
        timer.schedule(deadline: .now() + 15, repeating: 15, leeway: .seconds(2))
        timer.setEventHandler { [weak self] in
            self?.handleStaleCheck()
        }
        lock.lock()
        guard pressureSource == nil else { lock.unlock(); return }
        running = true
        pressureSource = source
        staleTimer = timer
        lock.unlock()
        source.resume()
        timer.resume()
    }

    func stop() {
        lock.lock()
        running = false
        let src = pressureSource
        let timer = staleTimer
        pressureSource = nil
        staleTimer = nil
        lock.unlock()
        src?.cancel()
        timer?.cancel()
    }

    func updateGuestStats(_ stats: GuestMemoryStats) {
        lock.lock()
        guard running else { lock.unlock(); return }
        let now = Date()
        guestStats = stats
        guestStatsAt = now
        if let target = evaluateLocked(now: now) {
            enqueueTargetLocked(target)
        }
        lock.unlock()
    }

    private func handleStaleCheck() {
        lock.lock()
        guard running else { lock.unlock(); return }
        let now = Date()
        if guestStats != nil,
           MemoryBalloonPolicy.freshGuestStats(guestStats, recordedAt: guestStatsAt, now: now) == nil {
            guestStats = nil
            guestStatsAt = nil
            if let target = evaluateLocked(now: now) {
                enqueueTargetLocked(target)
            }
        }
        lock.unlock()
    }

    private func handlePressureEvent() {
        lock.lock()
        guard running, let event = pressureSource?.data else { lock.unlock(); return }
        if event.contains(.critical) {
            pressure = .critical
        } else if event.contains(.warning) {
            pressure = .warning
        } else {
            pressure = .normal
        }
        if let target = evaluateLocked(now: Date()) {
            enqueueTargetLocked(target)
        }
        lock.unlock()
    }

    private func evaluateLocked(now: Date) -> UInt64? {
        let freshStats = MemoryBalloonPolicy.freshGuestStats(guestStats, recordedAt: guestStatsAt, now: now)
        if freshStats == nil {
            guestStats = nil
            guestStatsAt = nil
        }
        // Track how long guest has had reclaimable surplus before shrinking.
        let instantCheck = policy.nextTarget(
            currentBytes: currentTargetBytes,
            pressure: pressure,
            guest: freshStats,
            surplusDuration: MemoryBalloonPolicy.shrinkCooldownSecs
        )
        if let candidate = instantCheck, candidate < currentTargetBytes, pressure == .normal {
            if surplusSince == nil {
                surplusSince = now
            }
        } else {
            surplusSince = nil
        }
        let elapsed = surplusSince.map { now.timeIntervalSince($0) } ?? 0
        guard let next = policy.nextTarget(
            currentBytes: currentTargetBytes,
            pressure: pressure,
            guest: freshStats,
            surplusDuration: elapsed
        ) else {
            return nil
        }
        currentTargetBytes = next
        surplusSince = nil
        return next
    }

    private func enqueueTargetLocked(_ targetBytes: UInt64) {
        targetSeq &+= 1
        let seq = targetSeq
        vmQueue.async { [weak self] in
            guard let self else { return }
            self.lock.lock()
            let current = self.running && self.targetSeq == seq
            self.lock.unlock()
            guard current, let vm = self.vm, vm.state == .running, let dev = self.balloon else { return }
            dev.targetVirtualMachineMemorySize = targetBytes
            self.state.setTargetMemoryMiB(targetBytes / (1024 * 1024))
        }
    }
}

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
        let cap = pressureCap(pressure: pressure, guest: guest)
        let rawDesired: UInt64
        if let g = guest {
            let totalBytes = g.totalKiB * 1024
            let availBytes = min(g.availableKiB * 1024, totalBytes)
            let activeBytes = totalBytes - availBytes
            let headroom = max(Self.minHeadroomBytes, activeBytes / 3)
            rawDesired = min(cap, max(minBytes, activeBytes + headroom))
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

    private func pressureCap(pressure: HostMemoryPressure, guest: GuestMemoryStats?) -> UInt64 {
        switch pressure {
        case .normal:
            return maxBytes
        case .warning:
            let half = max(minBytes, maxBytes / 2)
            if let g = guest {
                let active = (g.totalKiB - min(g.availableKiB, g.totalKiB)) * 1024
                return min(maxBytes, max(minBytes, min(half, active + 512 * 1024 * 1024)))
            }
            return half
        case .critical:
            if let g = guest {
                let active = (g.totalKiB - min(g.availableKiB, g.totalKiB)) * 1024
                return min(max(minBytes, maxBytes / 2), max(minBytes, active + 256 * 1024 * 1024))
            }
            return minBytes
        }
    }

    private func clampAligned(_ bytes: UInt64) -> UInt64 {
        let clamped = min(maxBytes, max(minBytes, bytes))
        let rounded = ((clamped + Self.stepBytes - 1) / Self.stepBytes) * Self.stepBytes
        return min(maxBytes, max(minBytes, rounded))
    }
}

/// Supervises a running VM's `VZVirtioTraditionalMemoryBalloonDevice` in
/// response to macOS memory pressure events and guest `/proc/meminfo` reports.
final class MemoryBalloonController: @unchecked Sendable {
    private let policy: MemoryBalloonPolicy
    private let vmQueue: DispatchQueue
    private weak var balloon: VZVirtioTraditionalMemoryBalloonDevice?
    private let state: VmState

    private let lock = NSLock()
    private var pressure: HostMemoryPressure = .normal
    private var guestStats: GuestMemoryStats?
    private var currentTargetBytes: UInt64
    private var surplusSince: Date?
    private var pressureSource: DispatchSourceMemoryPressure?
    private var running = true

    init(
        balloon: VZVirtioTraditionalMemoryBalloonDevice,
        minBytes: UInt64,
        maxBytes: UInt64,
        vmQueue: DispatchQueue,
        state: VmState
    ) {
        self.policy = MemoryBalloonPolicy(minBytes: minBytes, maxBytes: maxBytes)
        self.balloon = balloon
        self.vmQueue = vmQueue
        self.state = state
        self.currentTargetBytes = maxBytes
        state.setTargetMemoryMiB(maxBytes / (1024 * 1024))
    }

    func start() {
        let source = DispatchSource.makeMemoryPressureSource(
            eventMask: [.normal, .warning, .critical],
            queue: DispatchQueue.global(qos: .utility)
        )
        source.setEventHandler { [weak self, weak source] in
            guard let self, let event = source?.data else { return }
            let level: HostMemoryPressure
            if event.contains(.critical) {
                level = .critical
            } else if event.contains(.warning) {
                level = .warning
            } else {
                level = .normal
            }
            self.onPressureChange(level)
        }
        source.resume()
        lock.lock()
        pressureSource = source
        lock.unlock()
    }

    func stop() {
        lock.lock()
        running = false
        pressureSource?.cancel()
        pressureSource = nil
        lock.unlock()
    }

    func updateGuestStats(_ stats: GuestMemoryStats) {
        lock.lock()
        guard running else { lock.unlock(); return }
        guestStats = stats
        let now = Date()
        let next = evaluateLocked(now: now)
        lock.unlock()
        if let target = next {
            applyTarget(target)
        }
    }

    private func onPressureChange(_ level: HostMemoryPressure) {
        lock.lock()
        guard running else { lock.unlock(); return }
        pressure = level
        let next = evaluateLocked(now: Date())
        lock.unlock()
        if let target = next {
            applyTarget(target)
        }
    }

    private func evaluateLocked(now: Date) -> UInt64? {
        // Track how long guest has had reclaimable surplus before shrinking.
        let instantCheck = policy.nextTarget(
            currentBytes: currentTargetBytes,
            pressure: pressure,
            guest: guestStats,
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
            guest: guestStats,
            surplusDuration: elapsed
        ) else {
            return nil
        }
        currentTargetBytes = next
        surplusSince = nil
        return next
    }

    private func applyTarget(_ targetBytes: UInt64) {
        vmQueue.async { [weak self] in
            guard let self, let dev = self.balloon else { return }
            dev.targetVirtualMachineMemorySize = targetBytes
            self.state.setTargetMemoryMiB(targetBytes / (1024 * 1024))
        }
    }
}

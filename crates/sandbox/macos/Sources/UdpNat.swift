import Darwin
import Foundation

/// Descriptor-budgeted host-side UDP NAT table with periodic idle pruning so
/// guest UDP traffic can never exhaust the supervisor's `RLIMIT_NOFILE` budget
/// or starve `ControlServer.accept()`.
final class UdpNat {
    struct Key: Hashable {
        let guestPort: UInt16
        let dstIp: UInt32
        let dstPort: UInt16
    }

    private final class Flow {
        let fd: Int32
        var source: DispatchSourceRead?
        var lastSeen = Date()
        init(fd: Int32) { self.fd = fd }
    }

    private struct PendingDatagram {
        let key: Key
        let body: [UInt8]
    }

    private enum SocketOpenResult {
        case opened(Int32)
        case fdExhausted
        case failed
    }

    private static let maxPendingRetries = 8
    private let queue: DispatchQueue
    private let maxFlows: Int
    private let openRawSocket: () -> Int32
    private let onReply: (UInt32, UInt16, UInt16, [UInt8]) -> Void
    private var flows: [Key: Flow] = [:]
    private var pendingRetries: [PendingDatagram] = []
    private var pendingClosures = 0
    private var isShutDown = false
    private var pruneTimer: DispatchSourceTimer?

    static func flowBudget(softNofileLimit: UInt64) -> Int {
        // Reserve 160 FDs for Virtualization.framework, control socket, vsock,
        // DNS proxy, and console logs; allocate 1/3 of remaining headroom to UDP (capped at 128).
        let reserved: UInt64 = 160
        guard softNofileLimit > reserved + 24 else { return 8 }
        return Int(min(128, (softNofileLimit - reserved) / 3))
    }

    private static func currentSoftNofileLimit() -> UInt64 {
        var lim = rlimit()
        guard getrlimit(RLIMIT_NOFILE, &lim) == 0 else { return 256 }
        return UInt64(lim.rlim_cur)
    }

    init(
        queue: DispatchQueue,
        openRawSocket: @escaping () -> Int32 = { Darwin.socket(AF_INET, SOCK_DGRAM, 0) },
        onReply: @escaping (UInt32, UInt16, UInt16, [UInt8]) -> Void
    ) {
        self.queue = queue
        self.maxFlows = Self.flowBudget(softNofileLimit: Self.currentSoftNofileLimit())
        self.openRawSocket = openRawSocket
        self.onReply = onReply
        let timer = DispatchSource.makeTimerSource(queue: queue)
        timer.schedule(deadline: .now() + 15, repeating: 15)
        timer.setEventHandler { [weak self] in _ = self?.pruneStale() }
        self.pruneTimer = timer
        timer.resume()
    }

    func shutdownAll() {
        isShutDown = true
        pendingRetries.removeAll()
        pruneTimer?.cancel()
        pruneTimer = nil
        closeFlows { _, _ in true }
    }

    func revokeBlocked(using activeFilter: IpFilter) {
        pendingRetries.removeAll { activeFilter.isBlocked($0.key.dstIp) }
        closeFlows { key, _ in activeFilter.isBlocked(key.dstIp) }
    }

    func forward(guestPort: UInt16, dstIp: UInt32, dstPort: UInt16, body: [UInt8]) {
        guard !isShutDown else { return }
        let key = Key(guestPort: guestPort, dstIp: dstIp, dstPort: dstPort)
        forward(key: key, body: body, allowDefer: true)
    }

    private func forward(key: Key, body: [UInt8], allowDefer: Bool) {
        if let existing = flows[key] {
            existing.lastSeen = Date()
            sendDatagram(fd: existing.fd, body: body)
            return
        }
        if flows.count >= maxFlows { _ = pruneStale() }
        guard flows.count < maxFlows else { return }
        switch openConnectedSocket(dstIp: key.dstIp, dstPort: key.dstPort) {
        case .opened(let fd):
            let created = registerFlow(key: key, fd: fd)
            sendDatagram(fd: created.fd, body: body)
        case .fdExhausted:
            guard allowDefer else { return }
            deferAfterFdReclamation(key: key, body: body)
        case .failed:
            return
        }
    }

    private func sendDatagram(fd: Int32, body: [UInt8]) {
        if body.isEmpty {
            var empty: UInt8 = 0
            _ = Darwin.send(fd, &empty, 0, 0)
        } else {
            _ = Darwin.send(fd, body, body.count, 0)
        }
    }

    private func registerFlow(key: Key, fd: Int32) -> Flow {
        let created = Flow(fd: fd)
        let src = DispatchSource.makeReadSource(fileDescriptor: fd, queue: queue)
        src.setCancelHandler { [weak self] in
            Darwin.close(fd)
            self?.handleFlowClosed()
        }
        created.source = src
        src.setEventHandler { [weak self] in
            guard let self else { return }
            var buf = [UInt8](repeating: 0, count: 65_507)
            let n = Darwin.recv(fd, &buf, buf.count, 0)
            if n >= 0 {
                created.lastSeen = Date()
                self.onReply(key.dstIp, key.dstPort, key.guestPort, n > 0 ? Array(buf[0..<n]) : [])
            }
        }
        flows[key] = created
        src.resume()
        return created
    }

    private func deferAfterFdReclamation(key: Key, body: [UInt8]) {
        guard pendingRetries.count < Self.maxPendingRetries else { return }
        if pendingClosures <= pendingRetries.count {
            _ = pruneStale()
        }
        if pendingClosures <= pendingRetries.count {
            _ = evictOldestIfNeeded()
        }
        // Maintain pendingRetries.count <= pendingClosures so every deferred
        // datagram is guaranteed a wakeup once a cancelled flow closes its fd.
        if pendingClosures > pendingRetries.count {
            pendingRetries.append(PendingDatagram(key: key, body: body))
        }
    }

    private func handleFlowClosed() {
        if pendingClosures > 0 { pendingClosures -= 1 }
        guard !isShutDown, !pendingRetries.isEmpty else { return }
        let item = pendingRetries.removeFirst()
        forward(key: item.key, body: item.body, allowDefer: false)
    }

    private func openConnectedSocket(dstIp: UInt32, dstPort: UInt16) -> SocketOpenResult {
        let fd = openRawSocket()
        if fd < 0 {
            return (errno == EMFILE || errno == ENFILE) ? .fdExhausted : .failed
        }
        let flags = fcntl(fd, F_GETFL, 0)
        _ = fcntl(fd, F_SETFL, flags | O_NONBLOCK)
        var peerAddr = sockaddr_in()
        peerAddr.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        peerAddr.sin_family = sa_family_t(AF_INET)
        peerAddr.sin_port = dstPort.bigEndian
        peerAddr.sin_addr = in_addr(s_addr: dstIp.bigEndian)
        let connected = withUnsafePointer(to: &peerAddr) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.connect(fd, $0, socklen_t(MemoryLayout<sockaddr_in>.size))
            }
        }
        guard connected == 0 else {
            Darwin.close(fd)
            return .failed
        }
        return .opened(fd)
    }

    @discardableResult
    private func pruneStale() -> Int {
        let cutoff = Date().addingTimeInterval(-60)
        return closeFlows { _, v in v.lastSeen < cutoff }
    }

    @discardableResult
    private func evictOldestIfNeeded() -> Bool {
        guard let oldest = flows.min(by: { $0.value.lastSeen < $1.value.lastSeen })?.key else { return false }
        if let v = flows.removeValue(forKey: oldest) {
            cancelFlow(v)
            return true
        }
        return false
    }

    private func cancelFlow(_ flow: Flow) {
        if let src = flow.source {
            flow.source = nil
            pendingClosures += 1
            src.cancel()
        } else {
            Darwin.close(flow.fd)
        }
    }

    @discardableResult
    private func closeFlows(where predicate: (Key, Flow) -> Bool) -> Int {
        var closed = 0
        for (k, v) in flows where predicate(k, v) {
            flows.removeValue(forKey: k)
            cancelFlow(v)
            closed += 1
        }
        return closed
    }

    static func runSelfTest(_ check: (Bool, String) -> Void) {
        let q = DispatchQueue(label: "yori.udpnat.selftest")
        let retried = DispatchSemaphore(value: 0)
        var firstFd: Int32 = -1
        var secondAttempts = 0
        var secondSucceededAfterClose = false
        let nat = UdpNat(queue: q, openRawSocket: {
            if firstFd < 0 {
                firstFd = Darwin.socket(AF_INET, SOCK_DGRAM, 0)
                return firstFd
            }
            secondAttempts += 1
            if Darwin.fcntl(firstFd, F_GETFD) != -1 {
                errno = EMFILE
                return -1
            }
            secondSucceededAfterClose = true
            retried.signal()
            return Darwin.socket(AF_INET, SOCK_DGRAM, 0)
        }) { _, _, _, _ in }
        q.sync {
            nat.forward(guestPort: 40001, dstIp: 0x7F00_0001, dstPort: 9, body: [1])
            nat.forward(guestPort: 40002, dstIp: 0x7F00_0001, dstPort: 9, body: [2])
        }
        let waited = retried.wait(timeout: .now() + 2.0)
        q.sync {
            check(waited == .success && secondAttempts == 2 && secondSucceededAfterClose, "UDP EMFILE retry must wait until evicted flow closes fd")
            check(nat.flows.count == 1 && nat.pendingRetries.isEmpty && nat.pendingClosures == 0, "deferred UDP retry must install replacement flow cleanly")
            nat.shutdownAll()
        }
        q.sync {}
    }
}

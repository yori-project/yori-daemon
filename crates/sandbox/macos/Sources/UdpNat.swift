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

    private let queue: DispatchQueue
    private let maxFlows: Int
    private let onReply: (UInt32, UInt16, UInt16, [UInt8]) -> Void
    private var flows: [Key: Flow] = [:]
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

    init(queue: DispatchQueue, onReply: @escaping (UInt32, UInt16, UInt16, [UInt8]) -> Void) {
        self.queue = queue
        self.maxFlows = Self.flowBudget(softNofileLimit: Self.currentSoftNofileLimit())
        self.onReply = onReply
        let timer = DispatchSource.makeTimerSource(queue: queue)
        timer.schedule(deadline: .now() + 15, repeating: 15)
        timer.setEventHandler { [weak self] in self?.pruneStale() }
        self.pruneTimer = timer
        timer.resume()
    }

    func shutdownAll() {
        pruneTimer?.cancel()
        pruneTimer = nil
        closeFlows { _, _ in true }
    }

    func revokeBlocked(using activeFilter: IpFilter) {
        closeFlows { key, _ in activeFilter.isBlocked(key.dstIp) }
    }

    func forward(guestPort: UInt16, dstIp: UInt32, dstPort: UInt16, body: [UInt8]) {
        let key = Key(guestPort: guestPort, dstIp: dstIp, dstPort: dstPort)
        let flow: Flow
        if let existing = flows[key] {
            flow = existing
            flow.lastSeen = Date()
        } else {
            guard let created = createFlow(key: key) else { return }
            flows[key] = created
            flow = created
        }
        if body.isEmpty {
            var empty: UInt8 = 0
            _ = Darwin.send(flow.fd, &empty, 0, 0)
        } else {
            _ = Darwin.send(flow.fd, body, body.count, 0)
        }
    }

    private func createFlow(key: Key) -> Flow? {
        if flows.count >= maxFlows { pruneStale() }
        guard flows.count < maxFlows else { return nil }
        guard let fd = openConnectedSocket(dstIp: key.dstIp, dstPort: key.dstPort) else { return nil }
        let created = Flow(fd: fd)
        let src = DispatchSource.makeReadSource(fileDescriptor: fd, queue: queue)
        src.setCancelHandler { Darwin.close(fd) }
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
        src.resume()
        return created
    }

    private func openConnectedSocket(dstIp: UInt32, dstPort: UInt16) -> Int32? {
        var fd = Darwin.socket(AF_INET, SOCK_DGRAM, 0)
        if fd < 0 && (errno == EMFILE || errno == ENFILE) {
            pruneStale()
            evictOldestIfNeeded()
            fd = Darwin.socket(AF_INET, SOCK_DGRAM, 0)
        }
        guard fd >= 0 else { return nil }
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
            return nil
        }
        return fd
    }

    private func pruneStale() {
        let cutoff = Date().addingTimeInterval(-60)
        closeFlows { _, v in v.lastSeen < cutoff }
    }

    private func evictOldestIfNeeded() {
        guard let oldest = flows.min(by: { $0.value.lastSeen < $1.value.lastSeen })?.key else { return }
        if let v = flows.removeValue(forKey: oldest) {
            if let src = v.source { src.cancel() } else { Darwin.close(v.fd) }
        }
    }

    private func closeFlows(where predicate: (Key, Flow) -> Bool) {
        for (k, v) in flows where predicate(k, v) {
            flows.removeValue(forKey: k)
            if let src = v.source { src.cancel() } else { Darwin.close(v.fd) }
        }
    }
}

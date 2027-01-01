import Darwin
import Foundation

/// Per-connection state, sequence tracking, and RFC 7323 window-scaling limits
/// for a single `TcpNat` flow.
final class TcpNatFlow {
    struct Key: Hashable {
        let guestPort: UInt16
        let dstIp: UInt32
        let dstPort: UInt16
    }

    static let hostWindowScale: UInt8 = 2
    static let maxHostSendQueue = 256 * 1024
    static let maxInFlight = 1024 * 1024

    let key: Key
    let guestIp: UInt32
    let fd: Int32
    var mss: Int
    var guestWindowScale: UInt8
    var hostWindowScale: UInt8
    var unackedSeq: UInt32
    var unacked = Data()
    /// Bytes from start of `unacked` already transmitted to the guest.
    var sendOffset: Int = 0
    var sendBlocked = false
    var dupAckCount = 0
    var lastFastRetransmitAt = Date.distantPast
    var lastSendAt = Date()
    var guestNextSeq: UInt32
    var guestWindow: UInt32 = 65535
    var connected = false
    var handshakeComplete = false
    var guestFin = false
    var guestFinAckSent = false
    var hostWriteShutdown = false
    var hostFin = false
    var hostFinAcked = false
    var hostEof = false
    var fdClosed = false
    private var pendingCancels = 0
    var closingDeadline: Date?
    var readSource: DispatchSourceRead?
    var readPaused = false
    var writeSource: DispatchSourceWrite?
    var pendingHostWrite = Data()
    var lastActivity = Date()

    var nextHostSeq: UInt32 { unackedSeq &+ UInt32(sendOffset) }

    var endpoints: TcpSegmentEndpoints {
        TcpSegmentEndpoints(srcIp: key.dstIp, dstIp: guestIp, srcPort: key.dstPort, dstPort: key.guestPort)
    }

    var targetBufferLimit: Int {
        min(Int(guestWindow), Self.maxInFlight)
    }

    var sendWindowLimit: Int {
        min(unacked.count, targetBufferLimit)
    }

    var advertisedWindow: UInt16 {
        let free = max(0, Self.maxHostSendQueue - pendingHostWrite.count)
        let scaled = free >> Int(hostWindowScale)
        return UInt16(min(scaled, 65535))
    }

    init(key: Key, guestIp: UInt32, fd: Int32, guestSynSeq: UInt32, opts: TcpSynOptions) {
        self.key = key
        self.guestIp = guestIp
        self.fd = fd
        self.mss = opts.mss
        self.guestWindowScale = opts.windowScale ?? 0
        self.hostWindowScale = opts.windowScale != nil ? Self.hostWindowScale : 0
        self.unackedSeq = UInt32.random(in: 1000...UInt32.max - 100_000)
        self.guestNextSeq = guestSynSeq &+ 1
    }

    func cancelReadSource() {
        if readPaused { readSource?.resume(); readPaused = false }
        guard let rs = readSource else { return }
        readSource = nil
        pendingCancels += 1
        rs.setCancelHandler { [self] in self.finishSourceCancel() }
        rs.cancel()
    }

    func cancelWriteSource() {
        guard let ws = writeSource else { return }
        writeSource = nil
        pendingCancels += 1
        ws.setCancelHandler { [self] in self.finishSourceCancel() }
        ws.cancel()
    }

    func releaseSocket() {
        guard !fdClosed else { return }
        fdClosed = true
        cancelReadSource()
        cancelWriteSource()
        if pendingCancels == 0 {
            Darwin.close(fd)
        }
    }

    private func finishSourceCancel() {
        pendingCancels -= 1
        if fdClosed && pendingCancels == 0 {
            Darwin.close(fd)
        }
    }

    var readyForClosingGrace: Bool {
        closingDeadline == nil && hostFin && hostFinAcked && guestFin && guestFinAckSent
            && unacked.isEmpty && pendingHostWrite.isEmpty
    }

    static func openNonBlockingSocket(dstIp: UInt32, dstPort: UInt16) -> Int32 {
        let fd = Darwin.socket(AF_INET, SOCK_STREAM, 0)
        guard fd >= 0 else { return -1 }
        let flags = fcntl(fd, F_GETFL, 0)
        _ = fcntl(fd, F_SETFL, flags | O_NONBLOCK)
        var one: Int32 = 1
        _ = setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &one, socklen_t(MemoryLayout<Int32>.size))
        var addr = sockaddr_in()
        addr.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        addr.sin_family = sa_family_t(AF_INET)
        addr.sin_port = dstPort.bigEndian
        addr.sin_addr = in_addr(s_addr: dstIp.bigEndian)
        let rc = withUnsafePointer(to: &addr) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.connect(fd, $0, socklen_t(MemoryLayout<sockaddr_in>.size))
            }
        }
        if rc != 0 && errno != EINPROGRESS {
            Darwin.close(fd)
            return -1
        }
        return fd
    }

    /// Count only flows that still hold an open host socket FD against `maxFlows`.
    static func activeSocketCount<S: Sequence>(in flows: S) -> Int where S.Element == TcpNatFlow {
        flows.reduce(0) { $0 + ($1.fdClosed ? 0 : 1) }
    }

    /// Key of the best closing-grace entry to evict when total table size hits its cap.
    static func oldestClosingGraceKey(in flows: [Key: TcpNatFlow], now: Date = Date()) -> Key? {
        if let expired = flows.first(where: { $0.value.fdClosed && ($0.value.closingDeadline ?? now) <= now }) {
            return expired.key
        }
        return flows
            .filter { $0.value.fdClosed }
            .min { ($0.value.closingDeadline ?? .distantPast) < ($1.value.closingDeadline ?? .distantPast) }?
            .key
    }

    static func flowBudget(softNofileLimit: UInt64) -> Int {
        // Reserve 160 FDs for VM, control socket, vsock, DNS proxy, and logs;
        // allocate 2/3 of remaining headroom to TCP (capped at 256) and 1/3 to UDP.
        let reserved: UInt64 = 160
        guard softNofileLimit > reserved + 24 else { return 16 }
        return Int(min(256, ((softNofileLimit - reserved) * 2) / 3))
    }

    static func currentSoftNofileLimit() -> UInt64 {
        var lim = rlimit()
        guard getrlimit(RLIMIT_NOFILE, &lim) == 0 else { return 256 }
        return UInt64(lim.rlim_cur)
    }
}

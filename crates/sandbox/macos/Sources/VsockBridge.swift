import Darwin
import Foundation
import Virtualization

/// Bridges VirtioVsock ports 4710 (QUIC UDP tunnel to guest `yori-daemon`) and
/// 4711 (control channel delegated to `VsockControlChannel`).
///
/// Security invariant:
/// - Guest UDP replies are ONLY forwarded back to host loopback ports that
///   recently sent a packet into this bridge (`activeClients`), preventing a
///   compromised guest from probing unrelated host loopback UDP services.
final class VsockBridge: NSObject, VZVirtioSocketListenerDelegate, @unchecked Sendable {
    static let quicPort: UInt32 = 4710
    static let controlPort: UInt32 = 4711
    private static let maxDatagram = 65_507
    private static let clientPortTtl: TimeInterval = 120
    private static let maxTrackedClients = 512

    private let state: VmState
    private let control: VsockControlChannel
    private let udpFd: Int32
    let udpPort: UInt16

    private let quicLock = NSLock()
    private let quicWriteLock = NSLock()
    private var quicConn: VZVirtioSocketConnection?
    private var quicWriteFd: Int32 = -1

    private let clientsLock = NSLock()
    private var activeClients: [UInt16: Date] = [:]

    private let udpReadQueue = DispatchQueue(label: "yori.vm.vsock.udp")
    private var running = true

    init(state: VmState, onMemStats: (@Sendable (GuestMemoryStats) -> Void)? = nil) throws {
        self.state = state
        self.control = VsockControlChannel(state: state, onMemStats: onMemStats)
        let fd = Darwin.socket(AF_INET, SOCK_DGRAM, 0)
        guard fd >= 0 else {
            throw NSError(domain: "VsockBridge", code: Int(errno), userInfo: [NSLocalizedDescriptionKey: "UDP socket failed"])
        }
        var addr = sockaddr_in()
        addr.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        addr.sin_family = sa_family_t(AF_INET)
        addr.sin_port = 0
        addr.sin_addr = in_addr(s_addr: inet_addr("127.0.0.1"))
        let bindRes = withUnsafePointer(to: &addr) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.bind(fd, $0, socklen_t(MemoryLayout<sockaddr_in>.size))
            }
        }
        guard bindRes == 0 else {
            Darwin.close(fd)
            throw NSError(domain: "VsockBridge", code: Int(errno), userInfo: [NSLocalizedDescriptionKey: "UDP bind failed"])
        }
        var bound = sockaddr_in()
        var len = socklen_t(MemoryLayout<sockaddr_in>.size)
        _ = withUnsafeMutablePointer(to: &bound) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.getsockname(fd, $0, &len)
            }
        }
        self.udpFd = fd
        self.udpPort = UInt16(bigEndian: bound.sin_port)
        super.init()
        state.setUdpPort(self.udpPort)
        startUdpReadLoop()
    }

    func attach(to socketDevice: VZVirtioSocketDevice) {
        let quicListener = VZVirtioSocketListener()
        quicListener.delegate = self
        socketDevice.setSocketListener(quicListener, forPort: Self.quicPort)

        let ctrlListener = VZVirtioSocketListener()
        ctrlListener.delegate = self
        socketDevice.setSocketListener(ctrlListener, forPort: Self.controlPort)
    }

    func shutdown() {
        running = false
        Darwin.close(udpFd)
        quicLock.lock()
        let oldConn = quicConn
        let oldFd = quicWriteFd
        quicConn = nil
        quicWriteFd = -1
        quicLock.unlock()
        if oldFd >= 0 {
            Darwin.shutdown(oldFd, SHUT_RDWR)
        }
        if let oldConn {
            DispatchQueue.global(qos: .utility).async { [weak self] in
                guard let self else { oldConn.close(); return }
                self.quicWriteLock.lock()
                oldConn.close()
                self.quicWriteLock.unlock()
            }
        }
        control.shutdown()
    }

    func requestGuestShutdown() {
        control.requestGuestShutdown()
    }

    func cloneProject(projectName: String, bundlePath: String, isGit: Bool, expectedPubkey: String? = nil) -> GuestCloneReply {
        control.cloneProject(projectName: projectName, bundlePath: bundlePath, isGit: isGit, expectedPubkey: expectedPubkey)
    }

    func listener(
        _ listener: VZVirtioSocketListener,
        shouldAcceptNewConnection connection: VZVirtioSocketConnection,
        from socketDevice: VZVirtioSocketDevice
    ) -> Bool {
        if connection.destinationPort == Self.quicPort {
            acceptQuicConnection(connection)
            return true
        }
        if connection.destinationPort == Self.controlPort {
            control.acceptConnection(connection)
            return true
        }
        return false
    }

    private func recordActiveClient(_ port: UInt16) {
        let now = Date()
        clientsLock.lock()
        defer { clientsLock.unlock() }
        if activeClients.count >= Self.maxTrackedClients {
            let cutoff = now.addingTimeInterval(-Self.clientPortTtl)
            activeClients = activeClients.filter { $0.value >= cutoff }
        }
        activeClients[port] = now
    }

    private func isActiveClient(_ port: UInt16) -> Bool {
        let now = Date()
        clientsLock.lock()
        defer { clientsLock.unlock() }
        guard let seen = activeClients[port] else { return false }
        if now.timeIntervalSince(seen) > Self.clientPortTtl {
            activeClients.removeValue(forKey: port)
            return false
        }
        return true
    }

    private func acceptQuicConnection(_ connection: VZVirtioSocketConnection) {
        let fd = connection.fileDescriptor
        var tv = timeval(tv_sec: 1, tv_usec: 0)
        _ = setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &tv, socklen_t(MemoryLayout<timeval>.size))

        quicLock.lock()
        let oldConn = quicConn
        let oldFd = quicWriteFd
        quicConn = connection
        quicWriteFd = fd
        quicLock.unlock()

        if oldFd >= 0 {
            Darwin.shutdown(oldFd, SHUT_RDWR)
        }
        if let oldConn {
            DispatchQueue.global(qos: .utility).async { [weak self] in
                guard let self else { oldConn.close(); return }
                self.quicWriteLock.lock()
                oldConn.close()
                self.quicWriteLock.unlock()
            }
        }

        DispatchQueue.global(qos: .userInteractive).async { [weak self] in
            self?.pumpVsockToUdp(fd: fd, conn: connection)
        }
    }

    private func startUdpReadLoop() {
        udpReadQueue.async { [weak self] in
            guard let self else { return }
            var buf = [UInt8](repeating: 0, count: Self.maxDatagram)
            var peer = sockaddr_in()
            while self.running {
                var peerLen = socklen_t(MemoryLayout<sockaddr_in>.size)
                let n = withUnsafeMutablePointer(to: &peer) { ptr in
                    ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { sa in
                        Darwin.recvfrom(self.udpFd, &buf, buf.count, 0, sa, &peerLen)
                    }
                }
                if n <= 0 {
                    if !self.running { break }
                    continue
                }
                guard peer.sin_addr.s_addr == inet_addr("127.0.0.1") else { continue }
                let clientPort = UInt16(bigEndian: peer.sin_port)
                guard clientPort != 0, clientPort != self.udpPort else { continue }
                self.recordActiveClient(clientPort)
                self.sendFramedToGuest(clientPort: clientPort, payload: buf, count: n)
            }
        }
    }

    private func sendFramedToGuest(clientPort: UInt16, payload: [UInt8], count: Int) {
        guard count <= Self.maxDatagram else { return }
        var frame = [UInt8](repeating: 0, count: 4 + count)
        frame[0] = UInt8(clientPort >> 8)
        frame[1] = UInt8(clientPort & 0xFF)
        frame[2] = UInt8((count >> 8) & 0xFF)
        frame[3] = UInt8(count & 0xFF)
        frame.replaceSubrange(4..<(4 + count), with: payload[0..<count])

        quicWriteLock.lock()
        defer { quicWriteLock.unlock() }
        quicLock.lock()
        let activeConn = quicConn
        let fd = quicWriteFd
        quicLock.unlock()
        guard let activeConn, fd >= 0 else { return }
        if !writeAll(fd: fd, bytes: frame) {
            // Partial frame write desynchronizes stream framing; detach and
            // tear down the vsock stream so the guest reconnects cleanly.
            quicLock.lock()
            if quicConn === activeConn {
                quicConn = nil
                quicWriteFd = -1
            }
            quicLock.unlock()
            Darwin.shutdown(fd, SHUT_RDWR)
            activeConn.close()
        }
    }

    private func pumpVsockToUdp(fd: Int32, conn: VZVirtioSocketConnection) {
        var hdr = [UInt8](repeating: 0, count: 4)
        var body = [UInt8](repeating: 0, count: Self.maxDatagram)
        while running {
            guard readExact(fd: fd, into: &hdr, count: 4) else { break }
            let clientPort = (UInt16(hdr[0]) << 8) | UInt16(hdr[1])
            let payloadLen = (Int(hdr[2]) << 8) | Int(hdr[3])
            guard payloadLen > 0, payloadLen <= Self.maxDatagram else { break }
            guard readExact(fd: fd, into: &body, count: payloadLen) else { break }
            // Security: drop any guest packet targeting a port that has no active host flow.
            guard isActiveClient(clientPort) else { continue }

            var dst = sockaddr_in()
            dst.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
            dst.sin_family = sa_family_t(AF_INET)
            dst.sin_port = clientPort.bigEndian
            dst.sin_addr = in_addr(s_addr: inet_addr("127.0.0.1"))
            _ = withUnsafePointer(to: &dst) { ptr in
                ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { sa in
                    Darwin.sendto(self.udpFd, body, payloadLen, 0, sa, socklen_t(MemoryLayout<sockaddr_in>.size))
                }
            }
        }
        quicLock.lock()
        if quicConn === conn {
            quicConn = nil
            quicWriteFd = -1
        }
        quicLock.unlock()
    }
}

func writeAll(fd: Int32, bytes: [UInt8]) -> Bool {
    bytes.withUnsafeBytes { raw in
        writeAllPtr(fd: fd, base: raw.baseAddress!, count: bytes.count)
    }
}

func writeAllPtr(fd: Int32, base: UnsafeRawPointer, count: Int) -> Bool {
    var offset = 0
    while offset < count {
        let written = Darwin.write(fd, base.advanced(by: offset), count - offset)
        if written <= 0 {
            if errno == EINTR { continue }
            return false
        }
        offset += written
    }
    return true
}

func readExact(fd: Int32, into buf: inout [UInt8], count: Int) -> Bool {
    var offset = 0
    while offset < count {
        let n = buf.withUnsafeMutableBytes { raw in
            Darwin.read(fd, raw.baseAddress!.advanced(by: offset), count - offset)
        }
        if n <= 0 {
            if n < 0 && errno == EINTR { continue }
            return false
        }
        offset += n
    }
    return true
}

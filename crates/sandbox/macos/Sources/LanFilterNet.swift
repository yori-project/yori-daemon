import Darwin
import Foundation
import Network

/// Host-side userspace Ethernet switch + NAT attached to Apple
/// `VZFileHandleNetworkDeviceAttachment`. Allows full internet access while
/// strictly blocking the Mac host and local network subnets.
final class LanFilterNet: @unchecked Sendable {
    static let gatewayIp: UInt32 = 0x0ACC_0001 // 10.204.0.1
    static let guestIp: UInt32 = 0x0ACC_0002   // 10.204.0.2
    static let netmask: UInt32 = 0xFFFF_FF00   // 255.255.255.0
    static let virtualNicMtu = 1500
    static let gatewayMac: [UInt8] = [0x02, 0x59, 0x4F, 0x52, 0x49, 0x01]

    private let hostFd: Int32
    let guestFileHandle: FileHandle
    private let queue = DispatchQueue(label: "yori.vm.lanfilter")
    private let filterLock = NSLock()
    private var filter = IpFilter()
    private var cachedResolvers: [String] = []
    private var filterRevision: UInt64 = 0
    private let pathMonitor = NWPathMonitor()
    private var guestMac: [UInt8] = [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]
    private var ipId: UInt16 = 1
    private var readSource: DispatchSourceRead?
    private var isShutDown = false
    private var routeFd: Int32 = -1
    private var routeSource: DispatchSourceRead?
    private var routeTimer: DispatchSourceTimer?
    private var tcpNat: TcpNat!
    private var dnsProxy: DnsProxy!
    private var udpFlows: [UdpKey: UdpFlow] = [:]

    private struct UdpKey: Hashable {
        let guestPort: UInt16
        let dstIp: UInt32
        let dstPort: UInt16
    }

    private final class UdpFlow {
        let fd: Int32
        var source: DispatchSourceRead?
        var lastSeen = Date()
        init(fd: Int32) { self.fd = fd }
    }

    init() throws {
        var pair: [Int32] = [-1, -1]
        guard socketpair(AF_UNIX, SOCK_DGRAM, 0, &pair) == 0 else {
            throw NSError(domain: "LanFilterNet", code: Int(errno), userInfo: [NSLocalizedDescriptionKey: "socketpair failed"])
        }
        var bufSize: Int32 = 4 * 1024 * 1024
        for fd in pair {
            _ = setsockopt(fd, SOL_SOCKET, SO_SNDBUF, &bufSize, socklen_t(MemoryLayout<Int32>.size))
            _ = setsockopt(fd, SOL_SOCKET, SO_RCVBUF, &bufSize, socklen_t(MemoryLayout<Int32>.size))
        }
        let flags = fcntl(pair[0], F_GETFL, 0)
        _ = fcntl(pair[0], F_SETFL, flags | O_NONBLOCK)
        self.hostFd = pair[0]
        self.guestFileHandle = FileHandle(fileDescriptor: pair[1], closeOnDealloc: true)

        self.cachedResolvers = self.filter.allowedResolvers()
        self.tcpNat = TcpNat(queue: queue, filterProvider: { [weak self] in self?.snapshotFilter().1 ?? IpFilter() }) { [weak self] srcIp, dstIp, proto, seg in
            self?.sendIpv4(srcIp: srcIp, dstIp: dstIp, proto: proto, payload: seg) ?? false
        }
        self.dnsProxy = DnsProxy(
            queue: queue,
            gatewayIp: Self.gatewayIp,
            guestIp: Self.guestIp,
            snapshotFilter: { [weak self] in self?.snapshotFilter() ?? (0, IpFilter()) },
            filterForRevision: { [weak self] rev in self?.filterIfRevisionMatches(rev) },
            sendUdp: { [weak self] srcIp, dstIp, srcPort, dstPort, body in
                self?.sendUdp(srcIp: srcIp, dstIp: dstIp, srcPort: srcPort, dstPort: dstPort, body: body)
            },
            sendIpPacket: { [weak self] srcIp, dstIp, proto, seg in
                self?.sendIpv4(srcIp: srcIp, dstIp: dstIp, proto: proto, payload: seg) ?? false
            }
        )
        pathMonitor.pathUpdateHandler = { [weak self] _ in
            self?.refreshFilter()
        }
        pathMonitor.start(queue: queue)
        startRouteMonitor()
        startReading()
    }

    func shutdown() {
        pathMonitor.cancel()
        queue.sync {
            guard !isShutDown else { return }
            isShutDown = true
            if let src = routeSource { routeSource = nil; routeFd = -1; src.cancel() }
            else if routeFd >= 0 { Darwin.close(routeFd); routeFd = -1 }
            routeTimer?.cancel(); routeTimer = nil
            tcpNat.shutdownAll()
            dnsProxy.revokeAllTcpSessions()
            closeUdpFlows { _, _ in true }
            if let src = readSource { readSource = nil; src.cancel() } else { Darwin.close(hostFd) }
        }
    }

    private func refreshFilter() {
        let next = IpFilter()
        let nextResolvers = next.allowedResolvers()
        filterLock.lock()
        let unchanged = (next == filter && nextResolvers == cachedResolvers)
        if !unchanged {
            filter = next
            cachedResolvers = nextResolvers
            filterRevision &+= 1
        }
        filterLock.unlock()
        guard !unchanged else { return }
        tcpNat.revokeBlockedFlows(using: next)
        revokeBlockedUdpFlows(using: next)
        dnsProxy.revokeAllTcpSessions()
    }

    private func startRouteMonitor() {
        let fd = Darwin.socket(PF_ROUTE, SOCK_RAW, 0)
        if fd >= 0 {
            let flags = fcntl(fd, F_GETFL, 0)
            _ = fcntl(fd, F_SETFL, flags | O_NONBLOCK)
            routeFd = fd
            let src = DispatchSource.makeReadSource(fileDescriptor: fd, queue: queue)
            src.setCancelHandler { Darwin.close(fd) }
            routeSource = src
            src.setEventHandler { [weak self] in
                guard let self else { return }
                var buf = [UInt8](repeating: 0, count: 4096)
                var sawEvent = false
                while Darwin.recv(fd, &buf, buf.count, 0) > 0 { sawEvent = true }
                if sawEvent { self.refreshFilter() }
            }
            src.resume()
        } else {
            // Fallback polling if PF_ROUTE is restricted so specific route
            // additions still refresh the filter even without a default-path change.
            let timer = DispatchSource.makeTimerSource(queue: queue)
            timer.schedule(deadline: .now() + 5, repeating: 5)
            timer.setEventHandler { [weak self] in self?.refreshFilter() }
            routeTimer = timer
            timer.resume()
        }
    }

    private func startReading() {
        let fd = hostFd
        let src = DispatchSource.makeReadSource(fileDescriptor: fd, queue: queue)
        src.setCancelHandler { Darwin.close(fd) }
        readSource = src
        src.setEventHandler { [weak self] in
            self?.drainFrames()
        }
        src.resume()
    }

    private func drainFrames() {
        var buf = [UInt8](repeating: 0, count: 65_536)
        var processed = 0
        while processed < 64 {
            let n = Darwin.recv(hostFd, &buf, buf.count, 0)
            if n <= 0 { return }
            handleEthernetFrame(Array(buf[0..<n]))
            processed += 1
        }
        queue.async { [weak self] in
            guard let self, self.readSource != nil else { return }
            self.drainFrames()
        }
    }

    private func handleEthernetFrame(_ frame: [UInt8]) {
        guard frame.count >= 14 else { return }
        guestMac = Array(frame[6..<12])
        let etherType = readU16(frame, 12)
        if etherType == 0x0806 {
            handleArp(Array(frame[14...]))
        } else if etherType == 0x0800 {
            handleIpv4(Array(frame[14...]))
        }
        // IPv6 (0x86DD) and all other ethertypes are dropped to prevent LAN bypass.
    }

    private func handleArp(_ arp: [UInt8]) {
        guard arp.count >= 28, readU16(arp, 6) == 1 else { return } // ARP Request
        let targetIp = readU32(arp, 24)
        guard targetIp == Self.gatewayIp else { return }
        var reply = [UInt8](repeating: 0, count: 42)
        reply.replaceSubrange(0..<6, with: arp[8..<14])
        reply.replaceSubrange(6..<12, with: Self.gatewayMac)
        writeU16(&reply, 12, 0x0806)
        writeU16(&reply, 14, 1); writeU16(&reply, 16, 0x0800)
        reply[18] = 6; reply[19] = 4; writeU16(&reply, 20, 2) // Reply
        reply.replaceSubrange(22..<28, with: Self.gatewayMac)
        writeU32(&reply, 28, Self.gatewayIp)
        reply.replaceSubrange(32..<38, with: arp[8..<14])
        reply.replaceSubrange(38..<42, with: arp[14..<18])
        sendFrame(reply)
    }

    private func handleIpv4(_ pkt: [UInt8]) {
        guard pkt.count >= 20, (pkt[0] >> 4) == 4 else { return }
        let ihl = Int(pkt[0] & 0x0F) * 4
        let totalLen = min(Int(readU16(pkt, 2)), pkt.count)
        guard ihl >= 20, totalLen >= ihl else { return }
        // Drop fragmented IPv4 packets before transport parsing so fragment
        // payloads are never misinterpreted as independent L4 headers.
        let fragField = readU16(pkt, 6)
        guard (fragField & 0x3FFF) == 0 else { return }
        let proto = pkt[9]
        let srcIp = readU32(pkt, 12)
        let dstIp = readU32(pkt, 16)
        let payload = Array(pkt[ihl..<totalLen])

        switch proto {
        case 1: handleIcmp(srcIp: srcIp, dstIp: dstIp, icmp: payload)
        case 6:
            if dstIp == Self.gatewayIp && payload.count >= 4 && readU16(payload, 2) == 53 {
                dnsProxy.handleTcpSegment(tcp: payload)
            } else {
                tcpNat.handleSegment(guestIp: Self.guestIp, dstIp: dstIp, tcp: payload)
            }
        case 17: handleUdp(srcIp: srcIp, dstIp: dstIp, udp: payload)
        default: break
        }
    }

    private func handleIcmp(srcIp: UInt32, dstIp: UInt32, icmp: [UInt8]) {
        guard dstIp == Self.gatewayIp, icmp.count >= 8, icmp[0] == 8 else { return }
        var reply = icmp
        reply[0] = 0; reply[2] = 0; reply[3] = 0
        writeU16(&reply, 2, ipChecksum(reply[...]))
        sendIpv4(srcIp: Self.gatewayIp, dstIp: srcIp, proto: 1, payload: reply)
    }

    private func handleUdp(srcIp: UInt32, dstIp: UInt32, udp: [UInt8]) {
        guard udp.count >= 8 else { return }
        let srcPort = readU16(udp, 0)
        let dstPort = readU16(udp, 2)
        let len = Int(readU16(udp, 4))
        guard len >= 8, len <= udp.count else { return }
        let body = Array(udp[8..<len])

        if dstPort == 67 && srcPort == 68 {
            handleDhcp(body)
            return
        }
        if dstIp == Self.gatewayIp && dstPort == 53 {
            dnsProxy.handleUdpQuery(guestPort: srcPort, query: body)
            return
        }
        if filter.isBlocked(dstIp) { return }
        forwardUdp(guestPort: srcPort, dstIp: dstIp, dstPort: dstPort, body: body)
    }

    private func handleDhcp(_ req: [UInt8]) {
        guard req.count >= 244, req[0] == 1 else { return }
        let xid = Array(req[4..<8])
        let chaddr = Array(req[28..<34])
        var msgType: UInt8 = 1
        var i = 240
        while i + 2 < req.count {
            let opt = req[i]
            if opt == 255 { break }
            if opt == 0 { i += 1; continue }
            let l = Int(req[i + 1])
            if opt == 53 && l >= 1 && i + 2 < req.count { msgType = req[i + 2] }
            i += 2 + l
        }
        let replyType: UInt8 = (msgType == 1) ? 2 : 5 // OFFER or ACK
        var resp = [UInt8](repeating: 0, count: 300)
        resp[0] = 2; resp[1] = 1; resp[2] = 6
        resp.replaceSubrange(4..<8, with: xid)
        writeU32(&resp, 16, Self.guestIp)
        writeU32(&resp, 20, Self.gatewayIp)
        resp.replaceSubrange(28..<34, with: chaddr)
        resp[236] = 99; resp[237] = 130; resp[238] = 83; resp[239] = 99
        var o = 240
        let opts: [UInt8] = [
            53, 1, replyType,
            54, 4, 10, 204, 0, 1,
            51, 4, 0, 1, 81, 128,
            1, 4, 255, 255, 255, 0,
            3, 4, 10, 204, 0, 1,
            6, 4, 10, 204, 0, 1,
            255
        ]
        resp.replaceSubrange(o..<(o + opts.count), with: opts)
        o += opts.count
        sendUdp(srcIp: Self.gatewayIp, dstIp: 0xFFFF_FFFF, srcPort: 67, dstPort: 68, body: Array(resp[0..<o]))
    }

    private func snapshotFilter() -> (UInt64, IpFilter) {
        filterLock.lock(); defer { filterLock.unlock() }
        return (filterRevision, filter)
    }

    private func filterIfRevisionMatches(_ expected: UInt64) -> IpFilter? {
        filterLock.lock(); defer { filterLock.unlock() }
        return (filterRevision == expected) ? filter : nil
    }

    private func forwardUdp(guestPort: UInt16, dstIp: UInt32, dstPort: UInt16, body: [UInt8]) {
        let key = UdpKey(guestPort: guestPort, dstIp: dstIp, dstPort: dstPort)
        let flow: UdpFlow
        if let existing = udpFlows[key] {
            flow = existing
            flow.lastSeen = Date()
        } else {
            if udpFlows.count >= 256 { pruneStaleUdp() }
            guard udpFlows.count < 256 else { return }
            let fd = Darwin.socket(AF_INET, SOCK_DGRAM, 0)
            guard fd >= 0 else { return }
            let flags = fcntl(fd, F_GETFL, 0)
            _ = fcntl(fd, F_SETFL, flags | O_NONBLOCK)
            var peerAddr = sockaddr_in()
            peerAddr.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
            peerAddr.sin_family = sa_family_t(AF_INET)
            peerAddr.sin_port = dstPort.bigEndian
            peerAddr.sin_addr = in_addr(s_addr: dstIp.bigEndian)
            // Connect the UDP socket to the validated destination so the kernel
            // drops any datagrams from unrelated or blocked peers.
            let connected = withUnsafePointer(to: &peerAddr) {
                $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                    Darwin.connect(fd, $0, socklen_t(MemoryLayout<sockaddr_in>.size))
                }
            }
            guard connected == 0 else {
                Darwin.close(fd)
                return
            }
            let created = UdpFlow(fd: fd)
            let src = DispatchSource.makeReadSource(fileDescriptor: fd, queue: queue)
            let closeFd = fd
            src.setCancelHandler { Darwin.close(closeFd) }
            created.source = src
            src.setEventHandler { [weak self] in
                guard let self else { return }
                var buf = [UInt8](repeating: 0, count: 65_507)
                let n = Darwin.recv(fd, &buf, buf.count, 0)
                if n > 0 {
                    created.lastSeen = Date()
                    self.sendUdp(srcIp: dstIp, dstIp: Self.guestIp, srcPort: dstPort, dstPort: guestPort, body: Array(buf[0..<n]))
                }
            }
            src.resume()
            udpFlows[key] = created
            flow = created
        }
        _ = Darwin.send(flow.fd, body, body.count, 0)
    }

    private func revokeBlockedUdpFlows(using activeFilter: IpFilter) {
        closeUdpFlows { k, _ in activeFilter.isBlocked(k.dstIp) }
    }

    private func pruneStaleUdp() {
        let cutoff = Date().addingTimeInterval(-60)
        closeUdpFlows { _, v in v.lastSeen < cutoff }
    }

    private func closeUdpFlows(where predicate: (UdpKey, UdpFlow) -> Bool) {
        for (k, v) in udpFlows where predicate(k, v) {
            udpFlows.removeValue(forKey: k)
            if let src = v.source { src.cancel() } else { Darwin.close(v.fd) }
        }
    }

    private func sendUdp(srcIp: UInt32, dstIp: UInt32, srcPort: UInt16, dstPort: UInt16, body: [UInt8]) {
        var seg = [UInt8](repeating: 0, count: 8 + body.count)
        writeU16(&seg, 0, srcPort); writeU16(&seg, 2, dstPort); writeU16(&seg, 4, UInt16(seg.count))
        if !body.isEmpty { seg.replaceSubrange(8..<(8 + body.count), with: body) }
        let csum = transportChecksum(srcIp: srcIp, dstIp: dstIp, proto: 17, segment: seg)
        writeU16(&seg, 6, csum == 0 ? 0xFFFF : csum)
        sendIpv4(srcIp: srcIp, dstIp: dstIp, proto: 17, payload: seg)
    }

    @discardableResult
    private func sendIpv4(srcIp: UInt32, dstIp: UInt32, proto: UInt8, payload: [UInt8]) -> Bool {
        let total = 20 + payload.count
        var frame = [UInt8](repeating: 0, count: 14 + total)
        let dstMac = (dstIp == 0xFFFF_FFFF) ? [UInt8](repeating: 0xFF, count: 6) : guestMac
        frame.replaceSubrange(0..<6, with: dstMac); frame.replaceSubrange(6..<12, with: Self.gatewayMac)
        writeU16(&frame, 12, 0x0800)
        frame[14] = 0x45; writeU16(&frame, 16, UInt16(total))
        ipId &+= 1; writeU16(&frame, 18, ipId); writeU16(&frame, 20, 0x4000) // DF
        frame[22] = 64; frame[23] = proto
        writeU32(&frame, 26, srcIp); writeU32(&frame, 30, dstIp)
        writeU16(&frame, 24, ipChecksum(frame[14..<34]))
        if !payload.isEmpty { frame.replaceSubrange(34..<(34 + payload.count), with: payload) }
        return sendFrame(frame)
    }

    @discardableResult
    private func sendFrame(_ frame: [UInt8]) -> Bool {
        guard readSource != nil else { return false }
        return frame.withUnsafeBytes { Darwin.send(hostFd, $0.baseAddress!, frame.count, 0) } == frame.count
    }
}

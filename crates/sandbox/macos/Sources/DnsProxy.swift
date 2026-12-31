import Darwin
import Foundation

/// Bounded UDP and TCP DNS forwarder for `LanFilterNet` (`10.204.0.1:53`).
/// Evaluates every resolver selection and response against the live `IpFilter`
/// revision so network/VPN changes invalidate stale in-flight queries and
/// truncated UDP answers cleanly retry over TCP through the same policy.
final class DnsProxy: @unchecked Sendable {
    private static let maxInFlightDns = 64
    private static let maxTcpSessions = 32
    private static let maxTcpQueryBytes = 4096
    private static let maxTcpReplyBytes = 65_535
    private static let tcpSessionTimeout: TimeInterval = 5.0

    private let queue: DispatchQueue
    private let gatewayIp: UInt32
    private let guestIp: UInt32
    private let snapshotFilter: () -> (UInt64, IpFilter)
    private let filterForRevision: (UInt64) -> IpFilter?
    private let sendUdp: (UInt32, UInt32, UInt16, UInt16, [UInt8]) -> Void
    private let sendIpPacket: (UInt32, UInt32, UInt8, [UInt8]) -> Bool

    private var inFlightDns = 0
    private var tcpSessions: [UInt16: TcpDnsSession] = [:]

    private final class TcpDnsSession {
        let guestPort: UInt16
        let mss: Int
        var hostSeq: UInt32
        var guestNextSeq: UInt32
        var incoming = Data()
        var queryInFlight = false
        var guestFin = false
        var lastActivity = Date()

        init(guestPort: UInt16, mss: Int, hostSeq: UInt32, guestNextSeq: UInt32) {
            self.guestPort = guestPort
            self.mss = mss
            self.hostSeq = hostSeq
            self.guestNextSeq = guestNextSeq
        }
    }

    init(
        queue: DispatchQueue,
        gatewayIp: UInt32,
        guestIp: UInt32,
        snapshotFilter: @escaping () -> (UInt64, IpFilter),
        filterForRevision: @escaping (UInt64) -> IpFilter?,
        sendUdp: @escaping (UInt32, UInt32, UInt16, UInt16, [UInt8]) -> Void,
        sendIpPacket: @escaping (UInt32, UInt32, UInt8, [UInt8]) -> Bool
    ) {
        self.queue = queue
        self.gatewayIp = gatewayIp
        self.guestIp = guestIp
        self.snapshotFilter = snapshotFilter
        self.filterForRevision = filterForRevision
        self.sendUdp = sendUdp
        self.sendIpPacket = sendIpPacket
    }

    func revokeAllTcpSessions() {
        for (port, s) in tcpSessions {
            let ep = TcpSegmentEndpoints(srcIp: gatewayIp, dstIp: guestIp, srcPort: 53, dstPort: port)
            _ = sendIpPacket(ep.srcIp, ep.dstIp, 6, TcpWire.buildRstSegment(endpoints: ep, ack: s.guestNextSeq, seq: s.hostSeq))
        }
        tcpSessions.removeAll()
    }

    func handleUdpQuery(guestPort: UInt16, query: [UInt8]) {
        guard inFlightDns < Self.maxInFlightDns else {
            let reply = IpFilter.dnsServfailReply(forQuery: query)
            if !reply.isEmpty { sendUdp(gatewayIp, guestIp, 53, guestPort, reply) }
            return
        }
        let (rev, filterCopy) = snapshotFilter()
        let resolvers = filterCopy.allowedResolvers()
        guard !resolvers.isEmpty else {
            let reply = IpFilter.dnsRefusedReply(forQuery: query)
            if !reply.isEmpty { sendUdp(gatewayIp, guestIp, 53, guestPort, reply) }
            return
        }
        inFlightDns += 1
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let response = self?.runUdpResolvers(resolvers: resolvers, query: query, rev: rev)
            self?.queue.async {
                guard let self else { return }
                self.inFlightDns = max(0, self.inFlightDns - 1)
                guard self.filterForRevision(rev) != nil, let finalPkt = response else { return }
                self.sendUdp(self.gatewayIp, self.guestIp, 53, guestPort, finalPkt)
            }
        }
    }

    func handleTcpSegment(tcp: [UInt8]) {
        guard tcp.count >= 20 else { return }
        let guestPort = readU16(tcp, 0)
        let seq = readU32(tcp, 4)
        let ack = readU32(tcp, 8)
        let dataOffset = Int((tcp[12] >> 4) & 0x0F) * 4
        let flags = tcp[13]
        guard dataOffset >= 20, dataOffset <= tcp.count else { return }
        let ep = TcpSegmentEndpoints(srcIp: gatewayIp, dstIp: guestIp, srcPort: 53, dstPort: guestPort)

        if (flags & TcpWire.flagRst) != 0 {
            tcpSessions.removeValue(forKey: guestPort)
            return
        }
        if (flags & TcpWire.flagSyn) != 0 && (flags & TcpWire.flagAck) == 0 {
            openTcpSession(guestPort: guestPort, synSeq: seq, tcp: tcp, dataOffset: dataOffset, ep: ep)
            return
        }
        guard let session = tcpSessions[guestPort] else {
            if (flags & TcpWire.flagFin) == 0 {
                let seg = (flags & TcpWire.flagAck) != 0
                    ? TcpWire.buildRstOnlySegment(endpoints: ep, seq: ack)
                    : TcpWire.buildRstSegment(endpoints: ep, ack: seq &+ 1)
                _ = sendIpPacket(ep.srcIp, ep.dstIp, 6, seg)
            }
            return
        }
        session.lastActivity = Date()
        let payload = dataOffset < tcp.count ? Array(tcp[dataOffset...]) : []
        if !payload.isEmpty && seq == session.guestNextSeq {
            if session.incoming.count + payload.count > Self.maxTcpQueryBytes * 4 {
                resetTcpSession(guestPort: guestPort, session: session, ep: ep)
                return
            }
            session.incoming.append(contentsOf: payload)
            session.guestNextSeq &+= UInt32(payload.count)
            sendTcpData(ep: ep, session: session, flags: TcpWire.flagAck, payload: [])
            maybeDispatchTcpQuery(session: session, ep: ep)
        }
        if (flags & TcpWire.flagFin) != 0 && !session.guestFin {
            session.guestFin = true
            session.guestNextSeq &+= 1
            sendTcpData(ep: ep, session: session, flags: TcpWire.flagAck, payload: [])
            if !session.queryInFlight && session.incoming.isEmpty {
                closeTcpSessionGracefully(guestPort: guestPort, session: session, ep: ep)
            }
        }
    }

    private func openTcpSession(guestPort: UInt16, synSeq: UInt32, tcp: [UInt8], dataOffset: Int, ep: TcpSegmentEndpoints) {
        pruneStaleTcpSessions()
        if tcpSessions[guestPort] == nil && tcpSessions.count >= Self.maxTcpSessions {
            _ = sendIpPacket(ep.srcIp, ep.dstIp, 6, TcpWire.buildRstSegment(endpoints: ep, ack: synSeq &+ 1))
            return
        }
        let opts = TcpWire.parseSynOptions(tcp, dataOffset: dataOffset)
        let hostIsn = UInt32.random(in: 1...UInt32.max)
        let session = TcpDnsSession(guestPort: guestPort, mss: opts.mss, hostSeq: hostIsn &+ 1, guestNextSeq: synSeq &+ 1)
        tcpSessions[guestPort] = session
        let synAck = TcpWire.buildSynAckSegment(endpoints: ep, seq: hostIsn, ack: session.guestNextSeq, mss: UInt16(opts.mss), windowScale: nil)
        _ = sendIpPacket(ep.srcIp, ep.dstIp, 6, synAck)
    }

    private func maybeDispatchTcpQuery(session: TcpDnsSession, ep: TcpSegmentEndpoints) {
        guard !session.queryInFlight, session.incoming.count >= 2 else { return }
        let header = TcpWire.sliceData(session.incoming, offset: 0, length: 2)
        let qlen = Int(readU16(header, 0))
        guard qlen >= 12, qlen <= Self.maxTcpQueryBytes else {
            resetTcpSession(guestPort: session.guestPort, session: session, ep: ep)
            return
        }
        guard session.incoming.count >= 2 + qlen else { return }
        let query = TcpWire.sliceData(session.incoming, offset: 2, length: qlen)
        session.incoming.removeFirst(2 + qlen)
        session.queryInFlight = true
        let guestPort = session.guestPort
        guard inFlightDns < Self.maxInFlightDns else {
            finishTcpQuery(guestPort: guestPort, session: session, reply: IpFilter.dnsServfailReply(forQuery: query), ep: ep)
            return
        }
        let (rev, filterCopy) = snapshotFilter()
        let resolvers = filterCopy.allowedResolvers()
        guard !resolvers.isEmpty else {
            finishTcpQuery(guestPort: guestPort, session: session, reply: IpFilter.dnsRefusedReply(forQuery: query), ep: ep)
            return
        }
        inFlightDns += 1
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let response = self?.runTcpResolvers(resolvers: resolvers, query: query, rev: rev)
            self?.queue.async {
                guard let self else { return }
                self.inFlightDns = max(0, self.inFlightDns - 1)
                guard let live = self.tcpSessions[guestPort], live === session else { return }
                guard self.filterForRevision(rev) != nil, let finalPkt = response else {
                    self.resetTcpSession(guestPort: guestPort, session: live, ep: ep)
                    return
                }
                self.finishTcpQuery(guestPort: guestPort, session: live, reply: finalPkt, ep: ep)
            }
        }
    }

    private func finishTcpQuery(guestPort: UInt16, session: TcpDnsSession, reply: [UInt8], ep: TcpSegmentEndpoints) {
        if !reply.isEmpty && reply.count <= Self.maxTcpReplyBytes {
            var framed = [UInt8(reply.count >> 8), UInt8(reply.count & 0xFF)]
            framed.append(contentsOf: reply)
            var offset = 0
            while offset < framed.count {
                let end = min(offset + session.mss, framed.count)
                let chunk = Array(framed[offset..<end])
                let flags = TcpWire.flagAck | (end == framed.count ? TcpWire.flagPsh : 0)
                sendTcpData(ep: ep, session: session, flags: flags, payload: chunk)
                offset = end
            }
        }
        session.queryInFlight = false
        session.lastActivity = Date()
        if session.incoming.count >= 2 {
            maybeDispatchTcpQuery(session: session, ep: ep)
        } else if session.guestFin {
            closeTcpSessionGracefully(guestPort: guestPort, session: session, ep: ep)
        }
    }

    private func closeTcpSessionGracefully(guestPort: UInt16, session: TcpDnsSession, ep: TcpSegmentEndpoints) {
        sendTcpData(ep: ep, session: session, flags: TcpWire.flagFin | TcpWire.flagAck, payload: [])
        session.hostSeq &+= 1
        tcpSessions.removeValue(forKey: guestPort)
    }

    private func sendTcpData(ep: TcpSegmentEndpoints, session: TcpDnsSession, flags: UInt8, payload: [UInt8]) {
        let seg = TcpWire.buildDataSegment(
            endpoints: ep,
            seq: session.hostSeq,
            ack: session.guestNextSeq,
            flags: flags,
            window: 65_535,
            payload: payload
        )
        _ = sendIpPacket(ep.srcIp, ep.dstIp, 6, seg)
        session.hostSeq &+= UInt32(payload.count)
    }

    private func resetTcpSession(guestPort: UInt16, session: TcpDnsSession, ep: TcpSegmentEndpoints) {
        _ = sendIpPacket(ep.srcIp, ep.dstIp, 6, TcpWire.buildRstSegment(endpoints: ep, ack: session.guestNextSeq, seq: session.hostSeq))
        tcpSessions.removeValue(forKey: guestPort)
    }

    private func pruneStaleTcpSessions() {
        let cutoff = Date().addingTimeInterval(-Self.tcpSessionTimeout)
        for (port, s) in tcpSessions where s.lastActivity < cutoff {
            let ep = TcpSegmentEndpoints(srcIp: gatewayIp, dstIp: guestIp, srcPort: 53, dstPort: port)
            resetTcpSession(guestPort: port, session: s, ep: ep)
        }
    }

    private func runUdpResolvers(resolvers: [String], query: [UInt8], rev: UInt64) -> [UInt8]? {
        for server in resolvers {
            guard filterForRevision(rev) != nil else { return nil }
            guard let fd = connectResolverSocket(server: server, sockType: SOCK_DGRAM) else { continue }
            defer { Darwin.close(fd) }
            if Darwin.send(fd, query, query.count, 0) <= 0 { continue }
            var resp = [UInt8](repeating: 0, count: 4096)
            let n = Darwin.recv(fd, &resp, resp.count, 0)
            if n > 0 {
                guard let active = filterForRevision(rev) else { return nil }
                let pkt = Array(resp[0..<n])
                return active.dnsResponseContainsBlockedAddress(pkt) ? IpFilter.dnsRefusedReply(forQuery: query) : pkt
            }
        }
        return nil
    }

    private func runTcpResolvers(resolvers: [String], query: [UInt8], rev: UInt64) -> [UInt8]? {
        guard query.count <= Self.maxTcpQueryBytes else { return nil }
        var framed = [UInt8(query.count >> 8), UInt8(query.count & 0xFF)]
        framed.append(contentsOf: query)
        for server in resolvers {
            guard filterForRevision(rev) != nil else { return nil }
            guard let fd = connectResolverSocket(server: server, sockType: SOCK_STREAM) else { continue }
            defer { Darwin.close(fd) }
            guard sendAll(fd: fd, bytes: framed), let lenBytes = recvExact(fd: fd, count: 2) else { continue }
            let replyLen = Int(readU16(lenBytes, 0))
            guard replyLen >= 12, replyLen <= Self.maxTcpReplyBytes, let pkt = recvExact(fd: fd, count: replyLen) else {
                continue
            }
            guard let active = filterForRevision(rev) else { return nil }
            return active.dnsResponseContainsBlockedAddress(pkt) ? IpFilter.dnsRefusedReply(forQuery: query) : pkt
        }
        return nil
    }

    private func connectResolverSocket(server: String, sockType: Int32) -> Int32? {
        let fd = Darwin.socket(AF_INET, sockType, 0)
        guard fd >= 0 else { return nil }
        var tv = timeval(tv_sec: 2, tv_usec: 0)
        _ = setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &tv, socklen_t(MemoryLayout<timeval>.size))
        _ = setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &tv, socklen_t(MemoryLayout<timeval>.size))
        var addr = sockaddr_in()
        addr.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        addr.sin_family = sa_family_t(AF_INET)
        addr.sin_port = UInt16(53).bigEndian
        addr.sin_addr = in_addr(s_addr: inet_addr(server))
        let ok = withUnsafePointer(to: &addr) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.connect(fd, $0, socklen_t(MemoryLayout<sockaddr_in>.size)) == 0
            }
        }
        if !ok {
            Darwin.close(fd)
            return nil
        }
        return fd
    }

    private func sendAll(fd: Int32, bytes: [UInt8]) -> Bool {
        var sent = 0
        while sent < bytes.count {
            let n = bytes.withUnsafeBytes { raw in
                Darwin.send(fd, raw.baseAddress!.advanced(by: sent), bytes.count - sent, 0)
            }
            if n <= 0 { return false }
            sent += n
        }
        return true
    }

    private func recvExact(fd: Int32, count: Int) -> [UInt8]? {
        var buf = [UInt8](repeating: 0, count: count)
        var got = 0
        while got < count {
            let n = buf.withUnsafeMutableBytes { raw in
                Darwin.recv(fd, raw.baseAddress!.advanced(by: got), count - got, 0)
            }
            if n <= 0 { return nil }
            got += n
        }
        return buf
    }
}

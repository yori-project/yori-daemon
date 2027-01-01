import Darwin
import Foundation

/// Bounded UDP and TCP DNS forwarder for `LanFilterNet` (`10.204.0.1:53`).
/// Evaluates every resolver selection and response against the live `IpFilter`
/// revision, supports multiple/pipelined DNS queries per TCP connection, and
/// buffers unacknowledged TCP response bytes under socketpair backpressure.
final class DnsProxy: @unchecked Sendable {
    private static let maxInFlightDns = 64
    private static let maxTcpSessions = 32
    private static let maxTcpQueryBytes = 4096
    static let maxTcpIncomingBytes = maxTcpQueryBytes * 4
    static let maxUdpReplyBytes = LanFilterNet.virtualNicMtu - 28 // 1500 MTU - 20 IPv4 - 8 UDP
    private static let maxTcpReplyBytes = 65_535; private static let maxFramedTcpReplyBytes = maxTcpReplyBytes + 2
    private static let maxTcpSendBufBytes = 128 * 1024
    private static let tcpSessionTimeout: TimeInterval = 5.0; private static let tcpRtoSeconds: TimeInterval = 0.25

    private let queue: DispatchQueue
    private let gatewayIp: UInt32
    private let guestIp: UInt32
    private let snapshotFilter: () -> (UInt64, IpFilter)
    private let filterForRevision: (UInt64) -> IpFilter?
    private let upstream: DnsUpstream
    private let sendUdp: (UInt32, UInt32, UInt16, UInt16, [UInt8]) -> Void
    private let sendIpPacket: (UInt32, UInt32, UInt8, [UInt8]) -> Bool

    private var inFlightDns = 0
    private var tcpSessions: [UInt16: TcpDnsSession] = [:]
    private var retransmitTimer: DispatchSourceTimer?

    private final class TcpDnsSession {
        let guestPort: UInt16
        let mss: Int
        var hostUnackedSeq: UInt32
        var hostNextSeq: UInt32
        var guestNextSeq: UInt32
        var guestWindow: UInt32
        var incoming = Data()
        var sendBuf = Data()
        var queryInFlight = false
        var guestFin = false
        var finPending = false
        var finSent = false
        var lastSendAt = Date()
        var lastActivity = Date()
        func recvWindow() -> UInt16 { UInt16(max(0, min(65_535, DnsProxy.maxTcpIncomingBytes - incoming.count))) }

        init(guestPort: UInt16, mss: Int, hostSeq: UInt32, guestNextSeq: UInt32, guestWindow: UInt32) {
            self.guestPort = guestPort; self.mss = mss
            self.hostUnackedSeq = hostSeq; self.hostNextSeq = hostSeq
            self.guestNextSeq = guestNextSeq; self.guestWindow = guestWindow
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
        self.queue = queue; self.gatewayIp = gatewayIp; self.guestIp = guestIp
        self.snapshotFilter = snapshotFilter; self.filterForRevision = filterForRevision
        self.upstream = DnsUpstream(
            filterForRevision: filterForRevision,
            maxUdpReplyBytes: Self.maxUdpReplyBytes,
            maxTcpQueryBytes: Self.maxTcpQueryBytes,
            maxTcpReplyBytes: Self.maxTcpReplyBytes
        )
        self.sendUdp = sendUdp; self.sendIpPacket = sendIpPacket
    }

    func revokeAllTcpSessions() {
        upstream.cancelRevokedSockets()
        for (port, s) in tcpSessions {
            let ep = TcpSegmentEndpoints(srcIp: gatewayIp, dstIp: guestIp, srcPort: 53, dstPort: port)
            _ = sendIpPacket(ep.srcIp, ep.dstIp, 6, TcpWire.buildRstSegment(endpoints: ep, ack: s.guestNextSeq, seq: s.hostNextSeq))
        }
        tcpSessions.removeAll(); stopRetransmitTimerIfIdle()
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
            let response = self?.upstream.runUdp(resolvers: resolvers, query: query, rev: rev)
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
        let rawWindow = UInt32(readU16(tcp, 14))
        guard dataOffset >= 20, dataOffset <= tcp.count else { return }
        let ep = TcpSegmentEndpoints(srcIp: gatewayIp, dstIp: guestIp, srcPort: 53, dstPort: guestPort)

        if (flags & TcpWire.flagRst) != 0 { removeSession(guestPort); return }
        if (flags & TcpWire.flagSyn) != 0 && (flags & TcpWire.flagAck) == 0 {
            openTcpSession(guestPort: guestPort, synSeq: seq, rawWindow: rawWindow, tcp: tcp, dataOffset: dataOffset, ep: ep)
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
        session.guestWindow = rawWindow
        if (flags & TcpWire.flagAck) != 0 {
            processTcpAck(guestPort: guestPort, session: session, ack: ack, ep: ep)
            guard tcpSessions[guestPort] === session else { return }
        }
        let payload = dataOffset < tcp.count ? Array(tcp[dataOffset...]) : []
        if !payload.isEmpty {
            if seq == session.guestNextSeq {
                if session.incoming.count + payload.count > Self.maxTcpIncomingBytes {
                    resetTcpSession(guestPort: guestPort, session: session, ep: ep)
                    return
                }
                session.incoming.append(contentsOf: payload)
                session.guestNextSeq &+= UInt32(payload.count)
                maybeDispatchTcpQuery(session: session, ep: ep)
            }
            _ = sendTcpSegment(ep: ep, session: session, seq: session.hostNextSeq, flags: TcpWire.flagAck, payload: [])
        }
        let finSeq = seq &+ UInt32(payload.count)
        if (flags & TcpWire.flagFin) != 0 {
            if !session.guestFin && finSeq == session.guestNextSeq {
                session.guestFin = true; session.guestNextSeq &+= 1
                _ = sendTcpSegment(ep: ep, session: session, seq: session.hostNextSeq, flags: TcpWire.flagAck, payload: [])
                maybeFinishGracefully(session: session, ep: ep)
            } else {
                _ = sendTcpSegment(ep: ep, session: session, seq: session.hostNextSeq, flags: TcpWire.flagAck, payload: [])
            }
        }
    }

    private func openTcpSession(guestPort: UInt16, synSeq: UInt32, rawWindow: UInt32, tcp: [UInt8], dataOffset: Int, ep: TcpSegmentEndpoints) {
        pruneStaleTcpSessions()
        if tcpSessions[guestPort] == nil && tcpSessions.count >= Self.maxTcpSessions {
            _ = sendIpPacket(ep.srcIp, ep.dstIp, 6, TcpWire.buildRstSegment(endpoints: ep, ack: synSeq &+ 1)); return
        }
        let opts = TcpWire.parseSynOptions(tcp, dataOffset: dataOffset)
        let hostIsn = UInt32.random(in: 1...UInt32.max)
        let session = TcpDnsSession(guestPort: guestPort, mss: opts.mss, hostSeq: hostIsn &+ 1, guestNextSeq: synSeq &+ 1, guestWindow: rawWindow)
        tcpSessions[guestPort] = session
        _ = sendIpPacket(ep.srcIp, ep.dstIp, 6, TcpWire.buildSynAckSegment(endpoints: ep, seq: hostIsn, ack: session.guestNextSeq, mss: UInt16(opts.mss), windowScale: nil, window: UInt16(Self.maxTcpIncomingBytes)))
    }

    private func processTcpAck(guestPort: UInt16, session: TcpDnsSession, ack: UInt32, ep: TcpSegmentEndpoints) {
        let acked = Int(Int32(bitPattern: ack &- session.hostUnackedSeq))
        guard acked > 0 else { flushTcpSend(session: session, ep: ep); return }
        let dataAcked = min(acked, session.sendBuf.count)
        if dataAcked > 0 { session.sendBuf.removeFirst(dataAcked); session.hostUnackedSeq &+= UInt32(dataAcked) }
        if Int(Int32(bitPattern: session.hostNextSeq &- session.hostUnackedSeq)) < 0 { session.hostNextSeq = session.hostUnackedSeq }
        if session.finSent && session.sendBuf.isEmpty && ack == session.hostNextSeq { removeSession(guestPort); return }
        flushTcpSend(session: session, ep: ep)
        if canDispatchTcpQuery(session) { maybeDispatchTcpQuery(session: session, ep: ep) }
        maybeFinishGracefully(session: session, ep: ep)
    }

    private func canDispatchTcpQuery(_ session: TcpDnsSession) -> Bool {
        session.sendBuf.count + Self.maxFramedTcpReplyBytes <= Self.maxTcpSendBufBytes
    }

    private func maybeDispatchTcpQuery(session: TcpDnsSession, ep: TcpSegmentEndpoints) {
        guard !session.queryInFlight, canDispatchTcpQuery(session), session.incoming.count >= 2 else {
            return
        }
        let header = TcpWire.sliceData(session.incoming, offset: 0, length: 2)
        let qlen = Int(readU16(header, 0))
        guard qlen >= 12, qlen <= Self.maxTcpQueryBytes else {
            resetTcpSession(guestPort: session.guestPort, session: session, ep: ep)
            return
        }
        guard session.incoming.count >= 2 + qlen else { return }
        let query = TcpWire.sliceData(session.incoming, offset: 2, length: qlen)
        session.incoming.removeFirst(2 + qlen)
        _ = sendTcpSegment(ep: ep, session: session, seq: session.hostNextSeq, flags: TcpWire.flagAck, payload: [])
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
            let response = self?.upstream.runTcp(resolvers: resolvers, query: query, rev: rev)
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
            if session.sendBuf.count + 2 + reply.count > Self.maxTcpSendBufBytes {
                resetTcpSession(guestPort: guestPort, session: session, ep: ep)
                return
            }
            session.sendBuf.append(contentsOf: [UInt8(reply.count >> 8), UInt8(reply.count & 0xFF)])
            session.sendBuf.append(contentsOf: reply)
            flushTcpSend(session: session, ep: ep)
        }
        session.queryInFlight = false
        if session.incoming.count >= 2 && canDispatchTcpQuery(session) {
            maybeDispatchTcpQuery(session: session, ep: ep)
        } else {
            maybeFinishGracefully(session: session, ep: ep)
        }
    }

    private func flushTcpSend(session: TcpDnsSession, ep: TcpSegmentEndpoints) {
        while true {
            let inFlight = Int(Int32(bitPattern: session.hostNextSeq &- session.hostUnackedSeq))
            if inFlight < 0 || inFlight >= session.sendBuf.count { break }
            let winAvail = Int(session.guestWindow) - inFlight
            if winAvail <= 0 { break }
            let chunkLen = min(session.mss, min(winAvail, session.sendBuf.count - inFlight))
            let chunk = TcpWire.sliceData(session.sendBuf, offset: inFlight, length: chunkLen)
            let isEnd = (inFlight + chunkLen) == session.sendBuf.count
            let flags = TcpWire.flagAck | (isEnd ? TcpWire.flagPsh : 0)
            guard sendTcpSegment(ep: ep, session: session, seq: session.hostNextSeq, flags: flags, payload: chunk) else {
                break
            }
            session.hostNextSeq &+= UInt32(chunkLen)
            session.lastSendAt = Date()
        }
        if !session.sendBuf.isEmpty || session.finSent { ensureRetransmitTimer() }
    }

    private func maybeFinishGracefully(session: TcpDnsSession, ep: TcpSegmentEndpoints) {
        guard session.guestFin && !session.finSent && !session.queryInFlight && session.incoming.isEmpty && session.sendBuf.isEmpty else {
            return
        }
        session.finPending = true
        if sendTcpSegment(ep: ep, session: session, seq: session.hostNextSeq, flags: TcpWire.flagFin | TcpWire.flagAck, payload: []) {
            session.finSent = true
            session.hostNextSeq &+= 1
        }
        session.lastSendAt = Date()
        ensureRetransmitTimer()
    }

    private func ensureRetransmitTimer() {
        guard retransmitTimer == nil else { return }
        let timer = DispatchSource.makeTimerSource(queue: queue)
        timer.schedule(deadline: .now() + .milliseconds(200), repeating: .milliseconds(200))
        timer.setEventHandler { [weak self] in self?.onRetransmitTick() }
        retransmitTimer = timer
        timer.resume()
    }

    private func stopRetransmitTimerIfIdle() {
        guard !tcpSessions.values.contains(where: { !$0.sendBuf.isEmpty || $0.finSent || $0.finPending }) else { return }
        retransmitTimer?.cancel(); retransmitTimer = nil
    }

    private func onRetransmitTick() {
        pruneStaleTcpSessions()
        let now = Date()
        for (port, s) in tcpSessions {
            guard now.timeIntervalSince(s.lastSendAt) >= Self.tcpRtoSeconds else { continue }
            let ep = TcpSegmentEndpoints(srcIp: gatewayIp, dstIp: guestIp, srcPort: 53, dstPort: port)
            if !s.sendBuf.isEmpty {
                let len = min(s.mss, min(max(1, Int(s.guestWindow)), s.sendBuf.count))
                let chunk = TcpWire.sliceData(s.sendBuf, offset: 0, length: len)
                if sendTcpSegment(ep: ep, session: s, seq: s.hostUnackedSeq, flags: TcpWire.flagAck | TcpWire.flagPsh, payload: chunk) {
                    let endSeq = s.hostUnackedSeq &+ UInt32(len)
                    if Int32(bitPattern: endSeq &- s.hostNextSeq) > 0 { s.hostNextSeq = endSeq }
                    s.lastSendAt = now
                }
            } else if s.finSent {
                _ = sendTcpSegment(ep: ep, session: s, seq: s.hostUnackedSeq, flags: TcpWire.flagFin | TcpWire.flagAck, payload: [])
                s.lastSendAt = now
            } else if s.finPending {
                if sendTcpSegment(ep: ep, session: s, seq: s.hostNextSeq, flags: TcpWire.flagFin | TcpWire.flagAck, payload: []) {
                    s.finSent = true
                    s.hostNextSeq &+= 1
                }
                s.lastSendAt = now
            }
        }
        stopRetransmitTimerIfIdle()
    }

    private func sendTcpSegment(ep: TcpSegmentEndpoints, session: TcpDnsSession, seq: UInt32, flags: UInt8, payload: [UInt8]) -> Bool {
        sendIpPacket(ep.srcIp, ep.dstIp, 6, TcpWire.buildDataSegment(endpoints: ep, seq: seq, ack: session.guestNextSeq, flags: flags, window: session.recvWindow(), payload: payload))
    }

    private func resetTcpSession(guestPort: UInt16, session: TcpDnsSession, ep: TcpSegmentEndpoints) {
        _ = sendIpPacket(ep.srcIp, ep.dstIp, 6, TcpWire.buildRstSegment(endpoints: ep, ack: session.guestNextSeq, seq: session.hostNextSeq))
        removeSession(guestPort)
    }
    private func removeSession(_ guestPort: UInt16) { tcpSessions.removeValue(forKey: guestPort); stopRetransmitTimerIfIdle() }

    private func pruneStaleTcpSessions() {
        let cutoff = Date().addingTimeInterval(-Self.tcpSessionTimeout)
        for (port, s) in tcpSessions where s.lastActivity < cutoff {
            let ep = TcpSegmentEndpoints(srcIp: gatewayIp, dstIp: guestIp, srcPort: 53, dstPort: port)
            resetTcpSession(guestPort: port, session: s, ep: ep)
        }
    }
}

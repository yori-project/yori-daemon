import Darwin
import Foundation

/// Userspace IPv4 TCP NAT bridging guest connections to non-blocking host
/// sockets after `IpFilter` approves the destination IP. Negotiates RFC 7323
/// window scaling, handles duplicate-ACK fast retransmit, and applies
/// backpressure when the virtual NIC socketpair is momentarily full.
final class TcpNat: @unchecked Sendable {
    typealias Key = TcpNatFlow.Key
    private typealias Flow = TcpNatFlow

    private static let maxReadChunk = TcpWire.defaultMss * 32
    private static let timerIntervalMs = 50
    private static let rtoSeconds: TimeInterval = 0.20
    private static let persistProbeSeconds: TimeInterval = 1.0

    private let maxFlows: Int
    private let queue: DispatchQueue
    private let filterProvider: () -> IpFilter
    private let sendIpPacket: (UInt32, UInt32, UInt8, [UInt8]) -> Bool
    private var flows: [Key: Flow] = [:]
    private var retransmitTimer: DispatchSourceTimer?

    init(queue: DispatchQueue, filterProvider: @escaping () -> IpFilter, sendIpPacket: @escaping (UInt32, UInt32, UInt8, [UInt8]) -> Bool) {
        self.maxFlows = TcpNatFlow.flowBudget(softNofileLimit: TcpNatFlow.currentSoftNofileLimit())
        self.queue = queue
        self.filterProvider = filterProvider
        self.sendIpPacket = sendIpPacket
        startRetransmitTimer()
    }

    func handleSegment(guestIp: UInt32, dstIp: UInt32, tcp: [UInt8]) {
        guard tcp.count >= 20 else { return }
        let guestPort = readU16(tcp, 0)
        let dstPort = readU16(tcp, 2)
        let seq = readU32(tcp, 4)
        let ack = readU32(tcp, 8)
        let dataOffset = Int((tcp[12] >> 4) & 0x0F) * 4
        let flags = tcp[13]
        let rawWindow = readU16(tcp, 14)
        guard dataOffset >= 20, dataOffset <= tcp.count else { return }

        let endpoints = TcpSegmentEndpoints(srcIp: dstIp, dstIp: guestIp, srcPort: dstPort, dstPort: guestPort)
        if filterProvider().isBlocked(dstIp) {
            if (flags & TcpWire.flagRst) == 0 { sendStatelessRst(endpoints: endpoints, flags: flags, seq: seq, ack: ack) }
            return
        }
        let key = Key(guestPort: guestPort, dstIp: dstIp, dstPort: dstPort)
        if (flags & TcpWire.flagRst) != 0 {
            closeFlow(key)
            return
        }
        if (flags & TcpWire.flagSyn) != 0 && (flags & TcpWire.flagAck) == 0 {
            if let existing = flows[key], existing.guestNextSeq == seq &+ 1 {
                existing.lastActivity = Date()
                if existing.connected && !existing.handshakeComplete { sendSynAck(flow: existing) }
                return
            }
            openFlow(key: key, guestIp: guestIp, guestSynSeq: seq, rawWindow: rawWindow, opts: TcpWire.parseSynOptions(tcp, dataOffset: dataOffset))
            return
        }
        guard let flow = flows[key] else {
            sendStatelessRst(endpoints: endpoints, flags: flags, seq: seq, ack: ack)
            return
        }
        flow.lastActivity = Date()
        if flow.closingDeadline != nil {
            if (flags & TcpWire.flagFin) != 0 && seq &+ UInt32(max(0, tcp.count - dataOffset)) &+ 1 == flow.guestNextSeq {
                flow.guestFinAckSent = sendTcp(flow: flow, seq: flow.nextHostSeq, flags: TcpWire.flagAck, payload: [])
            }
            return
        }
        let prevWindow = flow.guestWindow
        flow.guestWindow = UInt32(rawWindow) << UInt32(flow.guestWindowScale)
        let windowOpened = flow.guestWindow > prevWindow

        let payload = dataOffset < tcp.count ? Array(tcp[dataOffset...]) : []
        if (flags & TcpWire.flagAck) != 0 {
            processAck(flow: flow, ack: ack, hasPayload: !payload.isEmpty, windowOpened: windowOpened)
        }
        guard flow.handshakeComplete else { return }
        if !payload.isEmpty {
            if seq == flow.guestNextSeq && flow.pendingHostWrite.count + payload.count <= Flow.maxHostSendQueue {
                flow.guestNextSeq &+= UInt32(payload.count)
                enqueueHostWrite(flow: flow, bytes: payload)
            }
            _ = sendTcp(flow: flow, seq: flow.nextHostSeq, flags: TcpWire.flagAck, payload: [])
        } else if seq != flow.guestNextSeq && (flags & TcpWire.flagFin) == 0 {
            _ = sendTcp(flow: flow, seq: flow.nextHostSeq, flags: TcpWire.flagAck, payload: [])
        }
        let finSeq = seq &+ UInt32(payload.count)
        if (flags & TcpWire.flagFin) != 0 {
            if !flow.guestFin && finSeq == flow.guestNextSeq {
                flow.guestFin = true
                flow.guestNextSeq &+= 1
                flow.guestFinAckSent = sendTcp(flow: flow, seq: flow.nextHostSeq, flags: TcpWire.flagAck, payload: [])
                maybeShutdownHostWrite(flow: flow)
            } else if flow.guestFin && finSeq &+ 1 == flow.guestNextSeq {
                flow.guestFinAckSent = sendTcp(flow: flow, seq: flow.nextHostSeq, flags: TcpWire.flagAck, payload: [])
            }
        }
        maybeEnterClosingGrace(flow: flow)
    }

    func shutdownAll() {
        retransmitTimer?.cancel()
        retransmitTimer = nil
        for key in Array(flows.keys) { closeFlow(key) }
    }

    /// Terminate any active TCP flows whose destination became blocked after a
    /// host interface or VPN policy update.
    func revokeBlockedFlows(using filter: IpFilter) {
        for (key, flow) in flows where filter.isBlocked(key.dstIp) {
            sendRst(endpoints: flow.endpoints, ack: flow.guestNextSeq, seq: flow.connected ? flow.nextHostSeq : nil)
            closeFlow(key)
        }
    }

    private func startRetransmitTimer() {
        let timer = DispatchSource.makeTimerSource(queue: queue)
        timer.schedule(deadline: .now() + .milliseconds(Self.timerIntervalMs), repeating: .milliseconds(Self.timerIntervalMs))
        timer.setEventHandler { [weak self] in self?.tickRetransmits() }
        timer.resume()
        self.retransmitTimer = timer
    }

    private func tickRetransmits() {
        let now = Date()
        for (key, flow) in flows {
            if let deadline = flow.closingDeadline {
                if flow.guestFin && !flow.guestFinAckSent { flow.guestFinAckSent = sendTcp(flow: flow, seq: flow.nextHostSeq, flags: TcpWire.flagAck, payload: []) }
                if now >= deadline { closeFlow(key) }
                continue
            }
            if now.timeIntervalSince(flow.lastActivity) > (flow.handshakeComplete ? 300 : 30) {
                sendRst(endpoints: flow.endpoints, ack: flow.guestNextSeq, seq: flow.connected ? flow.nextHostSeq : nil)
                closeFlow(key); continue
            }
            if !flow.handshakeComplete {
                if flow.connected && now.timeIntervalSince(flow.lastSendAt) >= Self.rtoSeconds { sendSynAck(flow: flow) }
                continue
            }
            if flow.guestFin && !flow.guestFinAckSent {
                flow.guestFinAckSent = sendTcp(flow: flow, seq: flow.nextHostSeq, flags: TcpWire.flagAck, payload: [])
                maybeEnterClosingGrace(flow: flow)
                if flow.closingDeadline != nil { continue }
            }
            if flow.sendBlocked || flow.sendOffset < flow.sendWindowLimit {
                flow.sendBlocked = false; pumpGuestSend(flow: flow); maybeResumeHostReader(flow: flow)
            }
            if flow.sendOffset > 0 && now.timeIntervalSince(flow.lastSendAt) >= Self.rtoSeconds {
                retransmitHead(flow: flow, now: now)
            } else if flow.guestWindow == 0 && (!flow.unacked.isEmpty || flow.readPaused) && flow.sendOffset == 0
                && now.timeIntervalSince(flow.lastSendAt) >= Self.persistProbeSeconds
            {
                if sendTcp(flow: flow, seq: flow.unackedSeq &- 1, flags: TcpWire.flagAck, payload: []) { flow.lastSendAt = now }
            } else if flow.hostEof && flow.unacked.isEmpty {
                if !flow.hostFin { maybeSendHostFin(flow: flow) }
                else if !flow.hostFinAcked && now.timeIntervalSince(flow.lastSendAt) >= Self.rtoSeconds {
                    _ = sendTcp(flow: flow, seq: flow.unackedSeq &- 1, flags: TcpWire.flagFin | TcpWire.flagAck, payload: [])
                    flow.lastSendAt = now
                }
            }
        }
    }

    private func processAck(flow: Flow, ack: UInt32, hasPayload: Bool, windowOpened: Bool) {
        if !flow.handshakeComplete {
            if flow.connected && ack == flow.unackedSeq {
                flow.handshakeComplete = true; flow.lastSendAt = Date(); startHostReader(flow: flow)
            }
            return
        }
        let delta = ack &- flow.unackedSeq
        if delta > 0 && Int(delta) <= flow.sendOffset {
            let acked = Int(delta)
            flow.unacked.removeFirst(acked)
            flow.sendOffset -= acked
            flow.unackedSeq = ack
            flow.dupAckCount = 0
            flow.sendBlocked = false
            pumpGuestSend(flow: flow)
        } else if windowOpened {
            flow.dupAckCount = 0
            flow.sendBlocked = false
            pumpGuestSend(flow: flow)
        } else if delta == 0 && !hasPayload && flow.sendOffset > 0 && !flow.unacked.isEmpty {
            flow.dupAckCount += 1
            let now = Date()
            if flow.dupAckCount == 3 || (flow.dupAckCount > 3 && flow.dupAckCount % 3 == 0 && now.timeIntervalSince(flow.lastFastRetransmitAt) >= 0.02) {
                retransmitHead(flow: flow, now: now)
                flow.lastFastRetransmitAt = now
            }
        }
        if flow.hostFin && flow.unacked.isEmpty && ack == flow.nextHostSeq {
            flow.hostFinAcked = true
        }
        maybeResumeHostReader(flow: flow)
        maybeSendHostFin(flow: flow)
    }

    private func retransmitHead(flow: Flow, now: Date) {
        let count = min(flow.mss, flow.sendOffset)
        guard count > 0 else { return }
        let slice = TcpWire.sliceData(flow.unacked, offset: 0, length: count)
        if sendTcp(flow: flow, seq: flow.unackedSeq, flags: TcpWire.flagAck | TcpWire.flagPsh, payload: slice) {
            flow.lastSendAt = now
        }
    }

    private func maybeResumeHostReader(flow: Flow) {
        if flow.readPaused && !flow.sendBlocked && flow.unacked.count < flow.targetBufferLimit {
            flow.readPaused = false
            flow.readSource?.resume()
        }
    }

    private func maybeSendHostFin(flow: Flow) {
        guard flow.hostEof && flow.unacked.isEmpty && !flow.hostFin else { return }
        if sendTcp(flow: flow, seq: flow.unackedSeq, flags: TcpWire.flagFin | TcpWire.flagAck, payload: []) {
            flow.hostFin = true
            flow.unackedSeq &+= 1
            flow.lastSendAt = Date()
        }
    }

    private func pumpGuestSend(flow: Flow) {
        let limit = flow.sendWindowLimit
        while flow.sendOffset < limit {
            let len = min(flow.mss, limit - flow.sendOffset)
            let slice = TcpWire.sliceData(flow.unacked, offset: flow.sendOffset, length: len)
            if sendTcp(flow: flow, seq: flow.nextHostSeq, flags: TcpWire.flagAck | TcpWire.flagPsh, payload: slice) {
                flow.sendOffset += len
                flow.lastSendAt = Date()
            } else {
                flow.sendBlocked = true
                return
            }
        }
    }

    private func openFlow(key: Key, guestIp: UInt32, guestSynSeq: UInt32, rawWindow: UInt16, opts: TcpSynOptions) {
        closeFlow(key)
        let endpoints = TcpSegmentEndpoints(srcIp: key.dstIp, dstIp: guestIp, srcPort: key.dstPort, dstPort: key.guestPort)
        if Flow.activeSocketCount(in: flows.values) >= maxFlows {
            let cutoff = Date().addingTimeInterval(-60)
            for (k, f) in flows where !f.fdClosed && f.lastActivity < cutoff && f.pendingHostWrite.isEmpty && f.unacked.isEmpty {
                sendRst(endpoints: f.endpoints, ack: f.guestNextSeq, seq: f.connected ? f.nextHostSeq : nil)
                closeFlow(k)
            }
        }
        guard Flow.activeSocketCount(in: flows.values) < maxFlows else {
            sendRst(endpoints: endpoints, ack: guestSynSeq &+ 1); return
        }
        while flows.count >= maxFlows * 4, let evict = Flow.oldestClosingGraceKey(in: flows) { closeFlow(evict) }
        let fd = Flow.openNonBlockingSocket(dstIp: key.dstIp, dstPort: key.dstPort)
        guard fd >= 0 else { sendRst(endpoints: endpoints, ack: guestSynSeq &+ 1); return }
        let flow = Flow(key: key, guestIp: guestIp, fd: fd, guestSynSeq: guestSynSeq, opts: opts)
        flow.guestWindow = max(UInt32(rawWindow), UInt32(opts.mss))
        flows[key] = flow
        ensureWriteSource(flow: flow)
    }

    private func ensureWriteSource(flow: Flow) {
        guard flow.writeSource == nil else { return }
        let ws = DispatchSource.makeWriteSource(fileDescriptor: flow.fd, queue: queue)
        flow.writeSource = ws
        ws.setEventHandler { [weak self] in self?.handleHostWritable(flow: flow) }
        ws.resume()
    }

    private func handleHostWritable(flow: Flow) {
        guard flows[flow.key] === flow else { return }
        if !flow.connected {
            var soErr: Int32 = 0
            var len = socklen_t(MemoryLayout<Int32>.size)
            _ = getsockopt(flow.fd, SOL_SOCKET, SO_ERROR, &soErr, &len)
            if soErr != 0 {
                sendRst(endpoints: flow.endpoints, ack: flow.guestNextSeq)
                closeFlow(flow.key)
                return
            }
            flow.connected = true
            flow.unackedSeq &+= 1
            sendSynAck(flow: flow)
        }
        flushHostWrite(flow: flow)
    }

    private func sendSynAck(flow: Flow) {
        let scaleOpt: UInt8? = flow.hostWindowScale > 0 ? flow.hostWindowScale : nil
        let seg = TcpWire.buildSynAckSegment(
            endpoints: flow.endpoints, seq: flow.unackedSeq &- 1, ack: flow.guestNextSeq,
            mss: UInt16(flow.mss), windowScale: scaleOpt
        )
        _ = sendIpPacket(flow.key.dstIp, flow.guestIp, 6, seg)
        flow.lastSendAt = Date()
    }

    private func enqueueHostWrite(flow: Flow, bytes: [UInt8]) {
        flow.pendingHostWrite.append(contentsOf: bytes)
        if flow.connected { flushHostWrite(flow: flow) }
    }

    private func flushHostWrite(flow: Flow) {
        let hadZeroWindow = flow.advertisedWindow == 0
        var drained = false
        while !flow.pendingHostWrite.isEmpty {
            let sent = flow.pendingHostWrite.withUnsafeBytes { Darwin.send(flow.fd, $0.baseAddress!, flow.pendingHostWrite.count, 0) }
            if sent > 0 {
                flow.pendingHostWrite.removeFirst(sent)
                drained = true
            } else if errno == EAGAIN || errno == EWOULDBLOCK {
                ensureWriteSource(flow: flow)
                if hadZeroWindow && drained { _ = sendTcp(flow: flow, seq: flow.nextHostSeq, flags: TcpWire.flagAck, payload: []) }
                return
            } else {
                sendRst(endpoints: flow.endpoints, ack: flow.guestNextSeq, seq: flow.connected ? flow.nextHostSeq : nil)
                closeFlow(flow.key)
                return
            }
        }
        flow.cancelWriteSource()
        if hadZeroWindow && drained { _ = sendTcp(flow: flow, seq: flow.nextHostSeq, flags: TcpWire.flagAck, payload: []) }
        maybeShutdownHostWrite(flow: flow)
    }

    private func maybeShutdownHostWrite(flow: Flow) {
        if flow.guestFin && flow.connected && flow.pendingHostWrite.isEmpty && !flow.hostWriteShutdown && !flow.fdClosed {
            flow.hostWriteShutdown = true
            Darwin.shutdown(flow.fd, SHUT_WR)
        }
        maybeEnterClosingGrace(flow: flow)
    }

    private func maybeEnterClosingGrace(flow: Flow) {
        guard flow.readyForClosingGrace else { return }
        flow.releaseSocket()
        flow.closingDeadline = Date().addingTimeInterval(2.0)
    }

    private func startHostReader(flow: Flow) {
        let rs = DispatchSource.makeReadSource(fileDescriptor: flow.fd, queue: queue)
        flow.readSource = rs
        rs.setEventHandler { [weak self] in self?.handleHostReadable(flow: flow) }
        rs.resume()
    }

    private func handleHostReadable(flow: Flow) {
        guard flows[flow.key] === flow else { return }
        let limit = flow.targetBufferLimit
        let room = limit - flow.unacked.count
        if room <= 0 || flow.sendBlocked {
            if !flow.readPaused {
                flow.readPaused = true
                flow.readSource?.suspend()
            }
            return
        }
        var buf = [UInt8](repeating: 0, count: min(room, Self.maxReadChunk))
        let n = Darwin.recv(flow.fd, &buf, buf.count, 0)
        if n > 0 {
            flow.unacked.append(contentsOf: buf[0..<n]); pumpGuestSend(flow: flow)
            if (flow.sendBlocked || flow.unacked.count >= limit) && !flow.readPaused {
                flow.readPaused = true; flow.readSource?.suspend()
            }
        } else if n == 0 {
            flow.cancelReadSource(); flow.hostEof = true; maybeSendHostFin(flow: flow)
        } else if errno != EAGAIN && errno != EWOULDBLOCK {
            sendRst(endpoints: flow.endpoints, ack: flow.guestNextSeq, seq: flow.connected ? flow.nextHostSeq : nil)
            closeFlow(flow.key)
        }
    }

    @discardableResult
    private func sendTcp(flow: Flow, seq: UInt32, flags: UInt8, payload: [UInt8]) -> Bool {
        sendIpPacket(flow.key.dstIp, flow.guestIp, 6, TcpWire.buildDataSegment(
            endpoints: flow.endpoints, seq: seq, ack: flow.guestNextSeq,
            flags: flags, window: flow.advertisedWindow, payload: payload
        ))
    }

    private func sendStatelessRst(endpoints: TcpSegmentEndpoints, flags: UInt8, seq: UInt32, ack: UInt32) {
        guard (flags & TcpWire.flagFin) == 0 else { return }
        if (flags & TcpWire.flagAck) != 0 {
            _ = sendIpPacket(endpoints.srcIp, endpoints.dstIp, 6, TcpWire.buildRstOnlySegment(endpoints: endpoints, seq: ack))
        } else { sendRst(endpoints: endpoints, ack: seq &+ 1) }
    }

    private func sendRst(endpoints: TcpSegmentEndpoints, ack: UInt32, seq: UInt32? = nil) {
        _ = sendIpPacket(endpoints.srcIp, endpoints.dstIp, 6, TcpWire.buildRstSegment(endpoints: endpoints, ack: ack, seq: seq))
    }

    private func closeFlow(_ key: Key) {
        guard let flow = flows.removeValue(forKey: key) else { return }
        flow.releaseSocket()
    }
}

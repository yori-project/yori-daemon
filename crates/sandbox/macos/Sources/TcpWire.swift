import Foundation

/// Parsed TCP options carried in a guest SYN segment (RFC 793 / RFC 7323).
struct TcpSynOptions {
    let mss: Int
    let windowScale: UInt8?
}

/// IPv4 TCP 4-tuple for building outbound host->guest segments.
struct TcpSegmentEndpoints {
    let srcIp: UInt32
    let dstIp: UInt32
    let srcPort: UInt16
    let dstPort: UInt16
}

/// Wire-level TCP option parsing, segment construction, and safe `Data` slicing
/// shared by `TcpNat` and `yori-vm self-test`.
enum TcpWire {
    static let defaultMss = 1440
    static let minMss = 536
    static let maxWindowScale: UInt8 = 14

    static let flagFin: UInt8 = 0x01
    static let flagSyn: UInt8 = 0x02
    static let flagRst: UInt8 = 0x04
    static let flagPsh: UInt8 = 0x08
    static let flagAck: UInt8 = 0x10

    /// Parse MSS and Window Scale options from a guest SYN segment.
    static func parseSynOptions(_ tcp: [UInt8], dataOffset: Int) -> TcpSynOptions {
        var mss = defaultMss
        var windowScale: UInt8? = nil
        let limit = min(dataOffset, tcp.count)
        var i = 20
        while i < limit {
            let kind = tcp[i]
            if kind == 0 { break }
            if kind == 1 {
                i += 1
                continue
            }
            guard i + 1 < limit else { break }
            let len = Int(tcp[i + 1])
            guard len >= 2, i + len <= limit else { break }
            if kind == 2 && len == 4 {
                let offered = Int(readU16(tcp, i + 2))
                mss = max(minMss, min(defaultMss, offered))
            } else if kind == 3 && len == 3 {
                windowScale = min(maxWindowScale, tcp[i + 2])
            }
            i += len
        }
        return TcpSynOptions(mss: mss, windowScale: windowScale)
    }

    /// Build a SYN-ACK segment advertising MSS and optional RFC 7323 Window Scale.
    /// Per RFC 7323, the 16-bit window field in SYN-ACK is always unscaled.
    static func buildSynAckSegment(
        endpoints: TcpSegmentEndpoints,
        seq: UInt32,
        ack: UInt32,
        mss: UInt16,
        windowScale: UInt8?,
        window: UInt16 = 65535
    ) -> [UInt8] {
        let headerLen = windowScale != nil ? 28 : 24
        var seg = [UInt8](repeating: 0, count: headerLen)
        writeU16(&seg, 0, endpoints.srcPort)
        writeU16(&seg, 2, endpoints.dstPort)
        writeU32(&seg, 4, seq)
        writeU32(&seg, 8, ack)
        seg[12] = UInt8((headerLen / 4) << 4)
        seg[13] = flagSyn | flagAck
        writeU16(&seg, 14, window)
        seg[20] = 2
        seg[21] = 4
        writeU16(&seg, 22, mss)
        if let scale = windowScale {
            seg[24] = 1 // NOP padding to 4-byte boundary
            seg[25] = 3 // Window Scale option
            seg[26] = 3
            seg[27] = scale
        }
        let csum = transportChecksum(srcIp: endpoints.srcIp, dstIp: endpoints.dstIp, proto: 6, segment: seg)
        writeU16(&seg, 16, csum)
        return seg
    }

    /// Build a standard 20-byte-header TCP segment with optional payload.
    static func buildDataSegment(
        endpoints: TcpSegmentEndpoints,
        seq: UInt32,
        ack: UInt32,
        flags: UInt8,
        window: UInt16,
        payload: [UInt8]
    ) -> [UInt8] {
        var seg = [UInt8](repeating: 0, count: 20 + payload.count)
        writeU16(&seg, 0, endpoints.srcPort)
        writeU16(&seg, 2, endpoints.dstPort)
        writeU32(&seg, 4, seq)
        writeU32(&seg, 8, ack)
        seg[12] = 0x50
        seg[13] = flags
        writeU16(&seg, 14, window)
        if !payload.isEmpty {
            seg.replaceSubrange(20..<(20 + payload.count), with: payload)
        }
        let csum = transportChecksum(srcIp: endpoints.srcIp, dstIp: endpoints.dstIp, proto: 6, segment: seg)
        writeU16(&seg, 16, csum)
        return seg
    }

    /// Build a TCP RST+ACK segment. Pass `seq` (the host's `nextHostSeq`) for
    /// established flows so Linux accepts the in-window reset immediately; leave
    /// `seq` nil when rejecting an initial SYN or unknown flow.
    static func buildRstSegment(endpoints: TcpSegmentEndpoints, ack: UInt32, seq: UInt32? = nil) -> [UInt8] {
        var seg = [UInt8](repeating: 0, count: 20)
        writeU16(&seg, 0, endpoints.srcPort)
        writeU16(&seg, 2, endpoints.dstPort)
        writeU32(&seg, 4, seq ?? 0)
        writeU32(&seg, 8, ack)
        seg[12] = 0x50
        seg[13] = flagRst | flagAck
        let csum = transportChecksum(srcIp: endpoints.srcIp, dstIp: endpoints.dstIp, proto: 6, segment: seg)
        writeU16(&seg, 16, csum)
        return seg
    }

    /// Build an RFC 793 RST-only segment (no ACK flag, `seq = incoming.ack`)
    /// for unknown flows whose incoming segment carried ACK, so established
    /// Linux guest sockets accept the reset immediately.
    static func buildRstOnlySegment(endpoints: TcpSegmentEndpoints, seq: UInt32) -> [UInt8] {
        var seg = [UInt8](repeating: 0, count: 20)
        writeU16(&seg, 0, endpoints.srcPort)
        writeU16(&seg, 2, endpoints.dstPort)
        writeU32(&seg, 4, seq)
        seg[12] = 0x50
        seg[13] = flagRst
        let csum = transportChecksum(srcIp: endpoints.srcIp, dstIp: endpoints.dstIp, proto: 6, segment: seg)
        writeU16(&seg, 16, csum)
        return seg
    }

    /// Copy `length` bytes from `data` starting at relative `offset`, safe even
    /// when `data.startIndex != 0` after `Data.removeFirst`.
    static func sliceData(_ data: Data, offset: Int, length: Int) -> [UInt8] {
        guard length > 0, offset >= 0, offset + length <= data.count else { return [] }
        let start = data.index(data.startIndex, offsetBy: offset)
        let end = data.index(start, offsetBy: length)
        return Array(data[start..<end])
    }
}

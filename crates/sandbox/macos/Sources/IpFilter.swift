import Darwin
import Foundation

/// Fail-closed IPv4 address policy that blocks RFC1918, CGNAT, loopback,
/// link-local, multicast, reserved ranges, and the Mac host's active local
/// interface subnets.
struct IpFilter: Equatable {
    struct Subnet: Equatable {
        let network: UInt32
        let mask: UInt32
    }

    let hostSubnets: [Subnet]
    let discoveryFailed: Bool

    init(hostSubnets: [Subnet]? = IpFilter.discoverHostSubnets()) {
        if let subnets = hostSubnets {
            self.hostSubnets = subnets
            self.discoveryFailed = false
        } else {
            self.hostSubnets = []
            self.discoveryFailed = true
        }
    }

    /// Returns true when `ip` (host-order IPv4) must NEVER be reached from the VM.
    func isBlocked(_ ip: UInt32) -> Bool {
        if discoveryFailed { return true }
        let a = (ip >> 24) & 0xFF
        let b = (ip >> 16) & 0xFF
        let c = (ip >> 8) & 0xFF
        if a == 0 || a == 10 || a == 127 { return true }
        if a == 100 && (b >= 64 && b <= 127) { return true }       // 100.64.0.0/10 CGNAT / Tailscale
        if a == 169 && b == 254 { return true }                     // 169.254.0.0/16 link-local / cloud metadata
        if a == 172 && (b >= 16 && b <= 31) { return true }         // 172.16.0.0/12
        if a == 192 && b == 0 && c == 0 { return true }             // 192.0.0.0/24
        if a == 192 && b == 168 { return true }                     // 192.168.0.0/16
        if a == 198 && (b == 18 || b == 19) { return true }         // 198.18.0.0/15 benchmark
        if a >= 224 { return true }                                 // multicast + reserved + broadcast
        for sub in hostSubnets {
            if sub.mask != 0 && (ip & sub.mask) == (sub.network & sub.mask) {
                return true
            }
        }
        return false
    }

    /// Inspect a raw DNS wire response and check whether any answer A record
    /// resolves to a blocked LAN/loopback/private address (anti-rebinding).
    func dnsResponseContainsBlockedAddress(_ packet: [UInt8]) -> Bool {
        guard packet.count >= 12 else { return true }
        let qdCount = Int(readU16(packet, 4))
        let anCount = Int(readU16(packet, 6))
        var offset = 12
        for _ in 0..<qdCount {
            guard let next = skipDnsName(packet, offset), next + 4 <= packet.count else { return true }
            offset = next + 4
        }
        for _ in 0..<anCount {
            guard let next = skipDnsName(packet, offset), next + 10 <= packet.count else { return true }
            let rrType = readU16(packet, next)
            let rdLen = Int(readU16(packet, next + 8))
            let rdata = next + 10
            guard rdata + rdLen <= packet.count else { return true }
            if rrType == 1 && rdLen == 4 {
                let ip = readU32(packet, rdata)
                if isBlocked(ip) { return true }
            } else if rrType == 28 && rdLen == 16 {
                // Reject non-global IPv6 answers (::1, fe80::/10, fc00::/7).
                let first = packet[rdata]
                if first == 0 || (first & 0xFE) == 0xFC || (first == 0xFE && (packet[rdata + 1] & 0xC0) == 0x80) {
                    return true
                }
            }
            offset = rdata + rdLen
        }
        return false
    }

    /// Rewrite a DNS query into a REFUSED response when an answer resolved to a
    /// blocked LAN address.
    static func dnsRefusedReply(forQuery query: [UInt8]) -> [UInt8] {
        dnsErrorReply(forQuery: query, rcode: 5)
    }

    /// Rewrite a DNS query into a SERVFAIL response when DNS concurrency is saturated.
    static func dnsServfailReply(forQuery query: [UInt8]) -> [UInt8] {
        dnsErrorReply(forQuery: query, rcode: 2)
    }

    /// Build a DNS response with TC=1 (truncated) and RCODE=0 so the guest
    /// stub resolver retries over the TCP DNS proxy.
    static func dnsTruncatedReply(forQuery query: [UInt8]) -> [UInt8] {
        guard query.count >= 12 else { return [] }
        let qdCount = Int(readU16(query, 4))
        var offset = 12
        for _ in 0..<qdCount {
            guard let next = skipDnsName(query, offset), next + 4 <= query.count else { break }
            offset = next + 4
        }
        var reply = Array(query[0..<offset])
        reply[2] = 0x82 | (query[2] & 0x01) // QR=1, TC=1, preserve RD
        reply[3] = 0x80 // RA=1, RCODE=0
        reply[6] = 0; reply[7] = 0; reply[8] = 0; reply[9] = 0; reply[10] = 0; reply[11] = 0
        return reply
    }

    private static func dnsErrorReply(forQuery query: [UInt8], rcode: UInt8) -> [UInt8] {
        guard query.count >= 12 else { return [] }
        var reply = query
        reply[2] = 0x81 // QR=1, RD=1
        reply[3] = 0x80 | (rcode & 0x0F)
        reply[6] = 0; reply[7] = 0
        reply[8] = 0; reply[9] = 0
        reply[10] = 0; reply[11] = 0
        return reply
    }

    /// Discover active IPv4 interface subnets and routed VPN/static prefixes on
    /// the macOS host via `getifaddrs` plus `/usr/sbin/netstat -rn -f inet`.
    /// Returns `nil` on failure so callers fail closed instead of allowing
    /// host/LAN/VPN egress.
    static func discoverHostSubnets() -> [Subnet]? {
        var list: UnsafeMutablePointer<ifaddrs>?
        guard getifaddrs(&list) == 0, let first = list else { return nil }
        defer { freeifaddrs(first) }
        var result: [Subnet] = []
        var vpnInterfaces: Set<String> = []
        var cur: UnsafeMutablePointer<ifaddrs>? = first
        while let node = cur {
            let ifName = String(cString: node.pointee.ifa_name)
            let flags = Int32(node.pointee.ifa_flags)
            if (flags & IFF_POINTOPOINT) != 0 || isVpnInterfaceName(ifName) {
                vpnInterfaces.insert(ifName)
            }
            if let addr = node.pointee.ifa_addr, addr.pointee.sa_family == sa_family_t(AF_INET),
               let mask = node.pointee.ifa_netmask {
                let ip = addr.withMemoryRebound(to: sockaddr_in.self, capacity: 1) {
                    UInt32(bigEndian: $0.pointee.sin_addr.s_addr)
                }
                let netmask = mask.withMemoryRebound(to: sockaddr_in.self, capacity: 1) {
                    UInt32(bigEndian: $0.pointee.sin_addr.s_addr)
                }
                if netmask != 0 {
                    result.append(Subnet(network: ip & netmask, mask: netmask))
                }
                result.append(Subnet(network: ip, mask: 0xFFFF_FFFF))
            }
            cur = node.pointee.ifa_next
        }
        guard let routed = discoverRoutedSubnets(vpnInterfaces: vpnInterfaces) else {
            return nil
        }
        result.append(contentsOf: routed)
        return result
    }

    private static func isVpnInterfaceName(_ name: String) -> Bool {
        name.hasPrefix("utun") || name.hasPrefix("ipsec") || name.hasPrefix("ppp")
            || name.hasPrefix("tun") || name.hasPrefix("tap") || name.hasPrefix("wg")
    }

    private static func discoverRoutedSubnets(vpnInterfaces: Set<String>) -> [Subnet]? {
        let proc = Process()
        proc.executableURL = URL(fileURLWithPath: "/usr/sbin/netstat")
        proc.arguments = ["-rn", "-f", "inet"]
        let pipe = Pipe()
        proc.standardOutput = pipe
        proc.standardError = FileHandle.nullDevice
        do {
            try proc.run()
        } catch {
            return nil
        }
        let data = pipe.fileHandleForReading.readDataToEndOfFile()
        proc.waitUntilExit()
        guard proc.terminationStatus == 0, let text = String(data: data, encoding: .utf8) else {
            return nil
        }
        return parseRoutedSubnets(netstatOutput: text, vpnInterfaces: vpnInterfaces)
    }

    /// Parse macOS `netstat -rn -f inet` output for active VPN-routed and
    /// non-default static IPv4 destinations, exempting only complementary
    /// full-tunnel split-default pairs (`0.0.0.0/1` + `128.0.0.0/1` on the same
    /// interface). Returns `nil` when the routing table cannot be parsed so
    /// callers fail closed.
    static func parseRoutedSubnets(netstatOutput: String, vpnInterfaces _: Set<String>) -> [Subnet]? {
        var routes: [(network: UInt32, mask: UInt32, prefix: Int, iface: String)] = []
        var halfMaskByIface: [String: UInt8] = [:]
        var layout: RouteTableLayout? = nil
        for rawLine in netstatOutput.split(separator: "\n") {
            let parts = rawLine.split(whereSeparator: { $0 == " " || $0 == "\t" })
            guard !parts.isEmpty else { continue }
            if parts[0] == "Destination" {
                guard let parsed = parseRouteHeader(parts) else { return nil }
                layout = parsed
                continue
            }
            guard let activeLayout = layout else { continue }
            switch parseRouteRow(parts, layout: activeLayout) {
            case .skip:
                continue
            case .invalid:
                return nil
            case .route(let network, let mask, let prefix, let iface):
                if prefix == 1 {
                    let net = network & mask
                    if net == 0x0000_0000 { halfMaskByIface[iface, default: 0] |= 1 }
                    if net == 0x8000_0000 { halfMaskByIface[iface, default: 0] |= 2 }
                }
                routes.append((network, mask, prefix, iface))
            }
        }
        guard layout != nil else { return nil }
        return routes.compactMap { route in
            if route.prefix == 1 && halfMaskByIface[route.iface] == 3 {
                return nil
            }
            return Subnet(network: route.network & route.mask, mask: route.mask)
        }
    }

    private struct RouteTableLayout {
        let flagsIndex: Int
        let netifIndex: Int
    }

    private static func parseRouteHeader(_ parts: [Substring]) -> RouteTableLayout? {
        switch parts.map(String.init) {
        case ["Destination", "Gateway", "Flags", "Netif"], ["Destination", "Gateway", "Flags", "Netif", "Expire"]:
            return RouteTableLayout(flagsIndex: 2, netifIndex: 3)
        case ["Destination", "Gateway", "Flags", "Refs", "Use", "Netif"],
             ["Destination", "Gateway", "Flags", "Refs", "Use", "Netif", "Expire"]:
            return RouteTableLayout(flagsIndex: 2, netifIndex: 5)
        default:
            return nil
        }
    }

    private enum RouteRowResult {
        case skip, invalid
        case route(network: UInt32, mask: UInt32, prefix: Int, iface: String)
    }

    private static func parseRouteRow(_ parts: [Substring], layout: RouteTableLayout) -> RouteRowResult {
        guard parts.count > max(layout.flagsIndex, layout.netifIndex) else { return .invalid }
        let (dst, flags, iface) = (String(parts[0]), String(parts[layout.flagsIndex]), String(parts[layout.netifIndex]))
        guard isValidRouteFlags(flags), !iface.isEmpty else { return .invalid }
        if dst == "default" || !flags.contains("U") || flags.contains("R") || flags.contains("B") { return .skip }
        guard let (network, mask, prefix) = parseNetstatDestination(dst) else { return .invalid }
        return .route(network: network, mask: mask, prefix: prefix, iface: iface)
    }

    private static func isValidRouteFlags(_ flags: String) -> Bool {
        var hasLetter = false
        for s in flags.unicodeScalars {
            let v = s.value
            if (65...90).contains(v) || (97...122).contains(v) { hasLetter = true }
            else if v != 49 && v != 50 && v != 51 { return false }
        }
        return hasLetter
    }

    private static func parseNetstatDestination(_ dst: String) -> (UInt32, UInt32, Int)? {
        let split = dst.split(separator: "/", omittingEmptySubsequences: false)
        guard split.count == 1 || split.count == 2 else { return nil }
        let octets = split[0].split(separator: ".", omittingEmptySubsequences: false)
        guard (1...4).contains(octets.count) else { return nil }
        var bytes: [UInt32] = [0, 0, 0, 0]
        for (idx, part) in octets.enumerated() {
            guard !part.isEmpty, part.allSatisfy({ $0.isASCII && $0.isNumber }), let val = UInt32(part), val <= 255 else { return nil }
            bytes[idx] = val
        }
        let prefix: Int
        if split.count == 2 {
            let p = split[1]
            guard !p.isEmpty, p.allSatisfy({ $0.isASCII && $0.isNumber }), let parsed = Int(p), (1...32).contains(parsed) else { return nil }
            prefix = parsed
        } else {
            prefix = octets.count == 4 ? 32 : octets.count * 8
        }
        let ip = (bytes[0] << 24) | (bytes[1] << 16) | (bytes[2] << 8) | bytes[3]
        let mask: UInt32 = prefix == 32 ? 0xFFFF_FFFF : (~UInt32(0) << UInt32(32 - prefix))
        return (ip, mask, prefix)
    }

    /// Parse upstream public internet nameservers from `/etc/resolv.conf`,
    /// rejecting any resolver blocked by `self` (loopback, RFC1918, host
    /// subnets) and falling back to public resolvers so guest DNS queries
    /// never touch host loopback or LAN resolvers.
    func allowedResolvers() -> [String] {
        var found: [String] = []
        if let text = try? String(contentsOfFile: "/etc/resolv.conf", encoding: .utf8) {
            for line in text.split(separator: "\n") {
                let parts = line.split(whereSeparator: { $0 == " " || $0 == "\t" })
                if parts.count >= 2 && parts[0] == "nameserver" {
                    let candidate = String(parts[1])
                    let raw = inet_addr(candidate)
                    if raw != INADDR_NONE && !isBlocked(UInt32(bigEndian: raw)) {
                        found.append(candidate)
                    }
                }
            }
        }
        if found.isEmpty {
            found = ["1.1.1.1", "9.9.9.9"].filter {
                let raw = inet_addr($0)
                return raw != INADDR_NONE && !isBlocked(UInt32(bigEndian: raw))
            }
        }
        return found
    }
}

private func skipDnsName(_ pkt: [UInt8], _ start: Int) -> Int? {
    var i = start
    var jumps = 0
    while i < pkt.count {
        let len = Int(pkt[i])
        if len == 0 { return i + 1 }
        if (len & 0xC0) == 0xC0 {
            guard i + 1 < pkt.count else { return nil }
            return i + 2
        }
        i += 1 + len
        jumps += 1
        if jumps > 128 { return nil }
    }
    return nil
}

// MARK: - Network Byte Helpers & Checksums

@inline(__always)
func readU16(_ buf: [UInt8], _ offset: Int) -> UInt16 {
    (UInt16(buf[offset]) << 8) | UInt16(buf[offset + 1])
}

@inline(__always)
func readU32(_ buf: [UInt8], _ offset: Int) -> UInt32 {
    (UInt32(buf[offset]) << 24)
        | (UInt32(buf[offset + 1]) << 16)
        | (UInt32(buf[offset + 2]) << 8)
        | UInt32(buf[offset + 3])
}

@inline(__always)
func writeU16(_ buf: inout [UInt8], _ offset: Int, _ val: UInt16) {
    buf[offset] = UInt8(val >> 8)
    buf[offset + 1] = UInt8(val & 0xFF)
}

@inline(__always)
func writeU32(_ buf: inout [UInt8], _ offset: Int, _ val: UInt32) {
    buf[offset] = UInt8((val >> 24) & 0xFF)
    buf[offset + 1] = UInt8((val >> 16) & 0xFF)
    buf[offset + 2] = UInt8((val >> 8) & 0xFF)
    buf[offset + 3] = UInt8(val & 0xFF)
}

func ipChecksum(_ bytes: ArraySlice<UInt8>) -> UInt16 {
    var sum: UInt32 = 0
    var i = bytes.startIndex
    while i + 1 < bytes.endIndex {
        sum += (UInt32(bytes[i]) << 8) | UInt32(bytes[i + 1])
        i += 2
    }
    if i < bytes.endIndex {
        sum += UInt32(bytes[i]) << 8
    }
    while (sum >> 16) != 0 {
        sum = (sum & 0xFFFF) + (sum >> 16)
    }
    return ~UInt16(sum & 0xFFFF)
}

func transportChecksum(srcIp: UInt32, dstIp: UInt32, proto: UInt8, segment: [UInt8]) -> UInt16 {
    var sum: UInt32 = 0
    sum += (srcIp >> 16) & 0xFFFF
    sum += srcIp & 0xFFFF
    sum += (dstIp >> 16) & 0xFFFF
    sum += dstIp & 0xFFFF
    sum += UInt32(proto)
    sum += UInt32(segment.count)
    var i = 0
    while i + 1 < segment.count {
        sum += (UInt32(segment[i]) << 8) | UInt32(segment[i + 1])
        i += 2
    }
    if i < segment.count {
        sum += UInt32(segment[i]) << 8
    }
    while (sum >> 16) != 0 {
        sum = (sum & 0xFFFF) + (sum >> 16)
    }
    return ~UInt16(sum & 0xFFFF)
}

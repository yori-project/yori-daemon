import Darwin
import Foundation

/// Fail-closed IPv4 address policy that blocks RFC1918, CGNAT, loopback,
/// link-local, multicast, reserved ranges, and the Mac host's active local
/// interface subnets.
struct IpFilter: Equatable {
    struct Subnet: Equatable {
        let network: UInt32
        let mask: UInt32

        func covers(_ other: Subnet) -> Bool {
            mask != 0 && (mask & other.mask) == mask && (other.network & mask) == (network & mask)
        }
    }

    private static let staticBlockedSubnets: [Subnet] = [
        Subnet(network: 0x0000_0000, mask: 0xFF00_0000), // 0.0.0.0/8
        Subnet(network: 0x0A00_0000, mask: 0xFF00_0000), // 10.0.0.0/8
        Subnet(network: 0x6440_0000, mask: 0xFFC0_0000), // 100.64.0.0/10 CGNAT / Tailscale
        Subnet(network: 0x7F00_0000, mask: 0xFF00_0000), // 127.0.0.0/8 loopback
        Subnet(network: 0xA9FE_0000, mask: 0xFFFF_0000), // 169.254.0.0/16 link-local / cloud metadata
        Subnet(network: 0xAC10_0000, mask: 0xFFF0_0000), // 172.16.0.0/12
        Subnet(network: 0xC000_0000, mask: 0xFFFF_FF00), // 192.0.0.0/24
        Subnet(network: 0xC0A8_0000, mask: 0xFFFF_0000), // 192.168.0.0/16
        Subnet(network: 0xC612_0000, mask: 0xFFFE_0000), // 198.18.0.0/15 benchmark
        Subnet(network: 0xE000_0000, mask: 0xE000_0000), // 224.0.0.0/3 multicast + reserved + broadcast
    ]

    let hostSubnets: [Subnet]
    let discoveryFailed: Bool

    init(hostSubnets: [Subnet]? = IpFilter.discoverHostSubnets()) {
        if let subnets = hostSubnets {
            self.hostSubnets = Self.normalizeHostSubnets(subnets)
            self.discoveryFailed = false
        } else {
            self.hostSubnets = []
            self.discoveryFailed = true
        }
    }

    private static func normalizeHostSubnets(_ raw: [Subnet]) -> [Subnet] {
        let filtered = raw.compactMap { sub -> Subnet? in
            guard sub.mask != 0 else { return nil }
            let canonical = Subnet(network: sub.network & sub.mask, mask: sub.mask)
            return staticBlockedSubnets.contains(where: { $0.covers(canonical) }) ? nil : canonical
        }.sorted { lhs, rhs in
            lhs.mask != rhs.mask ? lhs.mask < rhs.mask : lhs.network < rhs.network
        }
        var minimal: [Subnet] = []
        for sub in filtered where !minimal.contains(where: { $0.covers(sub) }) {
            minimal.append(sub)
        }
        return minimal
    }

    /// Returns true when `ip` (host-order IPv4) must NEVER be reached from the VM.
    func isBlocked(_ ip: UInt32) -> Bool {
        if discoveryFailed { return true }
        let host = Subnet(network: ip, mask: 0xFFFF_FFFF)
        if Self.staticBlockedSubnets.contains(where: { $0.covers(host) }) { return true }
        return hostSubnets.contains(where: { $0.covers(host) })
    }

    static func runNormalizationSelfTest(_ check: (Bool, String) -> Void) {
        let eqA = IpFilter(hostSubnets: [.init(network: 0xC0A8_012A, mask: 0xFFFF_FFFF), .init(network: 0xC633_6400, mask: 0xFFFF_FF00)])
        let eqB = IpFilter(hostSubnets: [.init(network: 0xC633_6499, mask: 0xFFFF_FFFF), .init(network: 0xC633_6400, mask: 0xFFFF_FF00), .init(network: 0x0A00_0005, mask: 0xFFFF_FFFF)])
        let diff = IpFilter(hostSubnets: [.init(network: 0xCB00_7100, mask: 0xFFFF_FF00)])
        check(eqA == eqB && eqA != diff, "normalized IpFilter must ignore redundant LAN/covered host routes and order")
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

    private static let routeDiscoveryTimeoutSecs: TimeInterval = 5.0
    private static let maxRouteOutputBytes = 2 * 1024 * 1024

    private static func discoverRoutedSubnets(vpnInterfaces: Set<String>) -> [Subnet]? {
        guard let data = runBoundedCommand(
            executable: "/usr/sbin/netstat",
            arguments: ["-rn", "-f", "inet"],
            timeoutSecs: routeDiscoveryTimeoutSecs,
            maxBytes: maxRouteOutputBytes
        ), let text = String(data: data, encoding: .utf8) else {
            return nil
        }
        return parseRoutedSubnets(netstatOutput: text, vpnInterfaces: vpnInterfaces)
    }

    static func runBoundedCommand(
        executable: String,
        arguments: [String],
        timeoutSecs: TimeInterval,
        maxBytes: Int
    ) -> Data? {
        var fds: [Int32] = [-1, -1]
        guard Darwin.pipe(&fds) == 0 else { return nil }
        _ = fcntl(fds[0], F_SETFD, FD_CLOEXEC)
        _ = fcntl(fds[1], F_SETFD, FD_CLOEXEC)
        let readFd = fds[0]
        defer { Darwin.close(readFd) }
        let writeHandle = FileHandle(fileDescriptor: fds[1], closeOnDealloc: true)
        let proc = Process()
        proc.executableURL = URL(fileURLWithPath: executable)
        proc.arguments = arguments
        proc.standardOutput = writeHandle
        proc.standardError = FileHandle.nullDevice
        proc.standardInput = FileHandle.nullDevice
        do { try proc.run() } catch { return nil }
        try? writeHandle.close()
        let deadline = ProcessInfo.processInfo.systemUptime + timeoutSecs
        guard let data = readPipeBounded(fd: readFd, monoDeadline: deadline, maxBytes: maxBytes),
              waitForExitBounded(proc: proc, monoDeadline: deadline),
              proc.terminationStatus == 0 else {
            terminateAndReap(proc)
            return nil
        }
        return data
    }

    private static func readPipeBounded(fd: Int32, monoDeadline: TimeInterval, maxBytes: Int) -> Data? {
        let flags = fcntl(fd, F_GETFL, 0)
        if flags != -1 { _ = fcntl(fd, F_SETFL, flags | O_NONBLOCK) }
        var data = Data()
        var buf = [UInt8](repeating: 0, count: 4096)
        while true {
            let remSecs = monoDeadline - ProcessInfo.processInfo.systemUptime
            if remSecs <= 0 { return nil }
            var pfd = pollfd(fd: fd, events: Int16(POLLIN), revents: 0)
            let pr = Darwin.poll(&pfd, 1, Int32(max(1.0, min(200.0, ceil(remSecs * 1000.0)))))
            if pr < 0 { if errno == EINTR { continue }; return nil }
            if pr == 0 { continue }
            while true {
                let n = Darwin.read(fd, &buf, buf.count)
                if n > 0 {
                    if data.count + n > maxBytes { return nil }
                    data.append(contentsOf: buf[0..<n])
                } else if n == 0 { return data }
                else if errno == EAGAIN || errno == EWOULDBLOCK { break }
                else if errno == EINTR { continue }
                else { return nil }
            }
        }
    }

    private static func waitForExitBounded(proc: Process, monoDeadline: TimeInterval) -> Bool {
        while proc.isRunning {
            if ProcessInfo.processInfo.systemUptime >= monoDeadline { return false }
            usleep(5_000)
        }
        proc.waitUntilExit()
        return true
    }

    private static func terminateAndReap(_ proc: Process) {
        let pid = proc.processIdentifier
        if proc.isRunning {
            proc.terminate()
            let grace = ProcessInfo.processInfo.systemUptime + 0.1
            while proc.isRunning && ProcessInfo.processInfo.systemUptime < grace { usleep(5_000) }
            if proc.isRunning && pid > 0 { _ = Darwin.kill(pid, SIGKILL) }
        }
        proc.waitUntilExit()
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

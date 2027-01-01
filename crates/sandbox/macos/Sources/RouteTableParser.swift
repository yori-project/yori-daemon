import Foundation

/// Fail-closed parser for macOS `netstat -rn -f inet` routing tables.
extension IpFilter {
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
        let hasExpire: Bool
    }

    private static func parseRouteHeader(_ parts: [Substring]) -> RouteTableLayout? {
        switch parts.map(String.init) {
        case ["Destination", "Gateway", "Flags", "Netif"]:
            return RouteTableLayout(flagsIndex: 2, netifIndex: 3, hasExpire: false)
        case ["Destination", "Gateway", "Flags", "Netif", "Expire"]:
            return RouteTableLayout(flagsIndex: 2, netifIndex: 3, hasExpire: true)
        case ["Destination", "Gateway", "Flags", "Refs", "Use", "Netif"]:
            return RouteTableLayout(flagsIndex: 2, netifIndex: 5, hasExpire: false)
        case ["Destination", "Gateway", "Flags", "Refs", "Use", "Netif", "Expire"]:
            return RouteTableLayout(flagsIndex: 2, netifIndex: 5, hasExpire: true)
        default:
            return nil
        }
    }

    private enum RouteRowResult {
        case skip, invalid
        case route(network: UInt32, mask: UInt32, prefix: Int, iface: String)
    }

    private static func parseRouteRow(_ parts: [Substring], layout: RouteTableLayout) -> RouteRowResult {
        guard hasValidRouteColumns(parts, layout: layout) else { return .invalid }
        let (dst, flags, iface) = (String(parts[0]), String(parts[layout.flagsIndex]), String(parts[layout.netifIndex]))
        guard isValidRouteFlags(flags), isValidInterfaceName(iface) else { return .invalid }
        if dst == "default" { return .skip }
        guard let (network, mask, prefix) = parseNetstatDestination(dst) else { return .invalid }
        if !flags.contains("U") || flags.contains("R") || flags.contains("B") { return .skip }
        return .route(network: network, mask: mask, prefix: prefix, iface: iface)
    }

    private static func hasValidRouteColumns(_ parts: [Substring], layout: RouteTableLayout) -> Bool {
        let minCols = layout.netifIndex + 1
        let maxCols = layout.hasExpire ? minCols + 1 : minCols
        guard (minCols...maxCols).contains(parts.count) else { return false }
        if layout.netifIndex == 5 && (!isAsciiDigits(parts[3]) || !isAsciiDigits(parts[4])) { return false }
        if parts.count == minCols + 1 && !isValidExpireToken(parts[minCols]) { return false }
        return true
    }

    private static func isValidRouteFlags(_ flags: String) -> Bool {
        // Exact Darwin netstat/route.c RTF_* flag characters.
        let valid: Set<UInt32> = Set("UGHRDMmCXLS12Wc3BIiYrgdb".unicodeScalars.map(\.value))
        var hasLetter = false
        for s in flags.unicodeScalars {
            guard valid.contains(s.value) else { return false }
            if (65...90).contains(s.value) || (97...122).contains(s.value) { hasLetter = true }
        }
        return hasLetter
    }

    private static func isValidInterfaceName(_ iface: String) -> Bool {
        guard let first = iface.unicodeScalars.first, isAsciiLetter(first) else { return false }
        return iface.unicodeScalars.allSatisfy { s in
            isAsciiLetter(s) || (48...57).contains(s.value) || s == "_" || s == "-" || s == "."
        }
    }

    private static func isAsciiLetter(_ s: UnicodeScalar) -> Bool {
        (65...90).contains(s.value) || (97...122).contains(s.value)
    }

    private static func isAsciiDigits(_ tok: Substring) -> Bool {
        !tok.isEmpty && tok.allSatisfy { $0.isASCII && $0.isNumber }
    }

    private static func isValidExpireToken(_ tok: Substring) -> Bool {
        tok == "!" || isAsciiDigits(tok) || (tok.hasPrefix("-") && isAsciiDigits(tok.dropFirst()))
    }

    private static func parseNetstatDestination(_ dst: String) -> (UInt32, UInt32, Int)? {
        let split = dst.split(separator: "/", omittingEmptySubsequences: false)
        guard split.count == 1 || split.count == 2 else { return nil }
        let octets = split[0].split(separator: ".", omittingEmptySubsequences: false)
        guard (1...4).contains(octets.count) else { return nil }
        var bytes: [UInt32] = [0, 0, 0, 0]
        for (idx, part) in octets.enumerated() {
            guard isAsciiDigits(part), let val = UInt32(part), val <= 255 else { return nil }
            bytes[idx] = val
        }
        let prefix: Int
        if split.count == 2 {
            guard isAsciiDigits(split[1]), let parsed = Int(split[1]), (1...32).contains(parsed) else { return nil }
            prefix = parsed
        } else {
            prefix = octets.count == 4 ? 32 : octets.count * 8
        }
        let ip = (bytes[0] << 24) | (bytes[1] << 16) | (bytes[2] << 8) | bytes[3]
        let mask: UInt32 = prefix == 32 ? 0xFFFF_FFFF : (~UInt32(0) << UInt32(32 - prefix))
        return (ip, mask, prefix)
    }
}

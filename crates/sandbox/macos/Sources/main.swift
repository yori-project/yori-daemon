import Darwin
import Foundation
import Virtualization

@_silgen_name("flock")
private func c_flock(_ fd: Int32, _ operation: Int32) -> Int32

private final class SendableBox<T>: @unchecked Sendable {
    var value: T?
}

@main
struct YoriVmMain {
    static func main() {
        let args = CommandLine.arguments
        if args.count >= 2 && args[1] == "protocol-version" {
            print("2")
            exit(0)
        }
        if args.count >= 2 && args[1] == "self-test" {
            runSelfTests()
            exit(0)
        }
        guard args.count >= 4, args[1] == "run", args[2] == "--launch" else {
            fputs("usage: yori-vm run --launch <launch.json> | yori-vm self-test | yori-vm protocol-version\n", stderr)
            exit(2)
        }
        raiseSoftNofileLimit()
        let launchPath = args[3]
        guard let data = try? Data(contentsOf: URL(fileURLWithPath: launchPath)),
              let spec = try? JSONDecoder().decode(LaunchSpec.self, from: data) else {
            fputs("yori-vm: could not read launch spec at \(launchPath)\n", stderr)
            exit(1)
        }

        let state = VmState(
            network: spec.network,
            configHash: spec.config_hash,
            generation: spec.generation,
            effectiveCpus: spec.cpus,
            effectiveMemoryMiB: spec.memory_mib,
            dynamicMemory: spec.dynamic_memory ?? false,
            effectiveMounts: spec.mounts
        )
        let vmLockFd = acquireVmLock(stateDir: spec.state_dir)
        guard vmLockFd >= 0 else {
            fputs("yori-vm: another sandbox VM instance is already running for \(spec.state_dir)\n", stderr)
            exit(1)
        }
        let serverBox = SendableBox<ControlServer>()
        let runnerBox = SendableBox<VmRunner>()

        let runner = VmRunner(spec: spec, state: state) {
            serverBox.value?.stop()
            Darwin.close(vmLockFd)
            exit(0)
        }
        runnerBox.value = runner

        do {
            let server = try ControlServer(
                socketPath: spec.control_socket,
                state: state,
                onStop: { runnerBox.value?.requestStop() },
                onClone: { cloneSpec in
                    runnerBox.value?.cloneProject(cloneSpec)
                        ?? GuestCloneReply(ok: false, guest_path: nil, method: nil, error: "runner gone")
                }
            )
            serverBox.value = server
            try runner.start()
            server.start()
            installSignalHandlers(onStop: { runnerBox.value?.requestStop() })
            dispatchMain()
        } catch {
            state.markError("startup error: \(error.localizedDescription)")
            fputs("yori-vm: \(error.localizedDescription)\n", stderr)
            serverBox.value?.stop()
            exit(1)
        }
    }

    private static func raiseSoftNofileLimit() {
        var lim = rlimit()
        guard getrlimit(RLIMIT_NOFILE, &lim) == 0 else { return }
        let target: rlim_t = min(lim.rlim_max, 4096)
        if lim.rlim_cur < target {
            lim.rlim_cur = target
            _ = setrlimit(RLIMIT_NOFILE, &lim)
        }
    }

    private static func acquireVmLock(stateDir: String) -> Int32 {
        let lockPath = stateDir + "/vm.lock"
        if let raw = ProcessInfo.processInfo.environment["YORI_VM_LOCK_FD"],
           let inherited = Int32(raw), inherited >= 3 {
            var fdStat = stat()
            var pathStat = stat()
            if fstat(inherited, &fdStat) == 0,
               lstat(lockPath, &pathStat) == 0,
               (pathStat.st_mode & S_IFMT) == S_IFREG,
               fdStat.st_dev == pathStat.st_dev,
               fdStat.st_ino == pathStat.st_ino,
               c_flock(inherited, LOCK_EX | LOCK_NB) == 0 {
                _ = fcntl(inherited, F_SETFD, FD_CLOEXEC)
                return inherited
            }
            Darwin.close(inherited)
            return -1
        }
        let fd = Darwin.open(lockPath, O_CREAT | O_RDWR | O_NOFOLLOW, 0o600)
        guard fd >= 0 else { return -1 }
        if c_flock(fd, LOCK_EX | LOCK_NB) != 0 {
            Darwin.close(fd)
            return -1
        }
        return fd
    }

    nonisolated(unsafe) private static var signalSources: [DispatchSourceSignal] = []

    private static func installSignalHandlers(onStop: @escaping @Sendable () -> Void) {
        signal(SIGPIPE, SIG_IGN)
        signal(SIGTERM, SIG_IGN)
        signal(SIGINT, SIG_IGN)
        let term = DispatchSource.makeSignalSource(signal: SIGTERM, queue: .main)
        term.setEventHandler { onStop() }
        term.resume()
        let intr = DispatchSource.makeSignalSource(signal: SIGINT, queue: .main)
        intr.setEventHandler { onStop() }
        intr.resume()
        signalSources = [term, intr]
    }

    private static func check(_ condition: Bool, _ message: String) {
        if !condition {
            fputs("yori-vm self-test FAILED: \(message)\n", stderr)
            exit(1)
        }
    }

    private static func runSelfTests() {
        let filter = IpFilter(hostSubnets: [
            IpFilter.Subnet(network: 0x0A00_0000, mask: 0xFF00_0000),
            IpFilter.Subnet(network: 0xCB00_710A, mask: 0xFFFF_FFFF) // /32 host interface IP
        ])
        check(filter.isBlocked(0x7F00_0001), "loopback must be blocked")
        check(filter.isBlocked(0xC0A8_0101), "192.168.1.1 must be blocked")
        check(filter.isBlocked(0x0A00_0005), "10.0.0.5 must be blocked")
        check(filter.isBlocked(0xAC10_0001), "172.16.0.1 must be blocked")
        check(filter.isBlocked(0xA9FE_A9FE), "169.254.169.254 metadata must be blocked")
        check(filter.isBlocked(0x6440_0001), "100.64.0.1 CGNAT must be blocked")
        check(filter.isBlocked(0xCB00_710A), "/32 host interface IP must be blocked")
        check(!filter.isBlocked(0x0101_0101), "1.1.1.1 must be allowed")
        check(!filter.isBlocked(0x8C52_7904), "140.82.121.4 (GitHub) must be allowed")
        let resolvers = filter.allowedResolvers()
        check(!resolvers.isEmpty, "must have at least one public DNS resolver")
        for r in resolvers {
            let raw = inet_addr(r)
            check(raw != INADDR_NONE && !filter.isBlocked(UInt32(bigEndian: raw)), "resolver \(r) must not be blocked")
        }
        let sampleQuery = [UInt8](repeating: 0, count: 12)
        check(IpFilter.dnsServfailReply(forQuery: sampleQuery)[3] & 0x0F == 2, "SERVFAIL rcode must be 2")
        let truncReply = IpFilter.dnsTruncatedReply(forQuery: sampleQuery)
        check(truncReply.count == 12 && (truncReply[2] & 0x82) == 0x82 && (truncReply[3] & 0x0F) == 0, "truncated DNS reply must set QR=1, TC=1, RCODE=0")
        let failedFilter = IpFilter(hostSubnets: nil)
        check(failedFilter.isBlocked(0x0101_0101), "failed host subnet discovery must fail closed")

        // Verify VPN split-tunnel route parsing blocks routed public prefixes while preserving default internet.
        let sampleRoutes = """
        Internet:
        Destination        Gateway            Flags               Netif Expire
        default            192.168.1.1        UGScg                 en0
        0/1                100.64.0.1         UGSc                utun4
        128.0/1            100.64.0.1         UGSc                utun4
        198.51.100/24      link#18            UCS                 utun4
        203.0.113.42       100.64.0.1         UGHS                utun4
        """
        let parsedVpn = IpFilter.parseRoutedSubnets(netstatOutput: sampleRoutes, vpnInterfaces: ["utun4"])
        check(parsedVpn != nil, "valid netstat table must parse")
        let vpnFilter = IpFilter(hostSubnets: parsedVpn)
        check(vpnFilter.isBlocked(0xC633_6409), "split-tunnel VPN /24 route must be blocked")
        check(vpnFilter.isBlocked(0xCB00_712A), "split-tunnel VPN /32 host route must be blocked")
        check(!vpnFilter.isBlocked(0x0101_0101), "public internet must remain reachable under split-default routes")
        IpFilter.runNormalizationSelfTest(check)

        // Single unpaired /1 VPN route and broad non-VPN static routes must still be blocked.
        let singleHalfRoutes = """
        Internet:
        Destination        Gateway            Flags               Netif Expire
        default            192.168.1.1        UGScg                 en0
        128.0/1            100.64.0.1         UGSc                utun5
        44.0/6             192.168.1.2        UGSc                  en0
        """
        let parsedStrict = IpFilter.parseRoutedSubnets(netstatOutput: singleHalfRoutes, vpnInterfaces: ["utun5"])
        check(parsedStrict != nil, "valid strict netstat table must parse")
        let strictFilter = IpFilter(hostSubnets: parsedStrict)
        check(strictFilter.isBlocked(0x8001_0203), "unpaired VPN /1 route must be blocked")
        check(strictFilter.isBlocked(0x2C01_0203), "non-VPN static /6 route must be blocked")
        check(!strictFilter.isBlocked(0x0101_0101), "unrelated public internet must remain reachable")
        check(IpFilter.parseRoutedSubnets(netstatOutput: "no header here\n", vpnInterfaces: []) == nil, "missing netstat header must fail closed")
        let badRow = "Destination Gateway Flags Netif\n192.168.1&0xff00ff00 10.0.0.1 UGS utun4\n"
        check(IpFilter.parseRoutedSubnets(netstatOutput: badRow, vpnInterfaces: []) == nil, "unparseable active route must fail closed")
        let sevenCol = """
        Internet:
        Destination        Gateway            Flags        Refs      Use   Netif Expire
        default            192.168.1.1        UGScg          10      120     en0
        198.51.100/24      100.64.0.1         UGSc            1       42   utun4
        """
        let parsedSeven = IpFilter.parseRoutedSubnets(netstatOutput: sevenCol, vpnInterfaces: ["utun4"])
        check(parsedSeven != nil && IpFilter(hostSubnets: parsedSeven).isBlocked(0xC633_6405), "7-column netstat table must parse and block VPN routes")
        let shiftedHeader = "Destination Gateway Refs Use Flags Netif\n198.51.100/24 100.64.0.1 0 12 UGS utun4\n"
        check(IpFilter.parseRoutedSubnets(netstatOutput: shiftedHeader, vpnInterfaces: ["utun4"]) == nil, "unrecognized shifted column layout must fail closed")
        let numericFlags = "Destination Gateway Flags Netif\n198.51.100/24 100.64.0.1 42 utun4\n"
        check(IpFilter.parseRoutedSubnets(netstatOutput: numericFlags, vpnInterfaces: ["utun4"]) == nil, "numeric flags token must fail closed")
        let truncatedRow = "Destination Gateway Flags Netif\n198.51.100/24 100.64.0.1 UGS\n"
        check(IpFilter.parseRoutedSubnets(netstatOutput: truncatedRow, vpnInterfaces: ["utun4"]) == nil, "truncated route row missing Netif must fail closed")
        let shiftedMissingFlags = "Destination Gateway Flags Netif Expire\n198.51.100/24 100.64.0.1 utun1 1200\n"
        check(IpFilter.parseRoutedSubnets(netstatOutput: shiftedMissingFlags, vpnInterfaces: ["utun1"]) == nil, "shifted data row with interface in Flags column must fail closed")
        let shiftedEn0 = "Destination Gateway Flags Netif Expire\n198.51.100/24 100.64.0.1 en0 600\n"
        check(IpFilter.parseRoutedSubnets(netstatOutput: shiftedEn0, vpnInterfaces: []) == nil, "shifted data row with en0 in Flags column must fail closed")
        let extraCols = "Destination Gateway Flags Netif\n198.51.100/24 100.64.0.1 UGS utun1 1200\n"
        check(IpFilter.parseRoutedSubnets(netstatOutput: extraCols, vpnInterfaces: ["utun1"]) == nil, "unexpected extra column without Expire header must fail closed")
        for badDst in ["/", "/24", "192.168..1/24", "192.168.1./24", ".1.2.3/24", "1.2.3.4/", "1.2.3.4/24/8"] {
            let row = "Destination Gateway Flags Netif\n\(badDst) 100.64.0.1 UGS utun4\n"
            check(IpFilter.parseRoutedSubnets(netstatOutput: row, vpnInterfaces: ["utun4"]) == nil, "malformed route destination \(badDst) must fail closed without trapping")
        }

        check(DnsProxy.maxUdpReplyBytes == 1472, "UDP DNS truncation threshold must fit 1500-byte NIC MTU")
        check(UdpNat.flowBudget(softNofileLimit: 256) == 32, "256-FD soft limit must budget UDP flows cleanly")
        check(TcpNatFlow.flowBudget(softNofileLimit: 256) == 64, "256-FD soft limit must budget TCP flows cleanly")
        check(TcpNatFlow.flowBudget(softNofileLimit: 256) + UdpNat.flowBudget(softNofileLimit: 256) <= 96, "combined TCP+UDP flows must reserve >=160 FDs for VM/control/DNS")
        check(UdpNat.flowBudget(softNofileLimit: 4096) == 128 && TcpNatFlow.flowBudget(softNofileLimit: 4096) == 256, "high FD soft limit must preserve standard caps")
        check(UdpNat.flowBudget(softNofileLimit: 128) == 8 && TcpNatFlow.flowBudget(softNofileLimit: 128) == 16, "very low FD soft limit must still clamp safely")
        let graceOpts = TcpSynOptions(mss: 1440, windowScale: nil)
        let k1 = TcpNatFlow.Key(guestPort: 40001, dstIp: 0x0101_0101, dstPort: 443)
        let k2 = TcpNatFlow.Key(guestPort: 40002, dstIp: 0x0101_0101, dstPort: 443)
        let closedFlow = TcpNatFlow(key: k1, guestIp: 0x0ACC_0002, fd: -1, guestSynSeq: 1, opts: graceOpts)
        closedFlow.fdClosed = true
        closedFlow.closingDeadline = Date().addingTimeInterval(2.0)
        let openFlow = TcpNatFlow(key: k2, guestIp: 0x0ACC_0002, fd: -1, guestSynSeq: 1, opts: graceOpts)
        check(TcpNatFlow.activeSocketCount(in: [closedFlow, openFlow]) == 1, "closing-grace flows must not count against live socket budget")
        check(TcpNatFlow.oldestClosingGraceKey(in: [k1: closedFlow, k2: openFlow]) == k1, "eviction must select closing-grace entry")
        let dnsSynAck = TcpWire.buildSynAckSegment(
            endpoints: TcpSegmentEndpoints(srcIp: LanFilterNet.gatewayIp, dstIp: LanFilterNet.guestIp, srcPort: 53, dstPort: 50001),
            seq: 100, ack: 200, mss: 1440, windowScale: nil, window: UInt16(DnsProxy.maxTcpIncomingBytes)
        )
        check(readU16(dnsSynAck, 14) == UInt16(DnsProxy.maxTcpIncomingBytes), "TCP DNS SYN-ACK must advertise actual receive capacity")
        var clients = ActiveClientTable(maxClients: 2, ttl: 60)
        let tc0 = Date(timeIntervalSince1970: 5000)
        check(clients.record(1000, now: tc0) && clients.record(1001, now: tc0), "must admit up to maxClients")
        check(clients.record(1000, now: tc0.addingTimeInterval(10)), "existing client refresh must succeed at capacity")
        check(!clients.record(1002, now: tc0.addingTimeInterval(10)), "must reject new client when full within TTL")
        check(clients.count == 2, "client table must stay bounded at maxClients")
        check(clients.record(1002, now: tc0.addingTimeInterval(65)), "must admit new client once older entries expire")
        check(!clients.isActive(1001, now: tc0.addingTimeInterval(65)), "expired client must be evicted")

        // Verify TCP SYN option parsing (MSS + Window Scale), SYN-ACK, and in-window RST encoding.
        var syn = [UInt8](repeating: 0, count: 28)
        syn[12] = 0x70
        syn[20] = 2; syn[21] = 4; writeU16(&syn, 22, 1460)
        syn[24] = 1; syn[25] = 3; syn[26] = 3; syn[27] = 7
        let parsedOpts = TcpWire.parseSynOptions(syn, dataOffset: 28)
        check(parsedOpts.mss == 1440, "MSS must clamp to 1440")
        check(parsedOpts.windowScale == 7, "window scale option must parse")
        let endpoints = TcpSegmentEndpoints(srcIp: 0x0101_0101, dstIp: 0x0ACC_0002, srcPort: 443, dstPort: 50000)
        let synAck = TcpWire.buildSynAckSegment(
            endpoints: endpoints, seq: 100, ack: 200, mss: 1440, windowScale: 2
        )
        check(synAck.count == 28 && synAck[12] == 0x70 && synAck[25] == 3 && synAck[27] == 2, "SYN-ACK must encode WScale")
        let estRst = TcpWire.buildRstSegment(endpoints: endpoints, ack: 500, seq: 12345)
        check(readU32(estRst, 4) == 12345 && readU32(estRst, 8) == 500, "established RST must carry in-window sequence number")
        let ackRst = TcpWire.buildRstOnlySegment(endpoints: endpoints, seq: 67890)
        check(ackRst[13] == TcpWire.flagRst && readU32(ackRst, 4) == 67890 && readU32(ackRst, 8) == 0, "unknown-flow ACK RST must follow RFC 793")

        // Verify Data slicing stays safe after removeFirst shifts startIndex.
        var buf = Data([10, 20, 30, 40, 50, 60])
        buf.removeFirst(2)
        check(TcpWire.sliceData(buf, offset: 1, length: 2) == [40, 50], "sliceData must handle non-zero startIndex")

        // Verify host clock sync JSON encoding.
        let syncBytes = VsockControlChannel.encodeClockSyncCommand(epochSec: 1_798_665_304.5)
        let syncJson = String(bytes: syncBytes, encoding: .utf8) ?? ""
        check(syncJson.hasPrefix("{\"cmd\":\"sync_clock\",\"epoch_sec\":") && syncJson.hasSuffix("\n"), "clock sync frame must be newline-delimited JSON")

        // Verify dynamic memory balloon policy: immediate expansion, cooldown shrink, and pressure reclamation.
        let gib: UInt64 = 1024 * 1024 * 1024
        let balloon = MemoryBalloonPolicy(minBytes: 1 * gib, maxBytes: 8 * gib)
        let lowLoad = GuestMemoryStats(totalKiB: 8 * 1024 * 1024, availableKiB: 7 * 1024 * 1024) // ~1 GiB used
        check(balloon.nextTarget(currentBytes: 8 * gib, pressure: .normal, guest: lowLoad, surplusDuration: 5) == nil, "must not shrink before cooldown")
        let shrunk = balloon.nextTarget(currentBytes: 8 * gib, pressure: .normal, guest: lowLoad, surplusDuration: 25)
        check(shrunk != nil && shrunk! < 3 * gib, "must reclaim surplus memory after idle cooldown")
        let highLoad = GuestMemoryStats(totalKiB: 8 * 1024 * 1024, availableKiB: 3 * 1024 * 1024) // ~5 GiB used
        let expanded = balloon.nextTarget(currentBytes: 2 * gib, pressure: .normal, guest: highLoad, surplusDuration: 0)
        check(expanded != nil && expanded! > 6 * gib, "must expand immediately when guest memory demand grows")
        let pressured = balloon.nextTarget(currentBytes: 8 * gib, pressure: .critical, guest: nil, surplusDuration: 0)
        check(pressured == 1 * gib, "critical host memory pressure must reclaim down to floor immediately")
        let busy6GiB = GuestMemoryStats(totalKiB: 8 * 1024 * 1024, availableKiB: 2 * 1024 * 1024) // ~6 GiB active
        let warnBusy = balloon.nextTarget(currentBytes: 8 * gib, pressure: .warning, guest: busy6GiB, surplusDuration: 0)
        check(warnBusy != nil && warnBusy! >= 6 * gib && warnBusy! < 8 * gib, "warning pressure must reclaim surplus without dropping below active working set")
        let critBusy = balloon.nextTarget(currentBytes: 8 * gib, pressure: .critical, guest: busy6GiB, surplusDuration: 0)
        check(critBusy != nil && critBusy! >= 6 * gib && critBusy! < warnBusy!, "critical pressure must stay above active working set when telemetry is fresh")
        let hostile = GuestMemoryStats(totalKiB: UInt64.max, availableKiB: 0)
        let bounded = balloon.nextTarget(currentBytes: 2 * gib, pressure: .normal, guest: hostile, surplusDuration: 0)
        check(bounded == 8 * gib, "hostile UInt64.max guest mem_stats must clamp safely without overflow")
        let t0 = Date(timeIntervalSince1970: 1000)
        check(MemoryBalloonPolicy.freshGuestStats(lowLoad, recordedAt: t0, now: t0.addingTimeInterval(10)) != nil, "fresh stats stay active")
        let expired = MemoryBalloonPolicy.freshGuestStats(lowLoad, recordedAt: t0, now: t0.addingTimeInterval(40))
        check(expired == nil, "stale guest stats must expire")
        check(balloon.nextTarget(currentBytes: 2 * gib, pressure: .normal, guest: expired, surplusDuration: 0) == 8 * gib, "expired stats must restore full ceiling")

        // Verify pinned mount binding via fileReferenceURL + VZSharedDirectory and rename detection.
        let mountTmp = FileManager.default.temporaryDirectory.appendingPathComponent("yori-vm-pin-\(getpid())")
        let mountDir = mountTmp.appendingPathComponent("proj")
        try? FileManager.default.removeItem(at: mountTmp)
        try! FileManager.default.createDirectory(at: mountDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: mountTmp) }
        guard let realPtr = Darwin.realpath(mountDir.path, nil) else {
            fatalError("realpath failed for pinned mount temp dir")
        }
        let canonDir = String(cString: realPtr)
        Darwin.free(realPtr)
        var st = Darwin.stat()
        check(Darwin.lstat(canonDir, &st) == 0, "lstat pinned mount temp dir must succeed")
        let mSpec = MountSpec(host_path: canonDir, guest_name: "proj", host_dev: UInt64(UInt32(bitPattern: st.st_dev)), host_ino: UInt64(st.st_ino))
        let pinned = try! VmRunner.openPinnedMount(mSpec)
        defer { Darwin.close(pinned.fd) }
        check(pinned.fd >= 0 && pinned.shareURL.isFileURL, "pinned mount must hold an open fd and file URL")
        let vzShare = VZMultipleDirectoryShare(directories: ["proj": VZSharedDirectory(url: pinned.shareURL, readOnly: false)])
        check(vzShare.directories["proj"]?.url.isFileURL == true, "VZSharedDirectory must accept pinned mount URL")
        try! VmRunner.reverifyPinnedMounts([pinned])
        let movedDir = mountTmp.appendingPathComponent("moved")
        try! FileManager.default.moveItem(atPath: canonDir, toPath: movedDir.path)
        var renamedFailed = false
        do { try VmRunner.reverifyPinnedMounts([pinned]) } catch { renamedFailed = true }
        check(renamedFailed, "reverifyPinnedMounts must reject a directory renamed while pinned")
        try! FileManager.default.createDirectory(atPath: canonDir, withIntermediateDirectories: false)
        var swappedFailed = false
        do { try VmRunner.reverifyPinnedMounts([pinned]) } catch { swappedFailed = true }
        check(swappedFailed, "reverifyPinnedMounts must reject a different directory created at the same path")
        runIpv4FragmentSelfTests(); runVmStateSelfTests(); UdpNat.runSelfTest(check)
        print("yori-vm self-test: ok")
    }

    private static func runVmStateSelfTests() {
        let stopping = VmState(network: .internet, configHash: "test")
        stopping.setHostRosetta(false, warning: "Rosetta not installed")
        stopping.markStopping()
        stopping.markReady(pubkey: "k1", fingerprint: "0123456789abcdef", guestProtocol: 2)
        let sResp = stopping.statusResponse()
        check(sResp.phase == "stopping" && sResp.pubkey == nil && sResp.effective_rosetta == false && sResp.rosetta_warning == "Rosetta not installed", "late markReady must not reverse stopping state or drop rosetta diagnostics")
        let running = VmState(network: .internet, configHash: "test")
        running.setHostRosetta(true)
        check(running.statusResponse().effective_rosetta == nil, "host rosetta attach must await guest registration")
        running.markReady(pubkey: "k1", fingerprint: "0123456789abcdef", guestProtocol: 2, rosettaReady: false, rosettaWarning: "binfmt failed", networkWarning: "dhcp timed out")
        running.setHostNetworkWarning("host discovery failed")
        let rResp = running.statusResponse()
        check(rResp.effective_rosetta == false && rResp.rosetta_warning == "binfmt failed" && rResp.network_warning == "host discovery failed; dhcp timed out", "host and guest diagnostics must propagate into statusResponse")
        running.setHostNetworkWarning(nil)
        check(running.statusResponse().network_warning == "dhcp timed out", "clearing host network warning must preserve guest warning")
        let failed = VmState(network: .internet, configHash: "test")
        failed.markError(String(repeating: "x", count: 80_000))
        failed.markReady(pubkey: "k1", fingerprint: "0123456789abcdef", guestProtocol: 2)
        let eResp = failed.statusResponse()
        let eData = try! JSONEncoder().encode(eResp)
        check(!eResp.ok && eResp.phase == "error" && eResp.pubkey == nil && eData.count < 65_536, "late markReady must not clear terminal error state and status reply must stay bounded")
        check(IpFilter.runBoundedCommand(executable: "/bin/echo", arguments: ["ok"], timeoutSecs: 2.0, maxBytes: 64) != nil, "bounded command must return normal output")
        check(IpFilter.runBoundedCommand(executable: "/bin/sleep", arguments: ["5"], timeoutSecs: 0.15, maxBytes: 64) == nil, "bounded command must abort stalled child")
    }
    private static func runIpv4FragmentSelfTests() {
        let header = LanFilterNet.Ipv4HeaderSpec(srcIp: 0x0101_0101, dstIp: LanFilterNet.guestIp, dstMac: [0x02, 0x00, 0x00, 0x00, 0x00, 0x02], proto: 17, ipId: 0x1234)
        let emptySeg = LanFilterNet.buildUdpSegment(srcIp: header.srcIp, dstIp: header.dstIp, srcPort: 53, dstPort: 50000, body: [])!
        let emptyFrames = LanFilterNet.buildIpv4Frames(header: header, payload: emptySeg)
        check(emptyFrames.count == 1 && emptyFrames[0].count == 14 + 28 && readU16(emptyFrames[0], 20) == 0x4000, "0-byte UDP reply must produce one valid DF frame")
        let fitBody = (0..<1472).map { UInt8($0 & 0xFF) }
        let fitSeg = LanFilterNet.buildUdpSegment(srcIp: header.srcIp, dstIp: header.dstIp, srcPort: 53, dstPort: 50000, body: fitBody)!
        let fitFrames = LanFilterNet.buildIpv4Frames(header: header, payload: fitSeg)
        check(fitFrames.count == 1 && fitFrames[0].count == 14 + 1500 && readU16(fitFrames[0], 20) == 0x4000, "1472-byte UDP reply must fit in a single 1500-byte IPv4 frame")

        // 1473-byte UDP reply (just above MTU) and 4000-byte reply must fragment cleanly on 8-byte boundaries.
        for bodyLen in [1473, 4000] {
            let body = (0..<bodyLen).map { UInt8(($0 * 7) & 0xFF) }
            let seg = LanFilterNet.buildUdpSegment(srcIp: header.srcIp, dstIp: header.dstIp, srcPort: 53, dstPort: 50001, body: body)!
            let frames = LanFilterNet.buildIpv4Frames(header: header, payload: seg)
            check(frames.count == (bodyLen == 1473 ? 2 : 3), "unexpected fragment count for \(bodyLen)-byte UDP reply")
            var reassembled: [UInt8] = []
            for (idx, frame) in frames.enumerated() {
                let ipLen = Int(readU16(frame, 16))
                check(ipLen <= LanFilterNet.virtualNicMtu && frame.count == 14 + ipLen, "fragment \(idx) must fit virtual NIC MTU")
                check(readU16(frame, 18) == header.ipId && ipChecksum(frame[14..<34]) == 0, "fragment \(idx) must share ipId and valid checksum")
                let flagsOff = readU16(frame, 20)
                let expectMf: UInt16 = (idx + 1 < frames.count) ? 0x2000 : 0
                check((flagsOff & 0xE000) == expectMf && Int(flagsOff & 0x1FFF) * 8 == reassembled.count, "fragment \(idx) MF/offset mismatch")
                reassembled.append(contentsOf: frame[34..<frame.count])
            }
            check(reassembled == seg, "reassembled UDP segment must match original for \(bodyLen)-byte reply")
        }
    }
}

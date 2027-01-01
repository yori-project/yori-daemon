import Foundation
import Virtualization

/// Configures and supervises an Apple `Virtualization.framework` Linux ARM64 VM.
final class VmRunner: NSObject, VZVirtualMachineDelegate, @unchecked Sendable {
    private let spec: LaunchSpec
    private let state: VmState
    private let vmQueue = DispatchQueue(label: "yori.vm.lifecycle")
    private let onExit: @Sendable () -> Void

    private var vm: VZVirtualMachine?
    private var vsockBridge: VsockBridge?
    private var balloonController: MemoryBalloonController?
    private var lanFilter: LanFilterNet?
    private var consoleOutPipe: Pipe?
    private var consoleInPipe: Pipe?
    private var pinnedMounts: [PinnedMount] = []
    private var stopRequested = false
    private var exiting = false
    private let consoleQueue = DispatchQueue(label: "yori.vm.console")
    private static let maxConsoleBytes = 4 * 1024 * 1024

    init(spec: LaunchSpec, state: VmState, onExit: @escaping @Sendable () -> Void) {
        self.spec = spec
        self.state = state
        self.onExit = onExit
        super.init()
    }

    func start() throws {
        let config = VZVirtualMachineConfiguration()
        config.cpuCount = max(
            VZVirtualMachineConfiguration.minimumAllowedCPUCount,
            min(spec.cpus, VZVirtualMachineConfiguration.maximumAllowedCPUCount)
        )
        let wantedMem = spec.memory_mib * 1024 * 1024
        config.memorySize = max(
            VZVirtualMachineConfiguration.minimumAllowedMemorySize,
            min(wantedMem, VZVirtualMachineConfiguration.maximumAllowedMemorySize)
        )
        config.platform = VZGenericPlatformConfiguration()

        let boot = VZLinuxBootLoader(kernelURL: URL(fileURLWithPath: spec.kernel))
        boot.initialRamdiskURL = URL(fileURLWithPath: spec.initrd)
        boot.commandLine = "console=hvc0 root=/dev/vda rw net.ifnames=0 biosdevname=0 init=/usr/local/sbin/yori-sandbox-init"
        config.bootLoader = boot

        let diskAttachment = try VZDiskImageStorageDeviceAttachment(
            url: URL(fileURLWithPath: spec.disk),
            readOnly: false
        )
        config.storageDevices = [VZVirtioBlockDeviceConfiguration(attachment: diskAttachment)]

        config.directorySharingDevices = try buildDirectoryShares()
        config.socketDevices = [VZVirtioSocketDeviceConfiguration()]
        config.entropyDevices = [VZVirtioEntropyDeviceConfiguration()]
        config.serialPorts = [try buildSerialPort()]
        config.networkDevices = try buildNetworkDevices()
        let dynamicMem = spec.dynamic_memory ?? false
        if dynamicMem {
            config.memoryBalloonDevices = [VZVirtioTraditionalMemoryBalloonDeviceConfiguration()]
        }

        try config.validate()
        state.setEffectiveResources(cpus: config.cpuCount, memoryMiB: config.memorySize / (1024 * 1024))

        let minMemBytes = max(
            VZVirtualMachineConfiguration.minimumAllowedMemorySize,
            min((spec.min_memory_mib ?? 1024) * 1024 * 1024, config.memorySize)
        )
        let maxMemBytes = config.memorySize

        let bridge = try VsockBridge(state: state) { [weak self] stats in
            self?.balloonController?.updateGuestStats(stats)
        }
        let machine = VZVirtualMachine(configuration: config, queue: vmQueue)
        do {
            try Self.reverifyPinnedMounts(self.pinnedMounts)
        } catch {
            self.releasePinnedMounts()
            throw error
        }
        vmQueue.sync {
            self.vsockBridge = bridge
            self.vm = machine
        }

        vmQueue.async { [weak self] in
            guard let self else { return }
            guard !self.stopRequested else {
                self.cleanupAndExit()
                return
            }
            machine.delegate = self
            if let sockDev = machine.socketDevices.first as? VZVirtioSocketDevice {
                bridge.attach(to: sockDev)
            }
            if dynamicMem, let dev = machine.memoryBalloonDevices.first as? VZVirtioTraditionalMemoryBalloonDevice {
                let controller = MemoryBalloonController(
                    vm: machine,
                    balloon: dev,
                    minBytes: minMemBytes,
                    maxBytes: maxMemBytes,
                    vmQueue: self.vmQueue,
                    state: self.state
                )
                self.balloonController = controller
            }
            machine.start { result in
                switch result {
                case .success:
                    do {
                        try Self.reverifyPinnedMounts(self.pinnedMounts)
                        self.releasePinnedMounts()
                        self.balloonController?.start()
                    } catch {
                        self.state.markError("mount verification failed during VM start: \(error.localizedDescription)")
                        machine.stop { _ in self.cleanupAndExit() }
                    }
                case .failure(let err):
                    self.state.markError("VM start failed: \(err.localizedDescription)")
                    self.cleanupAndExit()
                }
            }
        }
    }

    func requestStop() {
        // Serialize stop state and bridge lookup on `vmQueue`, dispatching the
        // best-effort guest shutdown off-queue so a stalled vsock never blocks VM stop.
        vmQueue.async { [weak self] in
            guard let self else { return }
            self.stopRequested = true
            let bridge = self.vsockBridge
            DispatchQueue.global(qos: .utility).async { bridge?.requestGuestShutdown() }
            guard let vm = self.vm else {
                self.cleanupAndExit()
                return
            }
            if vm.canRequestStop {
                try? vm.requestStop()
                self.vmQueue.asyncAfter(deadline: .now() + 8) { [weak self] in
                    guard let self, let vm = self.vm else { return }
                    if vm.state != .stopped {
                        vm.stop { _ in self.cleanupAndExit() }
                    }
                }
            } else {
                vm.stop { _ in self.cleanupAndExit() }
            }
        }
    }

    func cloneProject(_ spec: CloneSpec) -> GuestCloneReply {
        guard let bridge = vmQueue.sync(execute: { self.vsockBridge }) else {
            return GuestCloneReply(ok: false, guest_path: nil, method: nil, error: "vsock bridge unavailable")
        }
        return bridge.cloneProject(spec)
    }

    func guestDidStop(_ virtualMachine: VZVirtualMachine) {
        cleanupAndExit()
    }

    func virtualMachine(_ virtualMachine: VZVirtualMachine, didStopWithError error: Error) {
        state.markError("VM stopped unexpectedly: \(error.localizedDescription)")
        cleanupAndExit()
    }

    private func buildDirectoryShares() throws -> [VZDirectorySharingDeviceConfiguration] {
        var devices: [VZDirectorySharingDeviceConfiguration] = []

        let seedDir = VZSharedDirectory(url: URL(fileURLWithPath: spec.seed_dir), readOnly: true)
        let seedShare = VZSingleDirectoryShare(directory: seedDir)
        let seedDev = VZVirtioFileSystemDeviceConfiguration(tag: "yori-seed")
        seedDev.share = seedShare
        devices.append(seedDev)

        if !spec.mounts.isEmpty {
            var map: [String: VZSharedDirectory] = [:]
            var opened: [PinnedMount] = []
            do {
                for m in spec.mounts {
                    let pinned = try Self.openPinnedMount(m)
                    opened.append(pinned)
                    map[m.guest_name] = VZSharedDirectory(url: pinned.shareURL, readOnly: false)
                }
            } catch {
                for p in opened { Darwin.close(p.fd) }
                throw error
            }
            self.pinnedMounts = opened
            let mountsDev = VZVirtioFileSystemDeviceConfiguration(tag: "yori-mounts")
            mountsDev.share = VZMultipleDirectoryShare(directories: map)
            devices.append(mountsDev)
        }

        var rosettaAttached = false
        var rosettaWarning: String? = nil
        if spec.rosetta {
            #if arch(arm64)
            switch VZLinuxRosettaDirectoryShare.availability {
            case .installed:
                do {
                    let rosettaShare = try VZLinuxRosettaDirectoryShare()
                    let rosettaDev = VZVirtioFileSystemDeviceConfiguration(tag: "rosetta")
                    rosettaDev.share = rosettaShare
                    devices.append(rosettaDev)
                    rosettaAttached = true
                } catch {
                    rosettaWarning = "Rosetta is enabled in sandbox config, but failed to initialize: \(error.localizedDescription)"
                }
            case .notInstalled:
                rosettaWarning = "Rosetta is enabled in sandbox config, but not installed on this Mac (run 'softwareupdate --install-rosetta' and restart the sandbox)"
            case .notSupported:
                rosettaWarning = "Rosetta is enabled in sandbox config, but not supported on this Mac"
            @unknown default:
                rosettaWarning = "Rosetta is enabled in sandbox config, but unavailable on this Mac"
            }
            #else
            rosettaWarning = "Rosetta is enabled in sandbox config, but only supported on Apple Silicon"
            #endif
        }
        state.setHostRosetta(rosettaAttached, warning: rosettaWarning)
        return devices
    }

    private func buildSerialPort() throws -> VZSerialPortConfiguration {
        let logPath = spec.console_log
        FileManager.default.createFile(atPath: logPath, contents: nil, attributes: [.posixPermissions: 0o600])
        let outPipe = Pipe()
        let inPipe = Pipe()
        self.consoleOutPipe = outPipe
        self.consoleInPipe = inPipe

        let reader = outPipe.fileHandleForReading
        consoleQueue.async {
            Self.pumpBoundedConsole(from: reader, logPath: logPath)
        }

        let serial = VZVirtioConsoleDeviceSerialPortConfiguration()
        serial.attachment = VZFileHandleSerialPortAttachment(
            fileHandleForReading: inPipe.fileHandleForReading,
            fileHandleForWriting: outPipe.fileHandleForWriting
        )
        return serial
    }

    /// Cap serial console log output at 4 MiB (rotating once to `.1`) so a
    /// noisy guest can never fill the host disk.
    private static func pumpBoundedConsole(from reader: FileHandle, logPath: String) {
        var written = 0
        guard var out = try? FileHandle(forWritingTo: URL(fileURLWithPath: logPath)) else { return }
        _ = try? out.truncate(atOffset: 0)
        while true {
            let chunk = reader.availableData
            if chunk.isEmpty { break }
            if written + chunk.count > Self.maxConsoleBytes {
                try? out.close()
                let rotated = logPath + ".1"
                _ = unlink(rotated)
                _ = rename(logPath, rotated)
                FileManager.default.createFile(atPath: logPath, contents: nil, attributes: [.posixPermissions: 0o600])
                guard let fresh = try? FileHandle(forWritingTo: URL(fileURLWithPath: logPath)) else { return }
                out = fresh
                written = 0
            }
            try? out.write(contentsOf: chunk)
            written += chunk.count
        }
        try? out.close()
    }

    private func buildNetworkDevices() throws -> [VZNetworkDeviceConfiguration] {
        switch spec.network {
        case .offline:
            return []
        case .full:
            let nic = VZVirtioNetworkDeviceConfiguration()
            nic.attachment = VZNATNetworkDeviceAttachment()
            return [nic]
        case .internet:
            let vmState = self.state
            let net = try LanFilterNet(onDiscoveryFailed: { failed in
                vmState.setHostNetworkWarning(
                    failed
                        ? "host network route discovery failed; sandbox internet egress is blocked until discovery recovers"
                        : nil
                )
            })
            self.lanFilter = net
            let nic = VZVirtioNetworkDeviceConfiguration()
            nic.attachment = VZFileHandleNetworkDeviceAttachment(fileHandle: net.guestFileHandle)
            return [nic]
        }
    }

    struct PinnedMount {
        let spec: MountSpec
        let fd: Int32
        let shareURL: URL
    }

    static func openPinnedMount(_ m: MountSpec) throws -> PinnedMount {
        guard let wantDev = m.host_dev, let wantIno = m.host_ino else {
            throw NSError(domain: "yori-vm", code: 1, userInfo: [NSLocalizedDescriptionKey: "mount '\(m.guest_name)' is missing approved directory identity"])
        }
        let fd = Darwin.open(m.host_path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW)
        guard fd >= 0 else {
            throw NSError(domain: "yori-vm", code: 1, userInfo: [NSLocalizedDescriptionKey: "mount '\(m.guest_name)' path is inaccessible or symlinked: \(m.host_path)"])
        }
        do {
            let resolved = try verifyOpenMountFd(fd, expectedPath: m.host_path, wantDev: wantDev, wantIno: wantIno, name: m.guest_name)
            guard let refURL = (URL(fileURLWithPath: resolved) as NSURL).fileReferenceURL() else {
                throw NSError(domain: "yori-vm", code: 1, userInfo: [NSLocalizedDescriptionKey: "mount '\(m.guest_name)' cannot be bound as a file-reference URL"])
            }
            // Verify the directory `refURL` actually resolves to (closing any swap-and-restore window during fileReferenceURL()).
            try verifyFileReferenceURL(refURL, expectedPath: m.host_path, wantDev: wantDev, wantIno: wantIno, name: m.guest_name)
            _ = try verifyOpenMountFd(fd, expectedPath: m.host_path, wantDev: wantDev, wantIno: wantIno, name: m.guest_name)
            return PinnedMount(spec: m, fd: fd, shareURL: refURL)
        } catch {
            Darwin.close(fd)
            throw error
        }
    }

    static func reverifyPinnedMounts(_ mounts: [PinnedMount]) throws {
        for p in mounts {
            guard let wantDev = p.spec.host_dev, let wantIno = p.spec.host_ino else { continue }
            _ = try verifyOpenMountFd(p.fd, expectedPath: p.spec.host_path, wantDev: wantDev, wantIno: wantIno, name: p.spec.guest_name)
            try verifyFileReferenceURL(p.shareURL, expectedPath: p.spec.host_path, wantDev: wantDev, wantIno: wantIno, name: p.spec.guest_name)
            let fresh = Darwin.open(p.spec.host_path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW)
            guard fresh >= 0 else {
                throw NSError(domain: "yori-vm", code: 1, userInfo: [NSLocalizedDescriptionKey: "mount '\(p.spec.guest_name)' disappeared during VM attachment"])
            }
            defer { Darwin.close(fresh) }
            _ = try verifyOpenMountFd(fresh, expectedPath: p.spec.host_path, wantDev: wantDev, wantIno: wantIno, name: p.spec.guest_name)
        }
    }

    private static func verifyFileReferenceURL(_ refURL: URL, expectedPath: String, wantDev: UInt64, wantIno: UInt64, name: String) throws {
        let refFd = refURL.withUnsafeFileSystemRepresentation { ptr -> Int32 in
            guard let ptr else { return -1 }
            return Darwin.open(ptr, O_RDONLY | O_DIRECTORY | O_NOFOLLOW)
        }
        guard refFd >= 0 else {
            throw NSError(domain: "yori-vm", code: 1, userInfo: [NSLocalizedDescriptionKey: "mount '\(name)' file-reference URL could not be opened"])
        }
        defer { Darwin.close(refFd) }
        _ = try verifyOpenMountFd(refFd, expectedPath: expectedPath, wantDev: wantDev, wantIno: wantIno, name: name)
    }

    private static func verifyOpenMountFd(
        _ fd: Int32,
        expectedPath: String,
        wantDev: UInt64,
        wantIno: UInt64,
        name: String
    ) throws -> String {
        var st = Darwin.stat()
        guard Darwin.fstat(fd, &st) == 0 else {
            throw NSError(domain: "yori-vm", code: 1, userInfo: [NSLocalizedDescriptionKey: "mount '\(name)' fstat failed"])
        }
        var pathBuf = [CChar](repeating: 0, count: Int(MAXPATHLEN))
        guard Darwin.fcntl(fd, F_GETPATH, &pathBuf) == 0 else {
            throw NSError(domain: "yori-vm", code: 1, userInfo: [NSLocalizedDescriptionKey: "mount '\(name)' canonical path check failed"])
        }
        let resolved = String(cString: pathBuf)
        let actualDev = UInt64(UInt32(bitPattern: st.st_dev))
        let actualIno = UInt64(st.st_ino)
        guard resolved == expectedPath, actualDev == wantDev, actualIno == wantIno else {
            throw NSError(domain: "yori-vm", code: 1, userInfo: [NSLocalizedDescriptionKey: "mount '\(name)' directory changed since approval"])
        }
        return resolved
    }

    private func releasePinnedMounts() {
        for p in pinnedMounts { Darwin.close(p.fd) }
        pinnedMounts.removeAll()
    }

    private func cleanupAndExit() {
        guard !exiting else { return }
        exiting = true
        releasePinnedMounts()
        balloonController?.stop()
        vsockBridge?.shutdown()
        lanFilter?.shutdown()
        try? consoleOutPipe?.fileHandleForWriting.close()
        onExit()
    }
}

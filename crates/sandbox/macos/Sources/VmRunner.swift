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
        self.vsockBridge = bridge

        let machine = VZVirtualMachine(configuration: config, queue: vmQueue)
        self.vm = machine

        vmQueue.async { [weak self] in
            guard let self else { return }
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
                    self.balloonController?.start()
                case .failure(let err):
                    self.state.markError("VM start failed: \(err.localizedDescription)")
                    self.cleanupAndExit()
                }
            }
        }
    }

    func requestStop() {
        // Schedule host-controlled VM stop and forced-stop deadline FIRST so a
        // stalled guest control socket can never block shutdown.
        vmQueue.async { [weak self] in
            guard let self, let vm = self.vm else {
                self?.cleanupAndExit()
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
        let bridge = self.vsockBridge
        DispatchQueue.global(qos: .utility).async {
            bridge?.requestGuestShutdown()
        }
    }

    func cloneProject(projectName: String, bundlePath: String, isGit: Bool, expectedPubkey: String? = nil) -> GuestCloneReply {
        guard let bridge = vsockBridge else {
            return GuestCloneReply(ok: false, guest_path: nil, method: nil, error: "vsock bridge unavailable")
        }
        return bridge.cloneProject(projectName: projectName, bundlePath: bundlePath, isGit: isGit, expectedPubkey: expectedPubkey)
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

        if !spec.mounts.isEmpty() {
            var map: [String: VZSharedDirectory] = [:]
            for m in spec.mounts {
                guard let cResolved = Darwin.realpath(m.host_path, nil) else {
                    throw NSError(
                        domain: "yori-vm",
                        code: 1,
                        userInfo: [NSLocalizedDescriptionKey: "mount '\(m.guest_name)' path is inaccessible: \(m.host_path)"]
                    )
                }
                let resolved = String(cString: cResolved)
                free(cResolved)
                var isDir: ObjCBool = false
                guard resolved == m.host_path,
                      FileManager.default.fileExists(atPath: resolved, isDirectory: &isDir),
                      isDir.boolValue else {
                    throw NSError(
                        domain: "yori-vm",
                        code: 1,
                        userInfo: [NSLocalizedDescriptionKey: "mount '\(m.guest_name)' path changed or is not a directory: \(m.host_path)"]
                    )
                }
                map[m.guest_name] = VZSharedDirectory(url: URL(fileURLWithPath: resolved), readOnly: false)
            }
            let mountsDev = VZVirtioFileSystemDeviceConfiguration(tag: "yori-mounts")
            mountsDev.share = VZMultipleDirectoryShare(directories: map)
            devices.append(mountsDev)
        }

        if spec.rosetta {
            #if arch(arm64)
            if VZLinuxRosettaDirectoryShare.availability == .installed,
               let rosettaShare = try? VZLinuxRosettaDirectoryShare() {
                let rosettaDev = VZVirtioFileSystemDeviceConfiguration(tag: "rosetta")
                rosettaDev.share = rosettaShare
                devices.append(rosettaDev)
            }
            #endif
        }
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
            let net = try LanFilterNet()
            self.lanFilter = net
            let nic = VZVirtioNetworkDeviceConfiguration()
            nic.attachment = VZFileHandleNetworkDeviceAttachment(fileHandle: net.guestFileHandle)
            return [nic]
        }
    }

    private func cleanupAndExit() {
        balloonController?.stop()
        vsockBridge?.shutdown()
        lanFilter?.shutdown()
        try? consoleOutPipe?.fileHandleForWriting.close()
        onExit()
    }
}

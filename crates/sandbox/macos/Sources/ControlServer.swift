import Darwin
import Foundation

/// Host-only Unix socket RPC server (`vm.sock`, mode 0600) controlling `yori-vm`.
final class ControlServer: @unchecked Sendable {
    private let socketPath: String
    private let listenFd: Int32
    private let state: VmState
    private let onStop: @Sendable () -> Void
    private let onClone: @Sendable (CloneSpec) -> GuestCloneReply
    private let queue = DispatchQueue(label: "yori.vm.control", attributes: .concurrent)
    private var running = true

    init(
        socketPath: String,
        state: VmState,
        onStop: @escaping @Sendable () -> Void,
        onClone: @escaping @Sendable (CloneSpec) -> GuestCloneReply
    ) throws {
        self.socketPath = socketPath
        self.state = state
        self.onStop = onStop
        self.onClone = onClone

        unlink(socketPath)
        let fd = Darwin.socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else {
            throw NSError(domain: "ControlServer", code: Int(errno), userInfo: [NSLocalizedDescriptionKey: "unix socket failed"])
        }
        var addr = sockaddr_un()
        addr.sun_family = sa_family_t(AF_UNIX)
        let pathBytes = Array(socketPath.utf8)
        guard pathBytes.count < MemoryLayout.size(ofValue: addr.sun_path) else {
            Darwin.close(fd)
            throw NSError(domain: "ControlServer", code: Int(ENAMETOOLONG), userInfo: [NSLocalizedDescriptionKey: "control socket path too long"])
        }
        withUnsafeMutablePointer(to: &addr.sun_path) { ptr in
            ptr.withMemoryRebound(to: UInt8.self, capacity: pathBytes.count + 1) { dst in
                for (i, b) in pathBytes.enumerated() { dst[i] = b }
                dst[pathBytes.count] = 0
            }
        }
        let bindRes = withUnsafePointer(to: &addr) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.bind(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        guard bindRes == 0 else {
            Darwin.close(fd)
            throw NSError(domain: "ControlServer", code: Int(errno), userInfo: [NSLocalizedDescriptionKey: "bind vm.sock failed"])
        }
        chmod(socketPath, 0o600)
        guard Darwin.listen(fd, 16) == 0 else {
            Darwin.close(fd)
            throw NSError(domain: "ControlServer", code: Int(errno), userInfo: [NSLocalizedDescriptionKey: "listen vm.sock failed"])
        }
        self.listenFd = fd
    }

    func start() {
        queue.async { [weak self] in
            guard let self else { return }
            while self.running {
                let client = Darwin.accept(self.listenFd, nil, nil)
                if client < 0 {
                    if !self.running { break }
                    continue
                }
                self.queue.async { self.handleClient(fd: client) }
            }
        }
    }

    func stop() {
        running = false
        Darwin.close(listenFd)
        unlink(socketPath)
    }

    private func handleClient(fd: Int32) {
        defer { Darwin.close(fd) }
        var noSigPipe: Int32 = 1
        _ = setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &noSigPipe, socklen_t(MemoryLayout<Int32>.size))
        var data = Data()
        var buf = [UInt8](repeating: 0, count: 4096)
        while data.count < 65_536 {
            let n = Darwin.read(fd, &buf, buf.count)
            if n <= 0 { break }
            data.append(contentsOf: buf[0..<n])
            if data.contains(0x0A) { break }
        }
        let response = dispatch(line: data)
        if var encoded = try? JSONEncoder().encode(response) {
            encoded.append(0x0A)
            encoded.withUnsafeBytes { raw in
                var off = 0
                while off < encoded.count {
                    let w = Darwin.write(fd, raw.baseAddress!.advanced(by: off), encoded.count - off)
                    if w <= 0 {
                        if errno == EINTR { continue }
                        break
                    }
                    off += w
                }
            }
        }
    }

    private func dispatch(line: Data) -> ControlResponse {
        guard let req = try? JSONDecoder().decode(ControlRequest.self, from: line) else {
            return ControlResponse(
                ok: false, protocol_version: 2, guest_protocol: nil, generation: nil, phase: "error", error: "invalid control request",
                pubkey: nil, fingerprint: nil, udp_port: nil, network: nil,
                pid: UInt32(getpid()), config_hash: nil, guest_path: nil, method: nil,
                effective_cpus: nil, effective_memory_mib: nil, target_memory_mib: nil, effective_mounts: nil
            )
        }
        switch req.cmd {
        case "status":
            return state.statusResponse()
        case "stop":
            state.markStopping()
            DispatchQueue.global().async { self.onStop() }
            return state.statusResponse()
        case "clone_project":
            guard let name = req.project_name, let path = req.bundle_path else {
                return ControlResponse(
                    ok: false, protocol_version: 2, guest_protocol: nil, generation: nil, phase: "running", error: "missing clone parameters",
                    pubkey: nil, fingerprint: nil, udp_port: nil, network: nil,
                    pid: UInt32(getpid()), config_hash: nil, guest_path: nil, method: nil,
                    effective_cpus: nil, effective_memory_mib: nil, target_memory_mib: nil, effective_mounts: nil
                )
            }
            let current = state.statusResponse()
            if let wantGen = req.expected_generation, let liveGen = current.generation, wantGen != liveGen {
                return ControlResponse(
                    ok: false, protocol_version: current.protocol_version, guest_protocol: current.guest_protocol, generation: current.generation,
                    phase: current.phase, error: "sandbox generation mismatch; refusing clone",
                    pubkey: current.pubkey, fingerprint: current.fingerprint, udp_port: current.udp_port,
                    network: current.network, pid: current.pid, config_hash: current.config_hash,
                    guest_path: nil, method: nil,
                    effective_cpus: current.effective_cpus, effective_memory_mib: current.effective_memory_mib,
                    target_memory_mib: current.target_memory_mib, effective_mounts: current.effective_mounts
                )
            }
            if let wantKey = req.expected_pubkey, current.pubkey != wantKey {
                return ControlResponse(
                    ok: false, protocol_version: current.protocol_version, guest_protocol: current.guest_protocol, generation: current.generation,
                    phase: current.phase, error: "sandbox public key mismatch; refusing clone",
                    pubkey: current.pubkey, fingerprint: current.fingerprint, udp_port: current.udp_port,
                    network: current.network, pid: current.pid, config_hash: current.config_hash,
                    guest_path: nil, method: nil,
                    effective_cpus: current.effective_cpus, effective_memory_mib: current.effective_memory_mib,
                    target_memory_mib: current.target_memory_mib, effective_mounts: current.effective_mounts
                )
            }
            let reply = onClone(CloneSpec(
                projectName: name,
                bundlePath: path,
                isGit: req.is_git ?? true,
                expectedPubkey: req.expected_pubkey,
                gitHeadRef: req.git_head_ref
            ))
            let base = state.statusResponse()
            return ControlResponse(
                ok: reply.ok, protocol_version: base.protocol_version, guest_protocol: base.guest_protocol, generation: base.generation, phase: base.phase, error: reply.error,
                pubkey: base.pubkey, fingerprint: base.fingerprint, udp_port: base.udp_port,
                network: base.network, pid: base.pid, config_hash: base.config_hash,
                guest_path: reply.guest_path, method: reply.method,
                effective_cpus: base.effective_cpus, effective_memory_mib: base.effective_memory_mib,
                target_memory_mib: base.target_memory_mib, effective_mounts: base.effective_mounts
            )
        default:
            return ControlResponse(
                ok: false, protocol_version: 2, guest_protocol: nil, generation: nil, phase: "error", error: "unknown command \(req.cmd)",
                pubkey: nil, fingerprint: nil, udp_port: nil, network: nil,
                pid: UInt32(getpid()), config_hash: nil, guest_path: nil, method: nil,
                effective_cpus: nil, effective_memory_mib: nil, target_memory_mib: nil, effective_mounts: nil
            )
        }
    }
}

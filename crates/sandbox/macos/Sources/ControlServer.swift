import Darwin
import Foundation

/// Host-only Unix socket RPC server (`vm.sock`, mode 0600) controlling `yori-vm`.
final class ControlServer: @unchecked Sendable {
    private static let maxConcurrentClients = 32
    private static let readDeadlineSecs: TimeInterval = 5.0
    private static let writeDeadlineSecs: TimeInterval = 5.0

    private let socketPath: String
    private let state: VmState
    private let onStop: @Sendable () -> Void
    private let onClone: @Sendable (CloneSpec) -> GuestCloneReply
    private let acceptQueue = DispatchQueue(label: "yori.vm.control.accept")
    private let queue = DispatchQueue(label: "yori.vm.control", attributes: .concurrent)
    private let clientSlots = DispatchSemaphore(value: maxConcurrentClients)
    private let stateLock = NSLock()
    private var listenFd: Int32
    private var running = true
    private var acceptDone: DispatchSemaphore?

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
        let done = DispatchSemaphore(value: 0)
        stateLock.lock()
        guard running, acceptDone == nil else { stateLock.unlock(); return }
        acceptDone = done
        stateLock.unlock()

        acceptQueue.async { [weak self] in
            defer { done.signal() }
            while let self {
                let fd = self.activeListenFd()
                guard fd >= 0 else { break }
                let client = Darwin.accept(fd, nil, nil)
                if client < 0 {
                    if !self.isRunning() || errno == EBADF || errno == EINVAL { break }
                    if errno == EMFILE || errno == ENFILE { usleep(50_000) }
                    continue
                }
                if self.clientSlots.wait(timeout: .now()) != .success {
                    Darwin.close(client)
                    continue
                }
                self.queue.async {
                    defer { self.clientSlots.signal() }
                    self.handleClient(fd: client)
                }
            }
        }
    }

    func stop() {
        stateLock.lock()
        let wasRunning = running
        running = false
        let fd = listenFd
        listenFd = -1
        let done = acceptDone
        acceptDone = nil
        stateLock.unlock()
        guard wasRunning else { return }
        if fd >= 0 {
            Darwin.shutdown(fd, SHUT_RDWR)
            Darwin.close(fd)
        }
        unlink(socketPath)
        _ = done?.wait(timeout: .now() + .seconds(1))
    }

    private func isRunning() -> Bool {
        stateLock.lock()
        defer { stateLock.unlock() }
        return running
    }

    private func activeListenFd() -> Int32 {
        stateLock.lock()
        defer { stateLock.unlock() }
        return running ? listenFd : -1
    }

    private func handleClient(fd: Int32) {
        defer { Darwin.close(fd) }
        var noSigPipe: Int32 = 1
        _ = setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &noSigPipe, socklen_t(MemoryLayout<Int32>.size))
        let readDeadline = ProcessInfo.processInfo.systemUptime + Self.readDeadlineSecs
        guard let data = readRequestLine(fd: fd, deadline: readDeadline) else {
            return
        }
        let response = dispatch(line: data)
        if var encoded = encodeBounded(response) {
            encoded.append(0x0A)
            let writeDeadline = ProcessInfo.processInfo.systemUptime + Self.writeDeadlineSecs
            writeResponse(fd: fd, data: encoded, deadline: writeDeadline)
        }
    }

    private static let maxResponseBytes = 64 * 1024 - 1

    private func encodeBounded(_ response: ControlResponse) -> Data? {
        if let data = try? JSONEncoder().encode(response), data.count <= Self.maxResponseBytes {
            return data
        }
        let compact = ControlResponse(
            ok: response.ok, protocol_version: response.protocol_version, guest_protocol: response.guest_protocol,
            generation: response.generation, phase: response.phase,
            error: response.error.map { String($0.prefix(256)) },
            pubkey: response.pubkey.map { String($0.prefix(256)) },
            fingerprint: response.fingerprint.map { String($0.prefix(64)) },
            udp_port: response.udp_port,
            network: response.network, pid: response.pid, config_hash: response.config_hash.map { String($0.prefix(128)) },
            guest_path: response.guest_path.map { String($0.prefix(256)) }, method: response.method.map { String($0.prefix(64)) },
            effective_cpus: response.effective_cpus, effective_memory_mib: response.effective_memory_mib,
            target_memory_mib: response.target_memory_mib, effective_mounts: nil,
            effective_rosetta: response.effective_rosetta,
            rosetta_warning: response.rosetta_warning.map { String($0.prefix(256)) },
            network_warning: response.network_warning.map { String($0.prefix(256)) }
        )
        if let data = try? JSONEncoder().encode(compact), data.count <= Self.maxResponseBytes {
            return data
        }
        let minimal = ControlResponse(
            ok: response.ok, protocol_version: response.protocol_version, guest_protocol: response.guest_protocol,
            generation: response.generation, phase: response.phase, error: "status response truncated",
            pubkey: nil, fingerprint: nil, udp_port: response.udp_port, network: response.network,
            pid: response.pid, config_hash: nil, guest_path: nil, method: nil,
            effective_cpus: response.effective_cpus, effective_memory_mib: response.effective_memory_mib,
            target_memory_mib: response.target_memory_mib, effective_mounts: nil
        )
        return try? JSONEncoder().encode(minimal)
    }

    private func setSocketTimeout(fd: Int32, opt: Int32, seconds: TimeInterval) {
        let sec = Int(seconds)
        let fracUsec = Int32((seconds - Double(sec)) * 1_000_000)
        let usec = (sec == 0 && fracUsec < 50_000) ? Int32(50_000) : fracUsec
        var tv = timeval(tv_sec: sec, tv_usec: usec)
        _ = setsockopt(fd, SOL_SOCKET, opt, &tv, socklen_t(MemoryLayout<timeval>.size))
    }

    private func readRequestLine(fd: Int32, deadline: TimeInterval) -> Data? {
        var data = Data()
        var buf = [UInt8](repeating: 0, count: 4096)
        while data.count < 65_536 {
            let remaining = deadline - ProcessInfo.processInfo.systemUptime
            if remaining <= 0 { return nil }
            setSocketTimeout(fd: fd, opt: SO_RCVTIMEO, seconds: remaining)
            let n = Darwin.read(fd, &buf, buf.count)
            if n < 0 {
                if errno == EINTR { continue }
                return nil
            }
            if n == 0 { break }
            data.append(contentsOf: buf[0..<n])
            if data.contains(0x0A) { return data }
        }
        return data.isEmpty ? nil : data
    }

    private func writeResponse(fd: Int32, data: Data, deadline: TimeInterval) {
        data.withUnsafeBytes { raw in
            var off = 0
            while off < data.count {
                let remaining = deadline - ProcessInfo.processInfo.systemUptime
                if remaining <= 0 { break }
                setSocketTimeout(fd: fd, opt: SO_SNDTIMEO, seconds: remaining)
                let w = Darwin.write(fd, raw.baseAddress!.advanced(by: off), data.count - off)
                if w <= 0 {
                    if w < 0 && errno == EINTR { continue }
                    break
                }
                off += w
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
            guard current.ok && current.phase == "running" else {
                return cloneErrorResponse(from: current, error: "sandbox VM is not running; refusing clone")
            }
            if let wantGen = req.expected_generation, let liveGen = current.generation, wantGen != liveGen {
                return cloneErrorResponse(from: current, error: "sandbox generation mismatch; refusing clone")
            }
            if let wantKey = req.expected_pubkey?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
               current.pubkey != wantKey {
                return cloneErrorResponse(from: current, error: "sandbox public key mismatch; refusing clone")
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
                target_memory_mib: base.target_memory_mib, effective_mounts: base.effective_mounts,
                effective_rosetta: base.effective_rosetta, rosetta_warning: base.rosetta_warning,
                network_warning: base.network_warning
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

    private func cloneErrorResponse(from current: ControlResponse, error: String) -> ControlResponse {
        return ControlResponse(
            ok: false, protocol_version: current.protocol_version, guest_protocol: current.guest_protocol,
            generation: current.generation, phase: current.phase, error: error,
            pubkey: current.pubkey, fingerprint: current.fingerprint, udp_port: current.udp_port,
            network: current.network, pid: current.pid, config_hash: current.config_hash,
            guest_path: nil, method: nil,
            effective_cpus: current.effective_cpus, effective_memory_mib: current.effective_memory_mib,
            target_memory_mib: current.target_memory_mib, effective_mounts: current.effective_mounts,
            effective_rosetta: current.effective_rosetta, rosetta_warning: current.rosetta_warning,
            network_warning: current.network_warning
        )
    }
}

import Darwin
import Foundation
import Virtualization

/// Manages the VirtioVsock control stream (port 4711): guest readiness
/// reporting, host-to-guest wall-clock sync (for sleep/wake drift recovery),
/// clean guest shutdown, and bounded streaming of project clone archives.
final class VsockControlChannel: @unchecked Sendable {
    private static let maxControlLine = 65_536
    private static let clockSyncIntervalSecs = 30

    private let state: VmState
    private let onMemStats: (@Sendable (GuestMemoryStats) -> Void)?
    private let lock = NSLock()
    private let cloneLock = NSLock()
    /// Serializes all host->guest writes on `conn` so clock sync frames never
    /// interleave with a streaming clone archive or shutdown command.
    private let writeLock = NSLock()

    private var conn: VsockManagedConn?
    private var readyPubkey: String?
    private var readyGuestProtocol: UInt32?
    private var pendingCloneSem: DispatchSemaphore?
    private var pendingCloneReply: GuestCloneReply?
    private var clockTimer: DispatchSourceTimer?
    private var running = true

    init(state: VmState, onMemStats: (@Sendable (GuestMemoryStats) -> Void)? = nil) {
        self.state = state
        self.onMemStats = onMemStats
        startClockSyncTimer()
    }

    func shutdown() {
        lock.lock()
        running = false
        clockTimer?.cancel()
        clockTimer = nil
        readyPubkey = nil
        readyGuestProtocol = nil
        let oldConn = conn
        conn = nil
        pendingCloneReply = GuestCloneReply(ok: false, guest_path: nil, method: nil, error: "guest control shutting down")
        let sem = pendingCloneSem
        pendingCloneSem = nil
        state.markNotReady()
        lock.unlock()
        oldConn?.shutdownAndClose(writeLock: writeLock)
        sem?.signal()
    }

    func acceptConnection(_ connection: VZVirtioSocketConnection) {
        let managed = VsockManagedConn(connection)
        lock.lock()
        let oldConn = conn
        conn = managed
        readyPubkey = nil
        readyGuestProtocol = nil
        let replacedSem = pendingCloneSem
        if replacedSem != nil {
            pendingCloneReply = GuestCloneReply(ok: false, guest_path: nil, method: nil, error: "guest control channel replaced")
            pendingCloneSem = nil
        }
        state.markNotReady()
        lock.unlock()
        oldConn?.shutdownAndClose(writeLock: writeLock)
        replacedSem?.signal()

        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            self?.pumpReads(managed: managed)
        }
    }

    /// Notify the guest PID-1 init over vsock port 4711 to stop `yori-daemon`,
    /// sync ext4, and power off cleanly (bounded by a 1 s send timeout).
    func requestGuestShutdown() {
        writeLock.lock()
        defer { writeLock.unlock() }
        let fd = currentFd()
        guard fd >= 0 else { return }
        setSendTimeout(fd: fd, seconds: 1)
        let msg = Array("{\"cmd\":\"shutdown\"}\n".utf8)
        _ = writeAll(fd: fd, bytes: msg)
    }

    /// Push the Mac host's current Unix epoch time to the guest over port 4711.
    /// Skips quietly while a clone archive is streaming or awaiting guest extraction.
    func sendClockSync() {
        guard writeLock.try() else { return }
        guard let target = currentConnForClockSync() else { writeLock.unlock(); return }
        setSendTimeout(fd: target.fd, seconds: 1)
        let ok = writeAll(fd: target.fd, bytes: Self.encodeClockSyncCommand(epochSec: Date().timeIntervalSince1970))
        writeLock.unlock()
        if !ok { invalidateConnection(target, error: "clock sync write failed") }
    }

    static func encodeClockSyncCommand(epochSec: Double) -> [UInt8] {
        let formatted = String(format: "%.3f", epochSec)
        return Array("{\"cmd\":\"sync_clock\",\"epoch_sec\":\(formatted)}\n".utf8)
    }

    /// Stream a staged git bundle or tar.gz archive in bounded 64 KiB chunks
    /// over vsock port 4711 into the guest (no full-file buffering in RAM),
    /// atomically binding the target connection to `expectedPubkey`.
    func cloneProject(_ spec: CloneSpec) -> GuestCloneReply {
        cloneLock.lock()
        defer { cloneLock.unlock() }
        let maxArchiveBytes: UInt64 = 2 * 1024 * 1024 * 1024
        guard let (file, fileSize) = openRegularArchive(atPath: spec.bundlePath, maxBytes: maxArchiveBytes) else {
            return GuestCloneReply(ok: false, guest_path: nil, method: nil, error: "could not open staged archive (or exceeds 2 GiB limit)")
        }
        defer { try? file.close() }

        let sem = DispatchSemaphore(value: 0)
        lock.lock()
        guard let activeConn = conn, let liveKey = readyPubkey else {
            lock.unlock()
            return GuestCloneReply(ok: false, guest_path: nil, method: nil, error: "guest control channel not ready")
        }
        if (readyGuestProtocol ?? 1) < 2 {
            lock.unlock()
            return GuestCloneReply(ok: false, guest_path: nil, method: nil, error: "running sandbox guest image does not support bounded project cloning; run Repair image and restart sandbox")
        }
        if let wantKey = spec.expectedPubkey?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
           wantKey != liveKey {
            lock.unlock()
            return GuestCloneReply(ok: false, guest_path: nil, method: nil, error: "sandbox public key mismatch; refusing clone")
        }
        pendingCloneReply = nil
        pendingCloneSem = sem
        lock.unlock()

        // Separate transfer (35 s) and post-transfer extraction reply (80 s,
        // matching guest's 75 s CLONE_DEADLINE_SECS + 5 s IPC slack) so a slow
        // transfer never cuts short an accepted guest extraction; Rust waits 130 s.
        let transferDeadline = Date().addingTimeInterval(35)
        let streamed = streamCloneArchive(
            target: activeConn,
            file: file,
            spec: spec,
            fileSize: fileSize,
            deadline: transferDeadline
        )
        if !streamed {
            // Invalidate the control stream after a partial archive write so
            // the guest exits `stream_to_disk` on EOF and reconnects cleanly.
            invalidateConnection(activeConn, error: "failed to stream archive to guest")
            return GuestCloneReply(ok: false, guest_path: nil, method: nil, error: "failed to stream archive to guest")
        }
        let replyDeadline = Date().addingTimeInterval(80)
        let reply = awaitCloneReply(sem: sem, conn: activeConn, deadline: replyDeadline)
        DispatchQueue.global(qos: .utility).async { [weak self] in
            self?.sendClockSync()
        }
        return reply
    }

    private func streamCloneArchive(
        target: VsockManagedConn,
        file: FileHandle,
        spec: CloneSpec,
        fileSize: UInt64,
        deadline: Date
    ) -> Bool {
        var headerObj: [String: Any] = [
            "cmd": "clone_project",
            "project_name": spec.projectName,
            "is_git": spec.isGit,
            "size": fileSize
        ]
        if let headRef = spec.gitHeadRef {
            headerObj["git_head_ref"] = headRef
        }
        guard var headerData = try? JSONSerialization.data(withJSONObject: headerObj) else {
            return false
        }
        headerData.append(0x0A)

        writeLock.lock()
        defer { writeLock.unlock() }
        // Re-verify `target` is still active under `writeLock`; `VsockManagedConn`
        // never closes `target` until both `pumpReads` and `writeLock` release.
        lock.lock()
        let stillActive = running && (conn === target)
        let fd = stillActive ? target.fd : -1
        lock.unlock()
        guard stillActive, fd >= 0 else { return false }

        let initialRem = deadline.timeIntervalSinceNow
        guard initialRem > 0 else { return false }
        let monoDeadline = ProcessInfo.processInfo.systemUptime + initialRem
        let headerOk = headerData.withUnsafeBytes { raw in
            writeAllPtr(fd: fd, base: raw.baseAddress!, count: headerData.count, monotonicDeadline: monoDeadline)
        }
        return headerOk && writeCloneChunks(fd: fd, file: file, fileSize: fileSize, monoDeadline: monoDeadline)
    }

    private func writeCloneChunks(fd: Int32, file: FileHandle, fileSize: UInt64, monoDeadline: TimeInterval) -> Bool {
        var remaining = fileSize
        while remaining > 0 {
            if ProcessInfo.processInfo.systemUptime >= monoDeadline { return false }
            let toRead = Int(min(remaining, 65_536))
            guard let chunk = try? file.read(upToCount: toRead),
                  !chunk.isEmpty,
                  UInt64(chunk.count) <= remaining else {
                return false
            }
            let sent = chunk.withUnsafeBytes { raw in
                writeAllPtr(fd: fd, base: raw.baseAddress!, count: chunk.count, monotonicDeadline: monoDeadline)
            }
            if !sent { return false }
            remaining -= UInt64(chunk.count)
        }
        do {
            if let extra = try file.read(upToCount: 1), !extra.isEmpty { return false }
        } catch {
            return false
        }
        return true
    }

    private func openRegularArchive(atPath path: String, maxBytes: UInt64) -> (FileHandle, UInt64)? {
        let fd = Darwin.open(path, O_RDONLY | O_NOFOLLOW | O_NONBLOCK)
        guard fd >= 0 else { return nil }
        var st = stat()
        guard fstat(fd, &st) == 0,
              (st.st_mode & S_IFMT) == S_IFREG,
              st.st_size >= 0,
              UInt64(st.st_size) <= maxBytes else {
            Darwin.close(fd)
            return nil
        }
        let flags = fcntl(fd, F_GETFL, 0)
        if flags != -1 && (flags & O_NONBLOCK) != 0 {
            _ = fcntl(fd, F_SETFL, flags & ~O_NONBLOCK)
        }
        return (FileHandle(fileDescriptor: fd, closeOnDealloc: true), UInt64(st.st_size))
    }

    private func awaitCloneReply(
        sem: DispatchSemaphore,
        conn activeConn: VsockManagedConn,
        deadline: Date
    ) -> GuestCloneReply {
        let rem = deadline.timeIntervalSinceNow
        if rem <= 0 || sem.wait(timeout: .now() + rem) == .timedOut {
            invalidateConnection(activeConn, error: "guest clone timed out")
            return GuestCloneReply(
                ok: false,
                guest_path: nil,
                method: nil,
                error: "guest clone timed out (check /home/yori/projects in sandbox if extraction already started)"
            )
        }
        lock.lock()
        let reply = pendingCloneReply
        lock.unlock()
        return reply ?? GuestCloneReply(ok: false, guest_path: nil, method: nil, error: "empty guest clone reply")
    }

    private func invalidateConnection(_ target: VsockManagedConn, error: String) {
        var semToSignal: DispatchSemaphore?
        lock.lock()
        if conn === target {
            conn = nil
            readyPubkey = nil
            readyGuestProtocol = nil
            if let sem = pendingCloneSem {
                pendingCloneReply = GuestCloneReply(ok: false, guest_path: nil, method: nil, error: error)
                pendingCloneSem = nil
                semToSignal = sem
            }
            state.markNotReady()
        }
        lock.unlock()
        target.shutdownAndClose(writeLock: writeLock)
        semToSignal?.signal()
    }

    private func startClockSyncTimer() {
        let timer = DispatchSource.makeTimerSource(queue: DispatchQueue.global(qos: .utility))
        timer.schedule(
            deadline: .now() + .seconds(Self.clockSyncIntervalSecs),
            repeating: .seconds(Self.clockSyncIntervalSecs),
            leeway: .seconds(2)
        )
        timer.setEventHandler { [weak self] in
            self?.sendClockSync()
        }
        timer.resume()
        lock.lock()
        clockTimer = timer
        lock.unlock()
    }

    private func currentFd() -> Int32 {
        lock.lock()
        defer { lock.unlock() }
        guard running, let activeConn = conn else { return -1 }
        return activeConn.fd
    }

    private func currentConnForClockSync() -> VsockManagedConn? {
        lock.lock()
        defer { lock.unlock() }
        guard running, pendingCloneSem == nil else { return nil }
        return conn
    }

    private func isConnectionActive(_ managed: VsockManagedConn) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        return running && conn === managed
    }

    private func setSendTimeout(fd: Int32, seconds: Int) {
        var tv = timeval(tv_sec: seconds, tv_usec: 0)
        _ = setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &tv, socklen_t(MemoryLayout<timeval>.size))
    }

    private func pumpReads(managed: VsockManagedConn) {
        defer { managed.readerExited() }
        let fd = managed.fd
        var lineBuf = Data()
        var chunk = [UInt8](repeating: 0, count: 4096)
        while isConnectionActive(managed) {
            let n = Darwin.read(fd, &chunk, chunk.count)
            if n <= 0 { break }
            if lineBuf.count + n > Self.maxControlLine {
                break
            }
            lineBuf.append(contentsOf: chunk[0..<n])
            while let nl = lineBuf.firstIndex(of: 0x0A) {
                let line = lineBuf.subdata(in: lineBuf.startIndex..<nl)
                lineBuf.removeSubrange(lineBuf.startIndex...nl)
                handleGuestLine(line, from: managed)
            }
        }
        invalidateConnection(managed, error: "guest control closed")
    }

    private func handleGuestLine(_ data: Data, from activeConn: VsockManagedConn) {
        if let evt = try? JSONDecoder().decode(GuestReadyEvent.self, from: data) {
            if evt.event == "ready",
               let rawKey = evt.pubkey,
               let rawFp = evt.fingerprint {
                let key = rawKey.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                let fp = rawFp.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                guard !key.isEmpty, key.utf8.count <= 256, !fp.isEmpty, fp.utf8.count <= 64 else { return }
                lock.lock()
                let isCurrent = running && (conn === activeConn)
                if isCurrent {
                    readyPubkey = key
                    readyGuestProtocol = evt.guest_protocol
                    state.markReady(pubkey: key, fingerprint: fp, guestProtocol: evt.guest_protocol, rosettaReady: evt.rosetta_ready, rosettaWarning: evt.rosetta_warning, networkWarning: evt.network_warning)
                }
                lock.unlock()
                if isCurrent {
                    DispatchQueue.global(qos: .utility).async { [weak self] in self?.sendClockSync() }
                }
                return
            }
            if evt.event == "diagnostics" {
                if isConnectionActive(activeConn) {
                    state.updateGuestDiagnostics(rosettaReady: evt.rosetta_ready, rosettaWarning: evt.rosetta_warning, networkWarning: evt.network_warning)
                }
                return
            }
            if evt.event == "error" {
                lock.lock()
                if running && (conn === activeConn) { state.markError(evt.error ?? "guest bootstrap failed") }
                lock.unlock()
                return
            }
            if evt.event == "mem_stats", let total = evt.total_kib, total > 0, let avail = evt.available_kib {
                if isConnectionActive(activeConn) { onMemStats?(GuestMemoryStats(totalKiB: total, availableKiB: avail)) }
                return
            }
        }
        if let cloneReply = try? JSONDecoder().decode(GuestCloneReply.self, from: data) {
            lock.lock()
            guard conn === activeConn else {
                lock.unlock()
                return
            }
            pendingCloneReply = cloneReply
            let sem = pendingCloneSem
            pendingCloneSem = nil
            lock.unlock()
            sem?.signal()
        }
    }
}

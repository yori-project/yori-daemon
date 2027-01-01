import Darwin
import Foundation

/// Upstream UDP and TCP DNS forwarder with live policy-revision revalidation
/// and POSIX-safe `shutdown(SHUT_RDWR)` cancellation of in-flight resolver
/// sockets whenever the host routing filter changes.
final class DnsUpstream: @unchecked Sendable {
    private let filterForRevision: (UInt64) -> IpFilter?
    private let maxUdpReplyBytes: Int
    private let maxTcpQueryBytes: Int
    private let maxTcpReplyBytes: Int

    private let lock = NSLock()
    private var activeSockets: [(fd: Int32, rev: UInt64)] = []

    init(
        filterForRevision: @escaping (UInt64) -> IpFilter?,
        maxUdpReplyBytes: Int,
        maxTcpQueryBytes: Int,
        maxTcpReplyBytes: Int
    ) {
        self.filterForRevision = filterForRevision
        self.maxUdpReplyBytes = maxUdpReplyBytes
        self.maxTcpQueryBytes = maxTcpQueryBytes
        self.maxTcpReplyBytes = maxTcpReplyBytes
    }

    /// Interrupt every in-flight upstream resolver socket whose policy revision
    /// has been superseded. Uses `shutdown(SHUT_RDWR)` rather than `close` so
    /// worker threads retain exclusive ownership of closing their own fds.
    func cancelRevokedSockets() {
        lock.lock()
        defer { lock.unlock() }
        for entry in activeSockets where filterForRevision(entry.rev) == nil {
            _ = Darwin.shutdown(entry.fd, SHUT_RDWR)
        }
    }

    private static let totalRequestTimeoutSecs: TimeInterval = 4.0
    private static let perResolverTimeoutSecs: TimeInterval = 1.5

    func runUdp(resolvers: [String], query: [UInt8], rev: UInt64) -> [UInt8]? {
        let deadline = Date().addingTimeInterval(Self.totalRequestTimeoutSecs)
        for server in resolvers {
            let attemptDeadline = min(deadline, Date().addingTimeInterval(Self.perResolverTimeoutSecs))
            guard remainingMs(until: attemptDeadline) > 0 else { return nil }
            guard let fd = connectResolverSocket(server: server, sockType: SOCK_DGRAM, rev: rev, deadline: attemptDeadline) else { continue }
            defer { unregisterAndClose(fd) }
            guard filterForRevision(rev) != nil else { return nil }
            if Darwin.send(fd, query, query.count, 0) <= 0 { continue }
            guard waitReadable(fd: fd, deadline: attemptDeadline, rev: rev) else { continue }
            var resp = [UInt8](repeating: 0, count: maxUdpReplyBytes + 1)
            let n = Darwin.recv(fd, &resp, resp.count, 0)
            if n > 0 {
                guard let active = filterForRevision(rev) else { return nil }
                if n > maxUdpReplyBytes { return IpFilter.dnsTruncatedReply(forQuery: query) }
                let pkt = Array(resp[0..<n])
                return active.dnsResponseContainsBlockedAddress(pkt) ? IpFilter.dnsRefusedReply(forQuery: query) : pkt
            }
        }
        return nil
    }

    func runTcp(resolvers: [String], query: [UInt8], rev: UInt64) -> [UInt8]? {
        guard query.count <= maxTcpQueryBytes else { return nil }
        let deadline = Date().addingTimeInterval(Self.totalRequestTimeoutSecs)
        var framed = [UInt8(query.count >> 8), UInt8(query.count & 0xFF)]
        framed.append(contentsOf: query)
        for server in resolvers {
            let attemptDeadline = min(deadline, Date().addingTimeInterval(Self.perResolverTimeoutSecs))
            guard remainingMs(until: attemptDeadline) > 0 else { return nil }
            guard let fd = connectResolverSocket(server: server, sockType: SOCK_STREAM, rev: rev, deadline: attemptDeadline) else { continue }
            defer { unregisterAndClose(fd) }
            guard filterForRevision(rev) != nil else { return nil }
            guard sendAll(fd: fd, bytes: framed, deadline: attemptDeadline, rev: rev),
                  let lenBytes = recvExact(fd: fd, count: 2, deadline: attemptDeadline, rev: rev) else { continue }
            let replyLen = Int(readU16(lenBytes, 0))
            guard replyLen >= 12, replyLen <= maxTcpReplyBytes,
                  let pkt = recvExact(fd: fd, count: replyLen, deadline: attemptDeadline, rev: rev) else { continue }
            guard let active = filterForRevision(rev) else { return nil }
            return active.dnsResponseContainsBlockedAddress(pkt) ? IpFilter.dnsRefusedReply(forQuery: query) : pkt
        }
        return nil
    }

    private func connectResolverSocket(server: String, sockType: Int32, rev: UInt64, deadline: Date) -> Int32? {
        guard filterForRevision(rev) != nil, remainingMs(until: deadline) > 0 else { return nil }
        let fd = Darwin.socket(AF_INET, sockType, 0)
        guard fd >= 0 else { return nil }
        let flags = fcntl(fd, F_GETFL, 0)
        _ = fcntl(fd, F_SETFL, flags | O_NONBLOCK)
        if !registerSocket(fd, rev: rev) {
            Darwin.close(fd)
            return nil
        }
        var addr = sockaddr_in(
            sin_len: UInt8(MemoryLayout<sockaddr_in>.size),
            sin_family: sa_family_t(AF_INET),
            sin_port: UInt16(53).bigEndian,
            sin_addr: in_addr(s_addr: inet_addr(server)),
            sin_zero: (0, 0, 0, 0, 0, 0, 0, 0)
        )
        let rc = withUnsafePointer(to: &addr) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.connect(fd, $0, socklen_t(MemoryLayout<sockaddr_in>.size))
            }
        }
        var ok = (rc == 0)
        if !ok && errno == EINPROGRESS {
            ok = waitConnectComplete(fd: fd, deadline: deadline, rev: rev)
        }
        if !ok || filterForRevision(rev) == nil {
            unregisterAndClose(fd)
            return nil
        }
        return fd
    }

    private func waitConnectComplete(fd: Int32, deadline: Date, rev: UInt64) -> Bool {
        let waitMs = min(remainingMs(until: deadline), 2000)
        guard waitMs > 0 else { return false }
        var pfd = pollfd(fd: fd, events: Int16(POLLOUT), revents: 0)
        guard Darwin.poll(&pfd, 1, waitMs) > 0, filterForRevision(rev) != nil else { return false }
        var soErr: Int32 = 0
        var len = socklen_t(MemoryLayout<Int32>.size)
        return getsockopt(fd, SOL_SOCKET, SO_ERROR, &soErr, &len) == 0 && soErr == 0
    }

    private func waitReadable(fd: Int32, deadline: Date, rev: UInt64) -> Bool {
        let waitMs = min(remainingMs(until: deadline), 2000)
        guard waitMs > 0 else { return false }
        var pfd = pollfd(fd: fd, events: Int16(POLLIN), revents: 0)
        return Darwin.poll(&pfd, 1, waitMs) > 0 && filterForRevision(rev) != nil
    }

    private func remainingMs(until deadline: Date) -> Int32 {
        let rem = deadline.timeIntervalSinceNow
        return rem > 0 ? Int32(min(rem * 1000.0, 60_000.0)) : 0
    }

    private func registerSocket(_ fd: Int32, rev: UInt64) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        guard filterForRevision(rev) != nil else { return false }
        activeSockets.append((fd: fd, rev: rev))
        return true
    }

    private func unregisterAndClose(_ fd: Int32) {
        lock.lock()
        activeSockets.removeAll { $0.fd == fd }
        lock.unlock()
        Darwin.close(fd)
    }

    private func sendAll(fd: Int32, bytes: [UInt8], deadline: Date, rev: UInt64) -> Bool {
        var sent = 0
        while sent < bytes.count {
            let waitMs = remainingMs(until: deadline)
            guard waitMs > 0, filterForRevision(rev) != nil else { return false }
            var pfd = pollfd(fd: fd, events: Int16(POLLOUT), revents: 0)
            guard Darwin.poll(&pfd, 1, waitMs) > 0 else { return false }
            let n = bytes.withUnsafeBytes { Darwin.send(fd, $0.baseAddress!.advanced(by: sent), bytes.count - sent, 0) }
            if n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR) { continue }
            if n <= 0 { return false }
            sent += n
        }
        return true
    }

    private func recvExact(fd: Int32, count: Int, deadline: Date, rev: UInt64) -> [UInt8]? {
        var buf = [UInt8](repeating: 0, count: count)
        var got = 0
        while got < count {
            let waitMs = remainingMs(until: deadline)
            guard waitMs > 0, filterForRevision(rev) != nil else { return nil }
            var pfd = pollfd(fd: fd, events: Int16(POLLIN), revents: 0)
            guard Darwin.poll(&pfd, 1, waitMs) > 0 else { return nil }
            let n = buf.withUnsafeMutableBytes { Darwin.recv(fd, $0.baseAddress!.advanced(by: got), count - got, 0) }
            if n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR) { continue }
            if n <= 0 { return nil }
            got += n
        }
        return buf
    }
}

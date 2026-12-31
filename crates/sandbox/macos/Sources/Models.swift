import Foundation

enum NetworkMode: String, Codable {
    case internet
    case offline
    case full
}

struct MountSpec: Codable {
    let host_path: String
    let guest_name: String
}

struct LaunchSpec: Codable {
    let state_dir: String
    let control_socket: String
    let console_log: String
    let kernel: String
    let initrd: String
    let disk: String
    let seed_dir: String
    let cpus: Int
    let memory_mib: UInt64
    let network: NetworkMode
    let rosetta: Bool
    let config_hash: String
    let mounts: [MountSpec]
    let generation: UInt64?
}

struct ControlRequest: Codable {
    let cmd: String
    let project_name: String?
    let bundle_path: String?
    let is_git: Bool?
    let expected_generation: UInt64?
    let expected_pubkey: String?
}

struct ControlResponse: Codable {
    let ok: Bool
    let protocol_version: UInt32?
    let generation: UInt64?
    let phase: String
    let error: String?
    let pubkey: String?
    let fingerprint: String?
    let udp_port: UInt16?
    let network: NetworkMode?
    let pid: UInt32?
    let config_hash: String?
    let guest_path: String?
    let method: String?
}

struct GuestReadyEvent: Codable {
    let event: String
    let pubkey: String?
    let fingerprint: String?
    let error: String?
}

struct GuestCloneReply: Codable {
    let ok: Bool
    let guest_path: String?
    let method: String?
    let error: String?
}

final class VmState: @unchecked Sendable {
    private let lock = NSLock()
    private var phase: String = "starting"
    private var errorMsg: String?
    private var pubkey: String?
    private var fingerprint: String?
    private var udpPort: UInt16?
    private let network: NetworkMode
    private let configHash: String
    private let generation: UInt64?
    private let pid: UInt32 = UInt32(getpid())

    init(network: NetworkMode, configHash: String, generation: UInt64? = nil) {
        self.network = network
        self.configHash = configHash
        self.generation = generation
    }

    func setUdpPort(_ port: UInt16) {
        lock.lock()
        defer { lock.unlock() }
        self.udpPort = port
    }

    func markReady(pubkey: String, fingerprint: String) {
        lock.lock()
        defer { lock.unlock() }
        self.pubkey = pubkey
        self.fingerprint = fingerprint
        self.phase = "running"
        self.errorMsg = nil
    }

    func markStopping() {
        lock.lock()
        defer { lock.unlock() }
        self.phase = "stopping"
    }

    func markError(_ msg: String) {
        lock.lock()
        defer { lock.unlock() }
        self.phase = "error"
        self.errorMsg = msg
    }

    func statusResponse() -> ControlResponse {
        lock.lock()
        defer { lock.unlock() }
        return ControlResponse(
            ok: phase != "error",
            protocol_version: 2,
            generation: generation,
            phase: phase,
            error: errorMsg,
            pubkey: pubkey,
            fingerprint: fingerprint,
            udp_port: udpPort,
            network: network,
            pid: pid,
            config_hash: configHash,
            guest_path: nil,
            method: nil
        )
    }
}

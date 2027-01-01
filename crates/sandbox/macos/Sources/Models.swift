import Foundation

enum NetworkMode: String, Codable {
    case internet
    case offline
    case full
}

struct MountSpec: Codable {
    let host_path: String
    let guest_name: String
    let host_dev: UInt64?
    let host_ino: UInt64?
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
    let min_memory_mib: UInt64?
    let dynamic_memory: Bool?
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
    let git_head_ref: String?
}

struct CloneSpec: Sendable {
    let projectName: String
    let bundlePath: String
    let isGit: Bool
    let expectedPubkey: String?
    let gitHeadRef: String?
}

struct ControlResponse: Codable {
    let ok: Bool
    let protocol_version: UInt32?
    let guest_protocol: UInt32?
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
    let effective_cpus: Int?
    let effective_memory_mib: UInt64?
    let target_memory_mib: UInt64?
    let effective_mounts: [MountSpec]?
}

struct GuestReadyEvent: Codable {
    let event: String
    let pubkey: String?
    let fingerprint: String?
    let guest_protocol: UInt32?
    let error: String?
    let total_kib: UInt64?
    let available_kib: UInt64?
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
    private var guestProtocol: UInt32?
    private var udpPort: UInt16?
    private let network: NetworkMode
    private let configHash: String
    private let generation: UInt64?
    private let effectiveMounts: [MountSpec]
    private let dynamicMemory: Bool
    private var effectiveCpus: Int?
    private var effectiveMemoryMiB: UInt64?
    private var targetMemoryMiB: UInt64?
    private let pid: UInt32 = UInt32(getpid())

    init(
        network: NetworkMode,
        configHash: String,
        generation: UInt64? = nil,
        effectiveCpus: Int? = nil,
        effectiveMemoryMiB: UInt64? = nil,
        dynamicMemory: Bool = false,
        effectiveMounts: [MountSpec] = []
    ) {
        self.network = network
        self.configHash = configHash
        self.generation = generation
        self.effectiveMounts = effectiveMounts
        self.dynamicMemory = dynamicMemory
        self.effectiveCpus = effectiveCpus
        self.effectiveMemoryMiB = effectiveMemoryMiB
        self.targetMemoryMiB = dynamicMemory ? effectiveMemoryMiB : nil
    }

    func setEffectiveResources(cpus: Int, memoryMiB: UInt64) {
        lock.lock()
        defer { lock.unlock() }
        self.effectiveCpus = cpus
        self.effectiveMemoryMiB = memoryMiB
        self.targetMemoryMiB = dynamicMemory ? memoryMiB : nil
    }

    func setTargetMemoryMiB(_ mib: UInt64) {
        lock.lock()
        defer { lock.unlock() }
        self.targetMemoryMiB = mib
    }

    func setUdpPort(_ port: UInt16) {
        lock.lock()
        defer { lock.unlock() }
        self.udpPort = port
    }

    func markReady(pubkey: String, fingerprint: String, guestProtocol: UInt32? = nil) {
        lock.lock()
        defer { lock.unlock() }
        guard self.phase != "stopping" && self.phase != "error" else { return }
        self.pubkey = pubkey
        self.fingerprint = fingerprint
        self.guestProtocol = guestProtocol
        self.phase = "running"
        self.errorMsg = nil
    }

    func markNotReady() {
        lock.lock()
        defer { lock.unlock() }
        self.pubkey = nil
        self.fingerprint = nil
        self.guestProtocol = nil
        if self.phase == "running" {
            self.phase = "starting"
        }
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
            guest_protocol: guestProtocol,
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
            method: nil,
            effective_cpus: effectiveCpus,
            effective_memory_mib: effectiveMemoryMiB,
            target_memory_mib: targetMemoryMiB,
            effective_mounts: effectiveMounts
        )
    }
}

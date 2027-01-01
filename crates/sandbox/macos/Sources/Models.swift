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
    let effective_rosetta: Bool?
    let rosetta_warning: String?
    let network_warning: String?

    init(
        ok: Bool, protocol_version: UInt32?, guest_protocol: UInt32?, generation: UInt64?, phase: String, error: String?,
        pubkey: String?, fingerprint: String?, udp_port: UInt16?, network: NetworkMode?, pid: UInt32?,
        config_hash: String?, guest_path: String?, method: String?, effective_cpus: Int?, effective_memory_mib: UInt64?,
        target_memory_mib: UInt64?, effective_mounts: [MountSpec]?,
        effective_rosetta: Bool? = nil, rosetta_warning: String? = nil, network_warning: String? = nil
    ) {
        self.ok = ok; self.protocol_version = protocol_version; self.guest_protocol = guest_protocol
        self.generation = generation; self.phase = phase; self.error = error; self.pubkey = pubkey
        self.fingerprint = fingerprint; self.udp_port = udp_port; self.network = network; self.pid = pid
        self.config_hash = config_hash; self.guest_path = guest_path; self.method = method
        self.effective_cpus = effective_cpus; self.effective_memory_mib = effective_memory_mib
        self.target_memory_mib = target_memory_mib; self.effective_mounts = effective_mounts
        self.effective_rosetta = effective_rosetta; self.rosetta_warning = rosetta_warning
        self.network_warning = network_warning
    }
}

struct GuestReadyEvent: Codable {
    let event: String
    let pubkey: String?
    let fingerprint: String?
    let guest_protocol: UInt32?
    let error: String?
    let total_kib: UInt64?
    let available_kib: UInt64?
    let rosetta_ready: Bool?
    let rosetta_warning: String?
    let network_warning: String?
}

struct GuestCloneReply: Codable {
    let ok: Bool
    let guest_path: String?
    let method: String?
    let error: String?
}

final class VmState: @unchecked Sendable {
    private static let maxDiagChars = 512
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
    private var hostRosettaAttached: Bool?
    private var hostRosettaWarning: String?
    private var guestRosettaReady: Bool?
    private var guestRosettaWarning: String?
    private var guestNetworkWarning: String?
    private var hostNetworkWarning: String?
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

    private static func boundDiag(_ raw: String?) -> String? {
        guard let text = raw?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty else { return nil }
        if text.utf8.count <= maxDiagChars { return text }
        var out = ""
        for scalar in text.unicodeScalars {
            if out.utf8.count + scalar.utf8.count > maxDiagChars - 3 { break }
            out.unicodeScalars.append(scalar)
        }
        return out + "..."
    }

    func setHostRosetta(_ attached: Bool, warning: String? = nil) {
        lock.lock()
        defer { lock.unlock() }
        self.hostRosettaAttached = attached
        self.hostRosettaWarning = Self.boundDiag(warning)
    }

    func setHostNetworkWarning(_ warning: String?) {
        lock.lock()
        defer { lock.unlock() }
        self.hostNetworkWarning = Self.boundDiag(warning)
    }

    func updateGuestDiagnostics(rosettaReady: Bool?, rosettaWarning: String?, networkWarning: String?) {
        lock.lock()
        defer { lock.unlock() }
        applyGuestDiagnosticsLocked(rosettaReady: rosettaReady, rosettaWarning: rosettaWarning, networkWarning: networkWarning)
    }

    private func applyGuestDiagnosticsLocked(rosettaReady: Bool?, rosettaWarning: String?, networkWarning: String?) {
        if let ready = rosettaReady { self.guestRosettaReady = ready }
        if rosettaReady != nil || rosettaWarning != nil { self.guestRosettaWarning = Self.boundDiag(rosettaWarning) }
        self.guestNetworkWarning = Self.boundDiag(networkWarning)
    }

    func setUdpPort(_ port: UInt16) {
        lock.lock()
        defer { lock.unlock() }
        self.udpPort = port
    }

    func markReady(
        pubkey: String,
        fingerprint: String,
        guestProtocol: UInt32? = nil,
        rosettaReady: Bool? = nil,
        rosettaWarning: String? = nil,
        networkWarning: String? = nil
    ) {
        lock.lock()
        defer { lock.unlock() }
        guard self.phase != "stopping" && self.phase != "error" else { return }
        self.pubkey = pubkey
        self.fingerprint = fingerprint
        self.guestProtocol = guestProtocol
        applyGuestDiagnosticsLocked(rosettaReady: rosettaReady, rosettaWarning: rosettaWarning, networkWarning: networkWarning)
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
        self.errorMsg = Self.boundDiag(msg) ?? "sandbox error"
        self.pubkey = nil
        self.fingerprint = nil
        self.guestProtocol = nil
    }

    func statusResponse() -> ControlResponse {
        lock.lock()
        defer { lock.unlock() }
        let effRosetta: Bool?
        let effRosettaWarn: String?
        if hostRosettaAttached == false {
            effRosetta = false
            effRosettaWarn = hostRosettaWarning
        } else if hostRosettaAttached == true {
            effRosetta = guestRosettaReady
            effRosettaWarn = guestRosettaWarning
        } else {
            effRosetta = guestRosettaReady
            effRosettaWarn = guestRosettaWarning ?? hostRosettaWarning
        }
        let combinedNetWarn = [hostNetworkWarning, guestNetworkWarning].compactMap { $0 }.joined(separator: "; ")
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
            effective_mounts: effectiveMounts,
            effective_rosetta: effRosetta,
            rosetta_warning: effRosettaWarn,
            network_warning: combinedNetWarn.isEmpty ? nil : combinedNetWarn
        )
    }
}

/// Bounded loopback client port table enforcing `maxClients` without rebuilding
/// the table on updates from already-tracked clients.
struct ActiveClientTable {
    private var clients: [UInt16: Date] = [:]
    let maxClients: Int
    let ttl: TimeInterval

    init(maxClients: Int, ttl: TimeInterval) {
        self.maxClients = maxClients
        self.ttl = ttl
    }

    var count: Int { clients.count }

    mutating func record(_ port: UInt16, now: Date) -> Bool {
        if clients[port] != nil {
            clients[port] = now
            return true
        }
        if clients.count >= maxClients {
            let cutoff = now.addingTimeInterval(-ttl)
            clients = clients.filter { $0.value >= cutoff }
            guard clients.count < maxClients else { return false }
        }
        clients[port] = now
        return true
    }

    mutating func isActive(_ port: UInt16, now: Date) -> Bool {
        guard let seen = clients[port] else { return false }
        if now.timeIntervalSince(seen) > ttl {
            clients.removeValue(forKey: port)
            return false
        }
        return true
    }
}

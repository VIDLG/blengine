// The formal App's native launch identity.
//
// It proves a live native boot (process identity + a challenge answered from the App's own
// process), not a BLE owner and not successful cleanup. The host tooling opens
// `Documents/bleng-test-identity/<runId>/`, posts the Darwin notification and reads the
// response; nothing here touches the radio or the RN bridge.
//
// Foundation only on purpose. This file used to live in the Apple HIL probe's support
// directory, which was deleted on 2026-12-04; the mechanism is the formal host's, so it moves
// here instead of going with the probe.

import CoreFoundation
import Foundation

struct NativeProcessIdentityContext {
    let bundleId: String?
    let executable: String?
    let pid: Int32
    let makeBootId: () -> String

    static var current: Self {
        Self(
            bundleId: Bundle.main.bundleIdentifier, executable: Bundle.main.executableURL?.path,
            pid: ProcessInfo.processInfo.processIdentifier, makeBootId: { UUID().uuidString.lowercased() }
        )
    }
}

enum NativeProcessIdentityFiles {
    struct InvalidIdentity: Error {}

    static func isCanonicalUuid(_ value: String) -> Bool {
        UUID(uuidString: value)?.uuidString.lowercased() == value
    }

    static func prepareDirectory(_ url: URL) throws {
        guard url.standardizedFileURL.path == url.resolvingSymlinksInPath().standardizedFileURL.path else {
            throw InvalidIdentity()
        }
        if !FileManager.default.fileExists(atPath: url.path) {
            try FileManager.default.createDirectory(at: url, withIntermediateDirectories: false)
        }
        try validateDirectory(url)
    }

    private static func validateDirectory(_ url: URL) throws {
        guard url.standardizedFileURL.path == url.resolvingSymlinksInPath().standardizedFileURL.path,
              try FileManager.default.attributesOfItem(atPath: url.path)[.type] as? FileAttributeType == .typeDirectory else {
            throw InvalidIdentity()
        }
    }

    static func validate(_ root: URL) throws {
        try validateDirectory(root)
        for name in ["native-identity.json", "identity-request.json", "native-inspection.json"] {
            let file = root.appendingPathComponent(name)
            do {
                let attributes = try FileManager.default.attributesOfItem(atPath: file.path)
                guard attributes[.type] as? FileAttributeType == .typeRegular,
                      attributes[.referenceCount] as? Int == 1 else { throw InvalidIdentity() }
            } catch CocoaError.fileReadNoSuchFile {
                continue
            }
        }
    }
}

// A challenge proves a live native boot, not a BLE owner or successful cleanup.
final class NativeProcessIdentityResponder {
    /// Only `formalRN` is used here; the second case names the namespace the deleted HIL probe
    /// requested, and is kept so a stale launch of that namespace stays distinguishable.
    enum Namespace: String {
        case nativeHil = "dev.blengine.native-hil"
        case formalRN = "dev.blengine.formal-rn"
    }

    private let root: URL
    private let runId: String
    private let identity: [String: Any]
    private let data: Data
    private let namespace: Namespace
    private var inspectionPrepared = false
    /// Set once a challenge has been answered; the polling interval then slows down.
    private var answered = false
    private var slowed = false
    /// Bounded self-polling fallback for the challenge exchange.
    ///
    /// The challenge proves a live native process; a Darwin notification is only how the host
    /// usually delivers it. Delivery is not guaranteed — measured here as an App that published
    /// its identity, stayed alive, received a notification the host posted successfully, and
    /// never ran the responder at all — so the responder also looks at its own request file for
    /// a short window. Both paths converge on `respond()`, which is idempotent.
    /// Serializes Darwin notification callbacks, timer polls, and responder log writes.
    private let queue = DispatchQueue(label: "dev.blengine.native-process-identity", qos: .utility)
    private var poller: DispatchSourceTimer?
    private var lastAnsweredChallenge: String?
    private var lastNoteReason: String?

    init(root: URL, runId: String, namespace: Namespace, context: NativeProcessIdentityContext) throws {
        guard NativeProcessIdentityFiles.isCanonicalUuid(runId),
              let bundleId = context.bundleId, !bundleId.isEmpty,
              let executable = context.executable, executable.hasPrefix("/"), context.pid > 0 else {
            throw NativeProcessIdentityFiles.InvalidIdentity()
        }
        // Resolve platform aliases such as /var only at admission, never after
        // accepting the run root (a later symlink replacement must be refused).
        guard try FileManager.default.attributesOfItem(atPath: root.path)[.type] as? FileAttributeType == .typeDirectory else {
            throw NativeProcessIdentityFiles.InvalidIdentity()
        }
        self.root = root.resolvingSymlinksInPath().standardizedFileURL
        try NativeProcessIdentityFiles.validate(self.root)
        let bootId = context.makeBootId()
        guard NativeProcessIdentityFiles.isCanonicalUuid(bootId) else {
            throw NativeProcessIdentityFiles.InvalidIdentity()
        }
        self.runId = runId
        self.namespace = namespace
        identity = [
            "run_id": runId, "boot_id": bootId, "pid": context.pid,
            "bundle_id": bundleId, "executable": executable,
        ]
        data = try JSONSerialization.data(withJSONObject: identity, options: [.sortedKeys])
        let name = "\(namespace.rawValue).\(runId).\(bootId).inspect"
        CFNotificationCenterAddObserver(
            CFNotificationCenterGetDarwinNotifyCenter(), Unmanaged.passUnretained(self).toOpaque(),
            { _, observer, _, _, _ in
                guard let observer else { return }
                let responder = Unmanaged<NativeProcessIdentityResponder>.fromOpaque(observer).takeUnretainedValue()
                responder.queue.async { [weak responder] in
                    responder?.respondOnQueue()
                }
            }, name as CFString, nil, .deliverImmediately
        )
        startPolling()
    }

    func matches(root: URL, runId: String) -> Bool {
        self.root.path == root.standardizedFileURL.path && self.runId == runId
    }

    // The in-module observer makes ordering/write failure testable without
    // exposing identity fields or filesystem operations to the RN bridge.
    func publish(beforeIdentityWrite: () throws -> Void = {}) throws -> String {
        try NativeProcessIdentityFiles.validate(root)
        if namespace == .formalRN {
            let inspection = root.appendingPathComponent("native-inspection.json")
            if FileManager.default.fileExists(atPath: inspection.path) {
                try validateInspection(inspection)
            } else if inspectionPrepared {
                throw NativeProcessIdentityFiles.InvalidIdentity()
            }
            if !inspectionPrepared {
                // Publish readiness before the identity becomes visible. Null is
                // not challenge success or live proof; only respond() writes a UUID.
                let sentinel = try JSONSerialization.data(
                    withJSONObject: ["identity": identity, "challenge": NSNull()], options: [.sortedKeys]
                )
                try sentinel.write(to: inspection, options: .atomic)
                inspectionPrepared = true
            }
        }
        // A retry after identity-write failure, or any later publish, preserves
        // the prepared inspection (including a real response), never resets it.
        try beforeIdentityWrite()
        try NativeProcessIdentityFiles.validate(root)
        try data.write(to: root.appendingPathComponent("native-identity.json"), options: .atomic)
        return "apple_native_hil_identity=\(String(decoding: data, as: UTF8.self))\n"
    }

    private func validateInspection(_ url: URL) throws {
        let handle = try FileHandle(forReadingFrom: url)
        defer { try? handle.close() }
        guard let bytes = try handle.read(upToCount: 4097), bytes.count <= 4096,
              let prior = try JSONSerialization.jsonObject(with: bytes) as? [String: Any],
              Set(prior.keys) == ["identity", "challenge"],
              let priorIdentity = prior["identity"] as? [String: Any],
              Set(priorIdentity.keys) == ["run_id", "boot_id", "pid", "bundle_id", "executable"],
              priorIdentity["run_id"] as? String == runId,
              priorIdentity["bundle_id"] as? String == identity["bundle_id"] as? String,
              priorIdentity["executable"] as? String == identity["executable"] as? String,
              let bootId = priorIdentity["boot_id"] as? String, NativeProcessIdentityFiles.isCanonicalUuid(bootId),
              let pid = priorIdentity["pid"] as? NSNumber, CFGetTypeID(pid) != CFBooleanGetTypeID(),
              pid.doubleValue > 0, pid.doubleValue <= Double(Int32.max), pid.doubleValue == Double(pid.int64Value),
              prior["challenge"] is NSNull || (prior["challenge"] as? String).map(NativeProcessIdentityFiles.isCanonicalUuid) == true else {
            throw NativeProcessIdentityFiles.InvalidIdentity()
        }
        // History is written by this native producer in sorted, compact form.
        // Do not replace ambiguous/duplicate-key or otherwise noncanonical bytes
        // with a sentinel and thereby hide evidence the host would reject.
        guard try JSONSerialization.data(withJSONObject: prior, options: [.sortedKeys]) == bytes,
              (!inspectionPrepared && bootId != identity["boot_id"] as? String)
                || priorIdentity as NSDictionary == identity as NSDictionary else {
            throw NativeProcessIdentityFiles.InvalidIdentity()
        }
    }

    private func respondOnQueue() {
        dispatchPrecondition(condition: .onQueue(queue))
        guard (try? NativeProcessIdentityFiles.validate(root)) != nil else { note("root-invalid"); return }
        guard let handle = try? FileHandle(forReadingFrom: root.appendingPathComponent("identity-request.json")) else {
            note("no-request"); return
        }
        defer { try? handle.close() }
        // Bound the read itself, not just the size of an already loaded file.
        guard let requestData = try? handle.read(upToCount: 1025), requestData.count <= 1024,
              let request = try? JSONSerialization.jsonObject(with: requestData) as? [String: String] else {
            note("request-unreadable"); return
        }
        guard Set(request.keys) == ["boot_id", "challenge"] else { note("request-shape"); return }
        guard let bootId = request["boot_id"], NativeProcessIdentityFiles.isCanonicalUuid(bootId) else {
            note("boot-id-invalid"); return
        }
        guard bootId == identity["boot_id"] as? String else { note("boot-id-mismatch"); return }
        guard let challenge = request["challenge"], NativeProcessIdentityFiles.isCanonicalUuid(challenge) else {
            note("challenge-invalid"); return
        }
        if challenge == lastAnsweredChallenge {
            return
        }
        // Accept only canonical boot_id/challenge key order and literal UUIDs.
        // Semantic checks exclude whitespace within keys/values, so removing ASCII
        // JSON whitespace is safe. Sorted-key bytes reject duplicates and escaped
        // spellings Foundation collapses, but retain legacy json.dumps spaces,
        // compact sorted requests and whitespace padding.
        guard let canonical = try? JSONSerialization.data(withJSONObject: request, options: [.sortedKeys]),
              canonical == Data(requestData.filter { $0 != 0x20 && $0 != 0x09 && $0 != 0x0a && $0 != 0x0d }) else {
            note("request-not-canonical"); return
        }
        guard let response = try? JSONSerialization.data(
            withJSONObject: ["identity": identity, "challenge": challenge], options: [.sortedKeys]
        ), (try? NativeProcessIdentityFiles.validate(root)) != nil else { note("response-not-prepared"); return }
        do {
            try response.write(to: root.appendingPathComponent("native-inspection.json"), options: .atomic)
            answered = true
            lastAnsweredChallenge = challenge
            lastNoteReason = nil
            note("challenged")
        } catch {
            note("write-failed")
        }
    }

    /// Look at the request file directly, fast while a handshake is pending and slowly after.
    ///
    /// The host writes a request and posts a notification within a few seconds of launch, so the
    /// first look is every 100 ms. Once a challenge is answered the same file is consulted often
    /// enough (1 Hz) for a later inspection — cleanup re-proves identity — without polling a
    /// device command. Both intervals are one file read, so the cost is negligible.
    private func startPolling() {
        let timer = DispatchSource.makeTimerSource(queue: queue)
        timer.schedule(deadline: .now() + 0.1, repeating: .milliseconds(100))
        timer.setEventHandler { [weak self] in
            guard let self else { return }
            self.respondOnQueue()
            if self.answered && !self.slowed {
                self.slowed = true
                self.poller?.schedule(deadline: .now() + 1, repeating: 1)
            }
        }
        poller = timer
        timer.resume()
    }

    /// Record what one notification produced, in the run's own directory.
    ///
    /// Every guard above used to `return` silently, which made "the App never acknowledged the
    /// challenge" indistinguishable from "the App never received the notification" and from
    /// "the request was rejected as foreign" — the host only ever saw `challenge: null`. The
    /// host copies this file with the other identity files, so a refused handshake now names
    /// the precondition that failed instead of leaving it to guesswork. Bounded so a long
    /// retry loop cannot grow it without limit.
    private func note(_ reason: String) {
        if reason == lastNoteReason {
            return
        }
        lastNoteReason = reason
        let url = root.appendingPathComponent("identity-responder.log")
        if let size = try? FileManager.default.attributesOfItem(atPath: url.path)[.size] as? Int,
           size > 8192 {
            return
        }
        let boot = identity["boot_id"] as? String ?? ""
        guard let line = "{\"boot_id\":\"\(boot)\",\"result\":\"\(reason)\"}\n".data(using: .utf8) else {
            return
        }
        if let handle = try? FileHandle(forWritingTo: url) {
            defer { try? handle.close() }
            _ = try? handle.seekToEnd()
            try? handle.write(contentsOf: line)
        } else {
            try? line.write(to: url, options: .atomic)
        }
    }

    deinit {
        poller?.cancel()
        CFNotificationCenterRemoveObserver(
            CFNotificationCenterGetDarwinNotifyCenter(), Unmanaged.passUnretained(self).toOpaque(), nil, nil
        )
    }
}

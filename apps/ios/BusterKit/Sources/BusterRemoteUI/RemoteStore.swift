import BusterKit
import Foundation
import Network
import Observation

@MainActor
@Observable
public final class RemoteStore {
    public enum Connection: Equatable {
        case disconnected
        case connecting
        case live
        case reconnecting(String)
    }

    public private(set) var client: BusterClient?
    public private(set) var snapshot: WorkspaceSnapshot?
    public private(set) var peer: AuthenticatedPeer?
    public private(set) var connection: Connection = .disconnected
    public var lastError: String?

    private var eventsTask: Task<Void, Never>?

    public static let serverKey = "buster.serverURL"

    public var savedServer: String {
        get { UserDefaults.standard.string(forKey: Self.serverKey) ?? "" }
        set { UserDefaults.standard.set(newValue, forKey: Self.serverKey) }
    }

    public var defaultServers: [String] {
        let fromPlist = Bundle.main.object(forInfoDictionaryKey: "BusterDefaultServers") as? [String] ?? []
        return fromPlist.filter { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
    }

    public init() {}

    // MARK: Connection lifecycle

    @discardableResult
    public func autoDiscoverAndConnect() async -> Bool {
        var candidates: [String] = []
        let saved = savedServer.trimmingCharacters(in: .whitespacesAndNewlines)
        if !saved.isEmpty { candidates.append(saved) }
        for fallback in defaultServers where !candidates.contains(fallback) {
            candidates.append(fallback)
        }
        let bonjourHosts = await Self.discoverBonjourServers(timeoutSeconds: 1.5)
        for host in bonjourHosts where !candidates.contains(host) {
            candidates.append(host)
        }
        guard !candidates.isEmpty else { return false }
        connection = .connecting
        for raw in candidates {
            if (try? await connect(to: raw)) != nil {
                return true
            }
        }
        connection = .disconnected
        return false
    }

    private static func discoverBonjourServers(timeoutSeconds: Double) async -> [String] {
        await withCheckedContinuation { continuation in
            let queue = DispatchQueue(label: "dev.buster.bonjour")
            let browser = NWBrowser(for: .bonjour(type: "_buster._tcp", domain: nil), using: .tcp)
            var found: [String] = []
            var resumed = false
            let finish: () -> Void = {
                guard !resumed else { return }
                resumed = true
                browser.cancel()
                continuation.resume(returning: found)
            }
            browser.browseResultsChangedHandler = { results, _ in
                for result in results {
                    if case .service(let name, _, let domain, _) = result.endpoint {
                        let host = "\(name).\(domain)".trimmingCharacters(in: CharacterSet(charactersIn: "."))
                        if !host.isEmpty {
                            let url = "http://\(host):\(BusterClient.defaultPort)"
                            if !found.contains(url) { found.append(url) }
                        }
                    }
                }
                if !found.isEmpty { finish() }
            }
            browser.stateUpdateHandler = { state in
                if case .failed = state { finish() }
            }
            browser.start(queue: queue)
            queue.asyncAfter(deadline: .now() + timeoutSeconds) { finish() }
        }
    }

    /// Verifies the server (health = authz check) then starts the live event stream.
    public func connect(to raw: String) async throws {
        let url = try BusterClient.normalize(raw)
        let candidate = BusterClient(baseURL: url)
        connection = .connecting
        do {
            let health = try await candidate.health()
            let state = try await candidate.state()
            client = candidate
            peer = health.peer
            snapshot = state
            savedServer = raw
            lastError = nil
            startEvents()
        } catch {
            connection = .disconnected
            throw error
        }
    }

    public func disconnect(forget: Bool = false) {
        eventsTask?.cancel()
        eventsTask = nil
        client = nil
        snapshot = nil
        peer = nil
        connection = .disconnected
        if forget { savedServer = "" }
    }

    /// Call on scenePhase → .active: iOS kills sockets in the background.
    public func resume() {
        guard client != nil else { return }
        if eventsTask == nil || connection != .live { startEvents() }
    }

    public func suspend() {
        eventsTask?.cancel()
        eventsTask = nil
        if client != nil { connection = .reconnecting("Paused") }
    }

    private func startEvents() {
        eventsTask?.cancel()
        guard let client else { return }
        eventsTask = Task { [weak self] in
            var backoff: Double = 1
            while !Task.isCancelled {
                do {
                    for try await snap in client.events() {
                        guard let self else { return }
                        self.snapshot = snap
                        self.connection = .live
                        backoff = 1
                    }
                    throw BusterClientError.transport("Connection closed")
                } catch {
                    if Task.isCancelled { return }
                    self?.connection = .reconnecting(error.localizedDescription)
                    try? await Task.sleep(for: .seconds(backoff))
                    backoff = min(backoff * 2, 15)
                }
            }
        }
    }

    // MARK: Actions

    /// Runs a snapshot-returning mutation and applies the result immediately
    /// (the websocket will also deliver it; applying early keeps UI snappy).
    @discardableResult
    public func perform(_ op: (BusterClient) async throws -> WorkspaceSnapshot) async -> Bool {
        guard let client else { return false }
        do {
            snapshot = try await op(client)
            return true
        } catch {
            lastError = error.localizedDescription
            return false
        }
    }

    /// Sends a prompt. `projectId == nil` starts a new project in `repoId`.
    /// Returns the project id the turn landed in.
    public func send(_ prompt: String, repoId: String?, projectId: String?, subagentId: String?) async -> String? {
        guard let client else { return nil }
        do {
            let res = try await client.submitPrompt(
                SubmitPromptRequest(prompt: prompt, repoId: repoId, projectId: projectId, subagentId: subagentId))
            snapshot = res.snapshot
            return res.projectId
        } catch {
            lastError = error.localizedDescription
            return nil
        }
    }

    // MARK: Derived

    public var workspace: WorkspaceState? { snapshot?.workspace }
    public var repos: [Repo] { workspace?.repos ?? [] }

    public func project(_ id: String) -> Project? {
        workspace?.projects.first { $0.id == id }
    }

    public func modelName(_ id: String?) -> String {
        guard let id else { return "Default" }
        return snapshot?.models.first { $0.id == id }?.name ?? id
    }
}

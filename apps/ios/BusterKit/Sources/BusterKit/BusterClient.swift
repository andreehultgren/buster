import Foundation

public enum BusterClientError: LocalizedError, Sendable {
    case invalidURL(String)
    case http(Int, String)
    case transport(String)

    public var errorDescription: String? {
        switch self {
        case .invalidURL(let raw): "Invalid server URL: \(raw)"
        case .http(403, let msg): "Forbidden: \(msg). Is this device signed in to the allowed Tailscale account?"
        case .http(let code, let msg): "HTTP \(code): \(msg)"
        case .transport(let msg): msg
        }
    }
}

/// Talks to busterd. Auth is implicit: busterd verifies the caller's
/// Tailscale identity via `tailscale whois`, so no token is needed from iOS.
/// An optional token is supported for loopback testing on the Mac.
public final class BusterClient: Sendable {
    public let baseURL: URL
    private let localToken: String?
    private let session: URLSession

    public static let defaultPort = 7842

    /// Accepts `host`, `host:port`, `http://host:port` or `https://host`.
    /// Bare hosts default to `http://host:7842` (direct tailnet bind).
    public static func normalize(_ raw: String) throws -> URL {
        var s = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        while s.hasSuffix("/") { s.removeLast() }
        guard !s.isEmpty else { throw BusterClientError.invalidURL(raw) }
        if !s.contains("://") {
            s = "http://" + s
        }
        guard var comps = URLComponents(string: s), comps.host?.isEmpty == false else {
            throw BusterClientError.invalidURL(raw)
        }
        if comps.scheme == "http" && comps.port == nil { comps.port = defaultPort }
        guard let url = comps.url else { throw BusterClientError.invalidURL(raw) }
        return url
    }

    public init(baseURL: URL, localToken: String? = nil) {
        self.baseURL = baseURL
        self.localToken = localToken
        let config = URLSessionConfiguration.default
        config.timeoutIntervalForRequest = 20
        config.waitsForConnectivity = false
        self.session = URLSession(configuration: config)
    }

    // MARK: - Coding

    static let decoder: JSONDecoder = {
        let d = JSONDecoder()
        d.keyDecodingStrategy = .convertFromSnakeCase
        return d
    }()

    static let encoder: JSONEncoder = {
        let e = JSONEncoder()
        e.keyEncodingStrategy = .convertToSnakeCase
        return e
    }()

    private struct Empty: Encodable {}

    private func request<Body: Encodable, Out: Decodable>(
        _ method: String, _ path: String, body: Body? = Optional<Empty>.none
    ) async throws -> Out {
        var req = URLRequest(url: baseURL.appending(path: path))
        req.httpMethod = method
        req.setValue("application/json", forHTTPHeaderField: "Accept")
        if let localToken { req.setValue(localToken, forHTTPHeaderField: "x-buster-local-token") }
        if let body {
            req.setValue("application/json", forHTTPHeaderField: "Content-Type")
            req.httpBody = try Self.encoder.encode(body)
        }
        let data: Data
        let response: URLResponse
        do {
            (data, response) = try await session.data(for: req)
        } catch {
            throw BusterClientError.transport(error.localizedDescription)
        }
        let status = (response as? HTTPURLResponse)?.statusCode ?? 0
        guard (200..<300).contains(status) else {
            let msg = (try? Self.decoder.decode(ErrorBody.self, from: data).error)
                ?? String(data: data, encoding: .utf8) ?? ""
            throw BusterClientError.http(status, msg)
        }
        do {
            return try Self.decoder.decode(Out.self, from: data)
        } catch {
            throw BusterClientError.transport("Decode \(path): \(error)")
        }
    }

    private static func seg(_ s: String) -> String {
        s.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed.subtracting(["/"])) ?? s
    }

    // MARK: - API (src/daemon/mod.rs build_router)

    public func health() async throws -> HealthResponse { try await request("GET", "api/v1/health") }
    public func state() async throws -> WorkspaceSnapshot { try await request("GET", "api/v1/state") }

    public func selectRepo(_ id: String) async throws -> WorkspaceSnapshot {
        try await request("POST", "api/v1/repos/\(Self.seg(id))/select")
    }
    public func newProject() async throws -> WorkspaceSnapshot { try await request("POST", "api/v1/projects") }
    public func selectProject(_ id: String) async throws -> WorkspaceSnapshot {
        try await request("POST", "api/v1/projects/\(Self.seg(id))/select")
    }
    public func deleteProject(_ id: String) async throws -> WorkspaceSnapshot {
        try await request("DELETE", "api/v1/projects/\(Self.seg(id))")
    }
    public func setArchived(_ id: String, _ archived: Bool) async throws -> WorkspaceSnapshot {
        struct B: Encodable { var archived: Bool }
        return try await request("PATCH", "api/v1/projects/\(Self.seg(id))/archive", body: B(archived: archived))
    }
    public func setPhase(_ id: String, _ phase: ProjectPhase) async throws -> WorkspaceSnapshot {
        struct B: Encodable { var phase: ProjectPhase }
        return try await request("PATCH", "api/v1/projects/\(Self.seg(id))/phase", body: B(phase: phase))
    }
    public func resolveBlocker(project id: String, resolution: String) async throws -> WorkspaceSnapshot {
        struct B: Encodable { var resolution: String }
        return try await request("POST", "api/v1/projects/\(Self.seg(id))/blocker/resolve", body: B(resolution: resolution))
    }
    public func clearBlocker(project id: String) async throws -> WorkspaceSnapshot {
        try await request("DELETE", "api/v1/projects/\(Self.seg(id))/blocker")
    }
    public func cancelTurn(project id: String) async throws -> WorkspaceSnapshot {
        try await request("POST", "api/v1/projects/\(Self.seg(id))/cancel")
    }
    public func createSubagent(project: String, _ body: CreateSubagentRequest) async throws -> WorkspaceSnapshot {
        try await request("POST", "api/v1/projects/\(Self.seg(project))/subagents", body: body)
    }
    public func selectSubagent(project: String, subagent: String) async throws -> WorkspaceSnapshot {
        try await request("POST", "api/v1/projects/\(Self.seg(project))/subagents/\(Self.seg(subagent))/select")
    }
    public func deleteSubagent(project: String, subagent: String) async throws -> WorkspaceSnapshot {
        try await request("DELETE", "api/v1/projects/\(Self.seg(project))/subagents/\(Self.seg(subagent))")
    }
    public func submitPrompt(_ body: SubmitPromptRequest) async throws -> SubmitPromptResponse {
        try await request("POST", "api/v1/prompts", body: body)
    }
    public func updateSettings(_ body: UpdateSettingsRequest) async throws -> WorkspaceSnapshot {
        try await request("PATCH", "api/v1/settings", body: body)
    }
    public func reviewSubagents() async throws -> SubagentReviewData {
        try await request("POST", "api/v1/settings/subagents/review")
    }

    public func tickets() async throws -> TicketsViewData { try await request("GET", "api/v1/views/tickets") }
    public func createTicket(_ body: CreateTicketRequest) async throws -> TicketsViewData {
        try await request("POST", "api/v1/views/tickets", body: body)
    }
    public func updateTicket(_ id: String, _ body: UpdateTicketRequest) async throws -> TicketsViewData {
        try await request("PATCH", "api/v1/views/tickets/\(Self.seg(id))", body: body)
    }
    public func deleteTicket(_ id: String) async throws -> TicketsViewData {
        try await request("DELETE", "api/v1/views/tickets/\(Self.seg(id))")
    }
    public func github() async throws -> GithubViewData { try await request("GET", "api/v1/views/github") }
    public func brain() async throws -> BrainViewData { try await request("GET", "api/v1/views/brain") }
    public func brainMemory(_ id: String) async throws -> BrainNoteResponse {
        try await request("GET", "api/v1/views/brain/memory/\(Self.seg(id))")
    }

    // MARK: - Live events

    /// Streams snapshots from `/api/v1/events`. Ends (throws) when the socket drops;
    /// callers should reconnect with backoff.
    public func events() -> AsyncThrowingStream<WorkspaceSnapshot, Error> {
        var comps = URLComponents(url: baseURL.appending(path: "api/v1/events"), resolvingAgainstBaseURL: false)!
        comps.scheme = comps.scheme == "https" ? "wss" : "ws"
        var req = URLRequest(url: comps.url!)
        if let localToken { req.setValue(localToken, forHTTPHeaderField: "x-buster-local-token") }
        let task = session.webSocketTask(with: req)

        return AsyncThrowingStream { continuation in
            let pump = Task {
                task.resume()
                do {
                    while !Task.isCancelled {
                        let message = try await task.receive()
                        let data: Data
                        switch message {
                        case .string(let s): data = Data(s.utf8)
                        case .data(let d): data = d
                        @unknown default: continue
                        }
                        if let event = try? Self.decoder.decode(ServerEvent.self, from: data) {
                            continuation.yield(event.payload)
                        }
                    }
                    continuation.finish()
                } catch {
                    continuation.finish(throwing: BusterClientError.transport(error.localizedDescription))
                }
            }
            // Keepalive so NAT/tailnet paths and iOS don't idle the socket out.
            let ping = Task {
                while !Task.isCancelled {
                    try? await Task.sleep(for: .seconds(20))
                    task.sendPing { _ in }
                }
            }
            continuation.onTermination = { _ in
                pump.cancel(); ping.cancel()
                task.cancel(with: .goingAway, reason: nil)
            }
        }
    }
}

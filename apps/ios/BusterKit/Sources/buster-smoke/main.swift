import BusterKit
import Foundation

// Smoke test: decode every read endpoint from a live busterd.
// Usage: swift run buster-smoke [server-url]   (defaults to 127.0.0.1:7842 + ~/.buster/local-token)

let raw = CommandLine.arguments.dropFirst().first ?? "127.0.0.1"
let url = try BusterClient.normalize(raw)
let tokenPath = FileManager.default.homeDirectoryForCurrentUser.appending(path: ".buster/local-token")
let token = (try? String(contentsOf: tokenPath, encoding: .utf8))?.trimmingCharacters(in: .whitespacesAndNewlines)
let client = BusterClient(baseURL: url, localToken: token)
print("→ \(url.absoluteString)")

func check<T>(_ name: String, _ op: () async throws -> T, _ describe: (T) -> String) async -> Bool {
    do { print("✓ \(name): \(describe(try await op()))"); return true }
    catch { print("✗ \(name): \(error.localizedDescription)"); return false }
}

var ok = true
ok = await check("health", { try await client.health() }) { "v\($0.version) as \($0.peer.login) via \($0.peer.source)" } && ok
ok = await check("state", { try await client.state() }) {
    "\($0.workspace.projects.count) projects, \($0.models.count) models, active=\($0.workspace.activeModelId ?? "-"), tailscale=\($0.tailscale.backendState)"
} && ok
ok = await check("tickets", { try await client.tickets() }) { "\($0.tickets.count) tickets" } && ok
ok = await check("github", { try await client.github() }) { "\($0.authoredPrs.count) authored, \($0.reviewRequestedPrs.count) review \($0.error.map { "(err: \($0))" } ?? "")" } && ok
ok = await check("brain", { try await client.brain() }) { "\($0.priorities.count) priorities, \($0.entries.count) entries" } && ok
ok = await check("events", {
    var it = client.events().makeAsyncIterator()
    return try await it.next()
}) { "first snapshot with \($0?.workspace.projects.count ?? -1) projects" } && ok

exit(ok ? 0 : 1)

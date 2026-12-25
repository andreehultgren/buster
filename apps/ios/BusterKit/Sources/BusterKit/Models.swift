import Foundation

// Mirrors src/protocol.rs + src/state.rs (serde, snake_case). Decoded with
// JSONDecoder.keyDecodingStrategy = .convertFromSnakeCase.

public enum MessageRole: String, Codable, Sendable { case user, assistant }

public struct ToolActivity: Codable, Hashable, Sendable, Identifiable {
    public var id: String
    public var name: String
    public var summary: String
    public var output: String
    public var isError: Bool
    public var completed: Bool
}

public struct ChatMessage: Codable, Hashable, Sendable {
    public var role: MessageRole
    public var body: String
    public var thinking: String
    public var streaming: Bool
    public var toolCalls: [ToolActivity]

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        role = try c.decode(MessageRole.self, forKey: .role)
        body = try c.decode(String.self, forKey: .body)
        thinking = try c.decodeIfPresent(String.self, forKey: .thinking) ?? ""
        streaming = try c.decodeIfPresent(Bool.self, forKey: .streaming) ?? false
        toolCalls = try c.decodeIfPresent([ToolActivity].self, forKey: .toolCalls) ?? []
    }
}

public enum SubagentKind: String, Codable, Sendable, CaseIterable { case temporary, permanent }
public enum SubagentStatus: String, Codable, Sendable { case idle, running, completed, failed }

public struct Subagent: Codable, Hashable, Sendable, Identifiable {
    public var id: String
    public var name: String
    public var kind: SubagentKind
    public var rolePrompt: String?
    public var modelId: String?
    public var templateId: String?
    public var lastDurationMs: UInt64?
    public var status: SubagentStatus
    public var messages: [ChatMessage]?
}

public enum ProjectPhase: String, Codable, Hashable, Sendable, CaseIterable {
    case scoping, executing, reviewing, stacking, publishing, completed

    public var label: String {
        rawValue.capitalized
    }

    public var stepNumber: Int {
        switch self {
        case .scoping: 1
        case .executing: 2
        case .reviewing: 3
        case .stacking: 4
        case .publishing: 5
        case .completed: 6
        }
    }
}

public struct BlockerQuestion: Codable, Hashable, Sendable {
    public var prompt: String
    public var options: [String]

    public init(prompt: String, options: [String] = []) {
        self.prompt = prompt
        self.options = options
    }

    public init(from decoder: Decoder) throws {
        if let single = try? decoder.singleValueContainer(),
           let text = try? single.decode(String.self) {
            self.prompt = text
            self.options = []
            return
        }
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.prompt = try container.decode(String.self, forKey: .prompt)
        self.options = try container.decodeIfPresent([String].self, forKey: .options) ?? []
    }
}

public struct ProjectBlocker: Codable, Hashable, Sendable, Identifiable {
    public var id: String
    public var title: String
    public var reason: String
    public var actionRequired: String
    public var questions: [BlockerQuestion]
    public var options: [String]
    public var ticketId: String?

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        id = try container.decode(String.self, forKey: .id)
        title = try container.decode(String.self, forKey: .title)
        reason = try container.decode(String.self, forKey: .reason)
        actionRequired = try container.decode(String.self, forKey: .actionRequired)
        questions = try container.decodeIfPresent([BlockerQuestion].self, forKey: .questions) ?? []
        options = try container.decodeIfPresent([String].self, forKey: .options) ?? []
        ticketId = try container.decodeIfPresent(String.self, forKey: .ticketId)
    }
}

public struct SubagentTemplate: Codable, Hashable, Sendable, Identifiable {
    public var id: String
    public var name: String
    public var purpose: String
    public var rolePrompt: String
    public var defaultKind: SubagentKind
    public var modelId: String?

    public init(
        id: String,
        name: String,
        purpose: String,
        rolePrompt: String = "",
        defaultKind: SubagentKind = .temporary,
        modelId: String? = nil
    ) {
        self.id = id
        self.name = name
        self.purpose = purpose
        self.rolePrompt = rolePrompt
        self.defaultKind = defaultKind
        self.modelId = modelId
    }
}

public struct SubagentPerformanceStat: Codable, Hashable, Sendable, Identifiable {
    public var id: String { templateId }
    public var templateId: String
    public var templateName: String
    public var configuredModel: String
    public var totalRuns: Int
    public var completedRuns: Int
    public var failedRuns: Int
    public var totalToolCalls: Int
    public var failedToolCalls: Int
    public var avgDurationMs: UInt64?
}

public struct SubagentModificationSuggestion: Codable, Hashable, Sendable, Identifiable {
    public var id: String { "\(action)-\(templateId)-\(name)" }
    public var action: String
    public var templateId: String
    public var name: String
    public var purpose: String
    public var rolePrompt: String
    public var defaultKind: SubagentKind
    public var suggestedModelId: String?
    public var rationale: String
}

public struct SubagentReviewData: Codable, Sendable {
    public var summary: String
    public var stats: [SubagentPerformanceStat]
    public var suggestions: [SubagentModificationSuggestion]
    public var reviewedAt: String
    public var error: String?
}

public struct Repo: Codable, Hashable, Sendable, Identifiable {
    public var id: String
    public var name: String
    public var path: String
}

public struct Project: Codable, Hashable, Sendable, Identifiable {
    public var id: String
    public var repoId: String?
    public var group: String?
    public var archived: Bool?
    public var phase: ProjectPhase?
    public var blocker: ProjectBlocker?
    public var name: String
    public var path: String
    public var worktreeBranch: String?
    public var messages: [ChatMessage]?
    public var subagents: [Subagent]?

    public var isArchived: Bool { archived ?? false }
    public var isBlocked: Bool { blocker != nil }
    public var currentPhase: ProjectPhase { phase ?? .executing }
    public var runningSubagents: [Subagent] {
        (subagents ?? []).filter { $0.status == .running }
    }
    public var isRunning: Bool {
        (messages?.last?.streaming ?? false) || !runningSubagents.isEmpty
    }
}

public enum AccessLevel: String, Codable, Sendable, CaseIterable {
    case fullAccess = "full_access", askBeforeEdits = "ask_before_edits", readOnly = "read_only"
    public var label: String {
        switch self {
        case .fullAccess: "Full access"
        case .askBeforeEdits: "Ask before edits"
        case .readOnly: "Read only"
        }
    }
}

public enum ReasoningEffort: String, Codable, Sendable, CaseIterable {
    case low, medium, high
    public var label: String { rawValue.capitalized }
}

public enum ModelProfile: String, Codable, Sendable, CaseIterable {
    case custom, fast, deep
    public var label: String { rawValue.capitalized }
}

public struct WorkspaceState: Codable, Sendable {
    public var repos: [Repo]?
    public var projects: [Project]
    public var activeRepoId: String?
    public var activeProjectId: String?
    public var activeSubagentId: String?
    public var activeModelId: String?
    public var accessLevel: AccessLevel
    public var modelProfile: ModelProfile
    public var reasoningEffort: ReasoningEffort
    public var subagentTemplates: [SubagentTemplate]?
}

public struct ModelSummary: Codable, Hashable, Sendable, Identifiable {
    public var id: String
    public var name: String
    public var provider: String
    public var model: String
}

public struct TailscaleStatus: Codable, Sendable {
    public var available: Bool
    public var running: Bool
    public var backendState: String
    public var tailscaleIpv4: String?
    public var dnsName: String?
    public var ownerLogin: String?
}

public struct WorkspaceSnapshot: Codable, Sendable {
    public var workspace: WorkspaceState
    public var models: [ModelSummary]
    public var tailscale: TailscaleStatus
    public var connectedClients: Int
}

public struct AuthenticatedPeer: Codable, Sendable {
    public var source: String
    public var login: String
    public var displayName: String?
    public var nodeName: String?
    public var peerIp: String
}

public struct HealthResponse: Codable, Sendable {
    public var ok: Bool
    public var version: String
    public var peer: AuthenticatedPeer
}

public struct SubmitPromptRequest: Codable, Sendable {
    public var prompt: String
    public var repoId: String?
    public var projectId: String?
    public var subagentId: String?
    public var modelId: String?
    public init(prompt: String, repoId: String? = nil, projectId: String? = nil,
                subagentId: String? = nil, modelId: String? = nil) {
        self.prompt = prompt; self.repoId = repoId; self.projectId = projectId
        self.subagentId = subagentId; self.modelId = modelId
    }
}

public struct SubmitPromptResponse: Codable, Sendable {
    public var projectId: String
    public var subagentId: String?
    public var messageIndex: Int
    public var snapshot: WorkspaceSnapshot
}

public struct UpdateSettingsRequest: Codable, Sendable {
    public var accessLevel: AccessLevel?
    public var modelProfile: ModelProfile?
    public var reasoningEffort: ReasoningEffort?
    public var activeModelId: String?
    public var subagentTemplates: [SubagentTemplate]?
    public init(accessLevel: AccessLevel? = nil, modelProfile: ModelProfile? = nil,
                reasoningEffort: ReasoningEffort? = nil, activeModelId: String? = nil,
                subagentTemplates: [SubagentTemplate]? = nil) {
        self.accessLevel = accessLevel; self.modelProfile = modelProfile
        self.reasoningEffort = reasoningEffort; self.activeModelId = activeModelId
        self.subagentTemplates = subagentTemplates
    }
}

public struct CreateSubagentRequest: Codable, Sendable {
    public var name: String
    public var kind: SubagentKind
    public var rolePrompt: String
    public var modelId: String?
    public init(name: String, kind: SubagentKind, rolePrompt: String = "", modelId: String? = nil) {
        self.name = name; self.kind = kind; self.rolePrompt = rolePrompt; self.modelId = modelId
    }
}

public enum TicketStatus: String, Codable, Sendable, CaseIterable {
    case todo, inProgress = "in_progress", done
    public var label: String {
        switch self { case .todo: "Todo"; case .inProgress: "In Progress"; case .done: "Done" }
    }
    public var next: TicketStatus {
        switch self { case .todo: .inProgress; case .inProgress: .done; case .done: .todo }
    }
}

public struct TicketItem: Codable, Hashable, Sendable, Identifiable {
    public var id: String
    public var identifier: String
    public var title: String
    public var description: String?
    public var status: TicketStatus
    public var projectId: String
    public var updatedAt: String
}

public struct TicketsViewData: Codable, Sendable {
    public var tickets: [TicketItem]
    public var error: String?
}

public struct CreateTicketRequest: Codable, Sendable {
    public var title: String
    public var description: String
    public var projectId: String?
    public init(title: String, description: String = "", projectId: String? = nil) {
        self.title = title; self.description = description; self.projectId = projectId
    }
}

public struct UpdateTicketRequest: Codable, Sendable {
    public var title: String?
    public var description: String?
    public var status: TicketStatus?
    public init(title: String? = nil, description: String? = nil, status: TicketStatus? = nil) {
        self.title = title; self.description = description; self.status = status
    }
}

public struct GithubPr: Codable, Hashable, Sendable, Identifiable {
    public var number: Int
    public var title: String
    public var repository: String
    public var url: String
    public var isDraft: Bool
    public var updatedAt: String
    public var author: String?
    public var id: String { "\(repository)#\(number)" }
}

public struct GithubViewData: Codable, Sendable {
    public var authoredPrs: [GithubPr]
    public var reviewRequestedPrs: [GithubPr]
    public var error: String?
}

public struct BrainPriority: Codable, Hashable, Sendable, Identifiable {
    public var id: String
    public var rank: Int
    public var title: String
    public var details: String
    public var status: String
}

public struct BrainEntry: Codable, Hashable, Sendable, Identifiable {
    public var id: String
    public var title: String
    public var source: String
    public var tags: [String]
    public var url: String
    public var updatedAt: String
}

public struct BrainViewData: Codable, Sendable {
    public var totalCount: Int
    public var priorities: [BrainPriority]
    public var entries: [BrainEntry]
    public var error: String?
}

public struct BrainNoteResponse: Codable, Sendable {
    public var id: String
    public var title: String
    public var content: String
    public var source: String
    public var tags: [String]
    public var url: String
    public var error: String?
}

/// `{"type": "snapshot" | "state_changed", "payload": WorkspaceSnapshot}`
public struct ServerEvent: Decodable, Sendable {
    public var type: String
    public var payload: WorkspaceSnapshot
}

public struct ErrorBody: Decodable, Sendable { public var error: String }

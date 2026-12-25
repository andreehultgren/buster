import BusterKit
import SwiftUI

struct ChatView: View {
    let store: RemoteStore
    let route: ChatRoute
    @Binding var path: [ChatRoute]

    @State private var draft = ""
    @State private var sending = false
    @State private var showNewSubagent = false
    @State private var showBlockerSheet = false
    @State private var dismissedBlockerIds: Set<String> = []
    @FocusState private var composerFocused: Bool

    private var projectId: String? {
        switch route {
        case .project(let id), .subagent(let id, _): id
        case .new: nil
        }
    }

    private var subagentId: String? {
        if case .subagent(_, let s) = route { s } else { nil }
    }

    private var project: Project? { projectId.flatMap(store.project) }
    private var subagent: Subagent? {
        guard let subagentId else { return nil }
        return project?.subagents?.first { $0.id == subagentId }
    }

    private var messages: [ChatMessage] {
        if subagentId != nil { return subagent?.messages ?? [] }
        return project?.messages ?? []
    }

    private var isBusy: Bool {
        if let subagent { return subagent.status == .running }
        return messages.last?.streaming ?? false
    }

    private var title: String {
        if let subagent { return subagent.name }
        if let project { return project.name }
        return "New chat"
    }

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 14) {
                    if let project, subagentId == nil {
                        PhaseStatusBanner(project: project, onOpenBlocker: {
                            showBlockerSheet = true
                        }, onClearBlocker: {
                            Task { await store.perform { try await $0.clearBlocker(project: project.id) } }
                        })
                    }
                    if let project, subagentId == nil, let subs = project.subagents, !subs.isEmpty {
                        SubagentStrip(projectId: project.id, subagents: subs)
                    }
                    if messages.isEmpty {
                        ContentUnavailableView(
                            "Start a conversation",
                            systemImage: "text.bubble",
                            description: Text(route.isNew ? "Your first message creates a new project on the Mac." : "No messages yet.")
                        )
                        .padding(.top, 60)
                    }
                    ForEach(Array(messages.enumerated()), id: \.offset) { _, message in
                        MessageBubble(
                            message: message,
                            runningSubagents: subagentId == nil ? (project?.runningSubagents ?? []) : [],
                            projectId: projectId
                        )
                    }
                    Color.clear.frame(height: 1).id("bottom")
                }
                .padding()
            }
            .defaultScrollAnchor(.bottom)
            .scrollDismissesKeyboard(.interactively)
            .onChange(of: messages.last?.body) { _, _ in
                withAnimation(.easeOut(duration: 0.15)) { proxy.scrollTo("bottom", anchor: .bottom) }
            }
            .onChange(of: messages.count) { _, _ in
                proxy.scrollTo("bottom", anchor: .bottom)
            }
            .onChange(of: project?.blocker?.id) { _, newId in
                if let newId, subagentId == nil, !dismissedBlockerIds.contains(newId) {
                    showBlockerSheet = true
                }
            }
            .onAppear {
                if let blockerId = project?.blocker?.id, subagentId == nil, !dismissedBlockerIds.contains(blockerId) {
                    showBlockerSheet = true
                }
            }
        }
        .safeAreaInset(edge: .bottom) { composer }
        .navigationTitle(title)
        .inlineTitle()
        .toolbar {
            ToolbarItem(placement: .trailing) {
                Menu {
                    if let projectId {
                        Button {
                            Task {
                                if let subagentId {
                                    await store.perform { try await $0.selectSubagent(project: projectId, subagent: subagentId) }
                                } else {
                                    await store.perform { try await $0.selectProject(projectId) }
                                }
                            }
                        } label: { Label("Show on Mac", systemImage: "desktopcomputer") }
                        if subagentId == nil {
                            Button { showNewSubagent = true } label: {
                                Label("New subagent", systemImage: "person.badge.plus")
                            }
                        }
                        if let path = project?.worktreeBranch ?? project?.path {
                            Text(path)
                        }
                    }
                    Text("Model: \(store.modelName(subagent?.modelId ?? store.workspace?.activeModelId))")
                } label: {
                    Image(systemName: "ellipsis.circle")
                }
            }
        }
        .sheet(isPresented: $showNewSubagent) {
            if let projectId {
                NewSubagentSheet(store: store, projectId: projectId) { newId in
                    path.append(.subagent(project: projectId, subagent: newId))
                }
            }
        }
        .sheet(isPresented: $showBlockerSheet) {
            if let projectId, let blocker = project?.blocker {
                BlockerSheet(
                    store: store,
                    projectId: projectId,
                    blocker: blocker,
                    onDismissWithoutResolve: {
                        dismissedBlockerIds.insert(blocker.id)
                        showBlockerSheet = false
                    }
                )
                .presentationDetents([.medium, .large])
            }
        }
    }

    private var composer: some View {
        HStack(alignment: .bottom, spacing: 8) {
            TextField(isBusy ? "Agent working…" : "Message Buster", text: $draft, axis: .vertical)
                .lineLimit(1...6)
                .focused($composerFocused)
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
                .background(.fill.tertiary, in: RoundedRectangle(cornerRadius: 18))
            if isBusy, let projectId {
                Button {
                    Task { await store.perform { try await $0.cancelTurn(project: projectId) } }
                } label: {
                    Image(systemName: "stop.circle.fill")
                        .font(.system(size: 32))
                        .foregroundStyle(.red)
                }
                .accessibilityLabel("Stop run")
            } else {
                Button {
                    Task { await send() }
                } label: {
                    if sending {
                        ProgressView().frame(width: 32, height: 32)
                    } else {
                        Image(systemName: "arrow.up.circle.fill")
                            .font(.system(size: 32))
                    }
                }
                .disabled(draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || sending)
            }
        }
        .padding(.horizontal)
        .padding(.vertical, 8)
        .background(.bar)
    }

    private func send() async {
        let text = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        sending = true
        defer { sending = false }
        let repoId: String? = if case .new(let repo) = route { repo } else { project?.repoId }
        if let landed = await store.send(text, repoId: repoId, projectId: projectId, subagentId: subagentId) {
            draft = ""
            // A new chat becomes a real project: swap the route in place.
            if route.isNew, !path.isEmpty {
                path[path.count - 1] = .project(landed)
            }
        }
    }
}

private extension ChatRoute {
    var isNew: Bool { if case .new = self { true } else { false } }
}

private struct SubagentStrip: View {
    let projectId: String
    let subagents: [Subagent]

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack {
                ForEach(subagents) { sub in
                    NavigationLink(value: ChatRoute.subagent(project: projectId, subagent: sub.id)) {
                        HStack(spacing: 4) {
                            Circle().fill(sub.status.color).frame(width: 7, height: 7)
                            Text(sub.name).lineLimit(1)
                            Text(sub.kind == .permanent ? "perm" : "temp")
                                .font(.caption2).foregroundStyle(.secondary)
                        }
                        .font(.caption)
                        .padding(.horizontal, 10).padding(.vertical, 6)
                        .background(.fill.secondary, in: Capsule())
                    }
                    .buttonStyle(.plain)
                }
            }
        }
    }
}

extension SubagentStatus {
    var color: Color {
        switch self {
        case .idle: .gray
        case .running: .orange
        case .completed: .green
        case .failed: .red
        }
    }
}

private struct PhaseStatusBanner: View {
    let project: Project
    let onOpenBlocker: () -> Void
    let onClearBlocker: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                Circle()
                    .fill(project.isBlocked ? .red : (project.isRunning ? .orange : .green))
                    .frame(width: 7, height: 7)
                Text("Step \(project.currentPhase.stepNumber)/6 · \(project.currentPhase.label)")
                    .font(.caption.weight(.semibold))
                if !project.runningSubagents.isEmpty {
                    let count = project.runningSubagents.count
                    Text("Waiting on \(count) \(count == 1 ? "subagent" : "subagents")")
                        .font(.caption2.weight(.medium))
                        .foregroundStyle(.orange)
                        .padding(.horizontal, 6).padding(.vertical, 2)
                        .background(Color.orange.opacity(0.14), in: Capsule())
                } else if project.isRunning {
                    Text("Working…")
                        .font(.caption2.weight(.medium))
                        .foregroundStyle(.orange)
                }
                Spacer()
            }
            if let blocker = project.blocker {
                HStack(spacing: 8) {
                    Text("Blocked: \(blocker.title)")
                        .font(.caption.weight(.medium))
                        .foregroundStyle(.red)
                        .lineLimit(1)
                    Spacer()
                    Button("Resolve", action: onOpenBlocker)
                        .font(.caption.weight(.semibold))
                        .buttonStyle(.borderedProminent)
                        .tint(.red)
                        .controlSize(.mini)
                    Button(action: onClearBlocker) {
                        Image(systemName: "xmark")
                            .font(.caption2.weight(.semibold))
                    }
                    .foregroundStyle(.red)
                }
                .padding(10)
                .background(Color.red.opacity(0.12), in: RoundedRectangle(cornerRadius: 10))
            }
        }
    }
}

struct MessageBubble: View {
    let message: ChatMessage
    var runningSubagents: [Subagent] = []
    var projectId: String? = nil
    @State private var showTools = false
    @State private var showThinking = false

    var body: some View {
        if message.role == .user {
            HStack {
                Spacer(minLength: 40)
                Text(message.body)
                    .textSelection(.enabled)
                    .padding(.horizontal, 12).padding(.vertical, 8)
                    .background(Color.accentColor.opacity(0.18), in: RoundedRectangle(cornerRadius: 16))
            }
        } else {
            VStack(alignment: .leading, spacing: 8) {
                if !message.thinking.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    DisclosureGroup("Thought process", isExpanded: $showThinking) {
                        Text(message.thinking)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(.top, 4)
                    }
                    .font(.caption.weight(.medium))
                    .foregroundStyle(.secondary)
                }
                if !message.toolCalls.isEmpty {
                    let anyError = message.toolCalls.contains { $0.isError }
                    let activeTool = message.toolCalls.last { !$0.completed }
                    let count = message.toolCalls.count
                    DisclosureGroup(isExpanded: $showTools) {
                        VStack(alignment: .leading, spacing: 6) {
                            ForEach(message.toolCalls) { tool in
                                ToolRow(tool: tool)
                            }
                        }
                        .padding(.top, 4)
                    } label: {
                        HStack(spacing: 6) {
                            Circle()
                                .fill(activeTool != nil ? .orange : (anyError ? .red : .green))
                                .frame(width: 7, height: 7)
                            Text(activeTool.map { "Running \($0.name) · \(count) \(count == 1 ? "tool" : "tools")" }
                                 ?? "\(count) \(count == 1 ? "tool" : "tools") called")
                                .font(.caption.weight(.medium))
                                .foregroundStyle(.secondary)
                        }
                    }
                    .padding(.horizontal, 10).padding(.vertical, 6)
                    .background(.fill.quaternary, in: RoundedRectangle(cornerRadius: 8))
                }
                if !message.body.isEmpty {
                    Text(markdown(message.body))
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                if message.streaming {
                    HStack(spacing: 6) {
                        ProgressView().controlSize(.mini)
                        if !runningSubagents.isEmpty {
                            let count = runningSubagents.count
                            Text("Waiting on \(count) \(count == 1 ? "subagent" : "subagents")…")
                                .font(.caption.weight(.medium))
                                .foregroundStyle(.orange)
                        } else if let active = message.toolCalls.last(where: { !$0.completed }) {
                            Text("Running \(active.name)…")
                                .font(.caption.weight(.medium))
                                .foregroundStyle(.orange)
                        } else {
                            Text(message.body.isEmpty ? "Thinking…" : "Working…")
                                .font(.caption.weight(.medium))
                                .foregroundStyle(.orange)
                        }
                    }
                    if !runningSubagents.isEmpty, let projectId {
                        SubagentStrip(projectId: projectId, subagents: runningSubagents)
                    }
                }
            }
        }
    }
}

private struct BlockerSheet: View {
    let store: RemoteStore
    let projectId: String
    let blocker: ProjectBlocker
    let onDismissWithoutResolve: () -> Void

    @State private var answers: [String] = ["", "", ""]
    @State private var generalReply = ""
    @State private var submitting = false

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    Text(blocker.actionRequired).font(.body.weight(.medium))
                    Text(blocker.reason).font(.callout).foregroundStyle(.secondary)
                } header: {
                    HStack(spacing: 6) {
                        Circle().fill(.red).frame(width: 7, height: 7)
                        Text(blocker.ticketId ?? "Blocked")
                    }
                }

                if !blocker.questions.isEmpty {
                    Section("Questions") {
                        ForEach(Array(blocker.questions.prefix(3).enumerated()), id: \.offset) { index, question in
                            VStack(alignment: .leading, spacing: 6) {
                                Text(question.prompt).font(.callout.weight(.medium))
                                if !question.options.isEmpty {
                                    ScrollView(.horizontal, showsIndicators: false) {
                                        HStack(spacing: 6) {
                                            ForEach(question.options, id: \.self) { choice in
                                                let selected = answers[index] == choice
                                                Button(choice) {
                                                    answers[index] = choice
                                                }
                                                .font(.caption)
                                                .buttonStyle(.bordered)
                                                .tint(selected ? .accentColor : .secondary)
                                                .controlSize(.small)
                                            }
                                        }
                                    }
                                }
                                TextField("Answer…", text: $answers[index])
                                    .textFieldStyle(.roundedBorder)
                            }
                            .padding(.vertical, 2)
                        }
                    }
                }

                if !blocker.options.isEmpty {
                    Section("Quick options") {
                        ForEach(blocker.options, id: \.self) { choice in
                            Button {
                                generalReply = choice
                            } label: {
                                HStack {
                                    Text(choice).foregroundStyle(.primary)
                                    Spacer()
                                    if generalReply == choice {
                                        Image(systemName: "checkmark").foregroundStyle(Color.accentColor)
                                    }
                                }
                            }
                        }
                    }
                }

                Section("Reply") {
                    TextField("Reply to unblock…", text: $generalReply)
                }
            }
            .navigationTitle(blocker.title)
            .inlineTitle()
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Close", action: onDismissWithoutResolve)
                }
                ToolbarItem(placement: .destructiveAction) {
                    Button("Clear", role: .destructive) {
                        Task {
                            await store.perform { try await $0.clearBlocker(project: projectId) }
                            onDismissWithoutResolve()
                        }
                    }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Submit") {
                        Task { await submit() }
                    }
                    .disabled(combinedResolution.isEmpty || submitting)
                }
            }
        }
    }

    private var combinedResolution: String {
        var lines: [String] = []
        for (index, question) in blocker.questions.prefix(3).enumerated() {
            let answer = answers[index].trimmingCharacters(in: .whitespacesAndNewlines)
            if !answer.isEmpty {
                lines.append("\(index + 1). \(question.prompt) -> \(answer)")
            }
        }
        let reply = generalReply.trimmingCharacters(in: .whitespacesAndNewlines)
        if !reply.isEmpty {
            lines.append(reply)
        }
        return lines.joined(separator: "\n")
    }

    private func submit() async {
        let payload = combinedResolution
        guard !payload.isEmpty else { return }
        submitting = true
        defer { submitting = false }
        let ok = await store.perform {
            try await $0.resolveBlocker(project: projectId, resolution: payload)
        }
        if ok {
            onDismissWithoutResolve()
        }
    }
}

private struct ToolRow: View {
    let tool: ToolActivity
    @State private var expanded = false

    var body: some View {
        DisclosureGroup(isExpanded: $expanded) {
            Text(tool.output.isEmpty ? "(no output)" : String(tool.output.prefix(4000)))
                .font(.caption.monospaced())
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(8)
                .background(.fill.quaternary, in: RoundedRectangle(cornerRadius: 8))
        } label: {
            HStack(spacing: 6) {
                if !tool.completed {
                    ProgressView().controlSize(.mini)
                } else {
                    Image(systemName: tool.isError ? "xmark.octagon.fill" : "checkmark.circle.fill")
                        .foregroundStyle(tool.isError ? .red : .green)
                }
                Text(tool.name).font(.caption.monospaced().weight(.semibold))
                Text(tool.summary).font(.caption).foregroundStyle(.secondary).lineLimit(1)
            }
        }
        .font(.caption)
    }
}

private struct NewSubagentSheet: View {
    let store: RemoteStore
    let projectId: String
    let onCreated: (String) -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var name = ""
    @State private var kind: SubagentKind = .temporary
    @State private var rolePrompt = ""
    @State private var modelId: String?

    var body: some View {
        NavigationStack {
            Form {
                TextField("Name (e.g. reviewer)", text: $name)
                Picker("Kind", selection: $kind) {
                    Text("Temporary").tag(SubagentKind.temporary)
                    Text("Permanent").tag(SubagentKind.permanent)
                }
                Picker("Model", selection: $modelId) {
                    Text("Workspace default").tag(String?.none)
                    ForEach(store.snapshot?.models ?? []) { Text($0.name).tag(Optional($0.id)) }
                }
                Section("Role prompt") {
                    TextField("Optional instructions", text: $rolePrompt, axis: .vertical).lineLimit(3...8)
                }
            }
            .navigationTitle("New subagent")
            .inlineTitle()
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Create") {
                        Task {
                            let before = Set(store.project(projectId)?.subagents?.map(\.id) ?? [])
                            let ok = await store.perform {
                                try await $0.createSubagent(project: projectId, CreateSubagentRequest(
                                    name: name.trimmingCharacters(in: .whitespaces), kind: kind,
                                    rolePrompt: rolePrompt, modelId: modelId))
                            }
                            dismiss()
                            if ok, let created = store.project(projectId)?.subagents?.first(where: { !before.contains($0.id) }) {
                                onCreated(created.id)
                            }
                        }
                    }
                    .disabled(name.trimmingCharacters(in: .whitespaces).isEmpty)
                }
            }
        }
    }
}

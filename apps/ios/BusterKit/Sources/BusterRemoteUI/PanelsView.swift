import BusterKit
import SwiftUI

// MARK: - Tickets

struct TicketsView: View {
    let store: RemoteStore
    @State private var data: TicketsViewData?
    @State private var filter: TicketStatus?
    @State private var showNew = false
    @State private var newTitle = ""

    private var tickets: [TicketItem] {
        (data?.tickets ?? []).filter { filter == nil || $0.status == filter }
    }

    var body: some View {
        NavigationStack {
            List {
                Picker("Status", selection: $filter) {
                    Text("All").tag(TicketStatus?.none)
                    ForEach(TicketStatus.allCases, id: \.self) { Text($0.label).tag(Optional($0)) }
                }
                .pickerStyle(.segmented)
                .listRowBackground(Color.clear)

                if let error = data?.error { Text(error).foregroundStyle(.red) }
                ForEach(tickets) { ticket in
                    HStack {
                        Button {
                            mutate { try await $0.updateTicket(ticket.id, UpdateTicketRequest(status: ticket.status.next)) }
                        } label: {
                            Image(systemName: ticket.status.icon).foregroundStyle(ticket.status.tint)
                                .font(.title3)
                        }
                        .buttonStyle(.plain)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(ticket.title)
                                .strikethrough(ticket.status == .done)
                            HStack {
                                Text(ticket.identifier).font(.caption.monospaced())
                                Text(ticket.status.label).font(.caption)
                            }
                            .foregroundStyle(.secondary)
                            if let d = ticket.description, !d.isEmpty {
                                Text(d).font(.caption).foregroundStyle(.secondary).lineLimit(2)
                            }
                        }
                    }
                    .swipeActions {
                        Button(role: .destructive) {
                            mutate { try await $0.deleteTicket(ticket.id) }
                        } label: { Label("Delete", systemImage: "trash") }
                    }
                }
            }
            .overlay {
                if data != nil && tickets.isEmpty {
                    ContentUnavailableView("No tickets", systemImage: "checklist")
                }
            }
            .navigationTitle("Tickets")
            .toolbar {
                ToolbarItem(placement: .trailing) {
                    Button { showNew = true } label: { Image(systemName: "plus") }
                }
            }
            .alert("New ticket", isPresented: $showNew) {
                TextField("Title", text: $newTitle)
                Button("Create") {
                    let title = newTitle
                    newTitle = ""
                    mutate { try await $0.createTicket(CreateTicketRequest(
                        title: title, projectId: store.workspace?.activeProjectId)) }
                }
                Button("Cancel", role: .cancel) { newTitle = "" }
            }
            .task { await load() }
            .refreshable { await load() }
        }
    }

    private func load() async {
        guard let client = store.client else { return }
        do { data = try await client.tickets() } catch { store.lastError = error.localizedDescription }
    }

    private func mutate(_ op: @escaping (BusterClient) async throws -> TicketsViewData) {
        guard let client = store.client else { return }
        Task {
            do { data = try await op(client) } catch { store.lastError = error.localizedDescription }
        }
    }
}

extension TicketStatus {
    var icon: String {
        switch self { case .todo: "circle"; case .inProgress: "circle.lefthalf.filled"; case .done: "checkmark.circle.fill" }
    }
    var tint: Color {
        switch self { case .todo: .secondary; case .inProgress: .orange; case .done: .green }
    }
}

// MARK: - Pull requests

struct PullRequestsView: View {
    let store: RemoteStore
    @State private var data: GithubViewData?
    @State private var loading = false

    var body: some View {
        NavigationStack {
            List {
                if let error = data?.error { Text(error).foregroundStyle(.red) }
                section("Review requested", data?.reviewRequestedPrs ?? [])
                section("Authored", data?.authoredPrs ?? [])
            }
            .overlay { if loading && data == nil { ProgressView() } }
            .navigationTitle("Pull requests")
            .task { await load() }
            .refreshable { await load() }
        }
    }

    @ViewBuilder
    private func section(_ title: String, _ prs: [GithubPr]) -> some View {
        if !prs.isEmpty {
            Section("\(title) (\(prs.count))") {
                ForEach(prs) { pr in
                    if let url = URL(string: pr.url) {
                        Link(destination: url) { PRRow(pr: pr) }
                            .foregroundStyle(.primary)
                    } else {
                        PRRow(pr: pr)
                    }
                }
            }
        }
    }

    private func load() async {
        guard let client = store.client else { return }
        loading = true
        defer { loading = false }
        do { data = try await client.github() } catch { store.lastError = error.localizedDescription }
    }
}

private struct PRRow: View {
    let pr: GithubPr
    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack(spacing: 6) {
                if pr.isDraft {
                    Text("Draft").font(.caption2.weight(.semibold))
                        .padding(.horizontal, 5).padding(.vertical, 1)
                        .background(.fill.secondary, in: Capsule())
                }
                Text(pr.title).lineLimit(2)
            }
            HStack {
                Text("\(pr.repository)#\(pr.number)").font(.caption.monospaced())
                if let author = pr.author { Text("· \(author)").font(.caption) }
            }
            .foregroundStyle(.secondary)
        }
    }
}

// MARK: - Brain

struct BrainView: View {
    let store: RemoteStore
    @State private var data: BrainViewData?
    @State private var search = ""

    private var entries: [BrainEntry] {
        let all = data?.entries ?? []
        guard !search.isEmpty else { return all }
        return all.filter {
            $0.title.localizedCaseInsensitiveContains(search) || $0.tags.contains { $0.localizedCaseInsensitiveContains(search) }
        }
    }

    var body: some View {
        NavigationStack {
            List {
                if let error = data?.error { Text(error).foregroundStyle(.red) }
                if let priorities = data?.priorities, !priorities.isEmpty, search.isEmpty {
                    Section("Priorities") {
                        ForEach(priorities.sorted { $0.rank < $1.rank }) { p in
                            VStack(alignment: .leading, spacing: 2) {
                                Text("\(p.rank). \(p.title)").font(.body.weight(.medium))
                                if !p.details.isEmpty {
                                    Text(p.details).font(.caption).foregroundStyle(.secondary).lineLimit(3)
                                }
                            }
                        }
                    }
                }
                Section(data.map { "Recent memories (\($0.totalCount) total)" } ?? "Recent memories") {
                    ForEach(entries) { entry in
                        NavigationLink {
                            MemoryDetail(store: store, entry: entry)
                        } label: {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(entry.title).lineLimit(2)
                                if !entry.tags.isEmpty {
                                    Text(entry.tags.joined(separator: " · ")).font(.caption2).foregroundStyle(.secondary)
                                }
                            }
                        }
                    }
                }
            }
            .searchable(text: $search, prompt: "Filter loaded memories")
            .navigationTitle("Brain")
            .task { await load() }
            .refreshable { await load() }
        }
    }

    private func load() async {
        guard let client = store.client else { return }
        do { data = try await client.brain() } catch { store.lastError = error.localizedDescription }
    }
}

private struct MemoryDetail: View {
    let store: RemoteStore
    let entry: BrainEntry
    @State private var note: BrainNoteResponse?

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                if let note {
                    if let error = note.error { Text(error).foregroundStyle(.red) }
                    Text(markdown(note.content)).textSelection(.enabled)
                    if !note.source.isEmpty {
                        Text("Source: \(note.source)").font(.caption).foregroundStyle(.secondary)
                    }
                    if let url = URL(string: note.url) { Link("Open in Brain", destination: url) }
                } else {
                    ProgressView().frame(maxWidth: .infinity)
                }
            }
            .padding()
        }
        .navigationTitle(entry.title)
        .inlineTitle()
        .task {
            guard let client = store.client else { return }
            do { note = try await client.brainMemory(entry.id) } catch { store.lastError = error.localizedDescription }
        }
    }
}

// MARK: - Settings

struct SettingsView: View {
    let store: RemoteStore
    @State private var reviewData: SubagentReviewData?
    @State private var reviewing = false
    @State private var editingTemplate: SubagentTemplate?
    @State private var showTemplateEditor = false

    var body: some View {
        NavigationStack {
            Form {
                if let ws = store.workspace {
                    Section("Agent") {
                        Picker("Model", selection: binding(ws.activeModelId ?? "") { UpdateSettingsRequest(activeModelId: $0) }) {
                            ForEach(store.snapshot?.models ?? []) { m in
                                Text(m.name).tag(m.id)
                            }
                        }
                        Picker("Access", selection: binding(ws.accessLevel) { UpdateSettingsRequest(accessLevel: $0) }) {
                            ForEach(AccessLevel.allCases, id: \.self) { Text($0.label).tag($0) }
                        }
                        Picker("Reasoning", selection: binding(ws.reasoningEffort) { UpdateSettingsRequest(reasoningEffort: $0) }) {
                            ForEach(ReasoningEffort.allCases, id: \.self) { Text($0.label).tag($0) }
                        }
                        Picker("Profile", selection: binding(ws.modelProfile) { UpdateSettingsRequest(modelProfile: $0) }) {
                            ForEach(ModelProfile.allCases, id: \.self) { Text($0.label).tag($0) }
                        }
                    }

                    Section {
                        Button {
                            Task { await runReview() }
                        } label: {
                            HStack {
                                Label(reviewing ? "Reviewing Roster…" : "Review Subagent Roster", systemImage: "sparkles")
                                Spacer()
                                if reviewing { ProgressView().controlSize(.small) }
                            }
                        }
                        .disabled(reviewing)

                        if let review = reviewData {
                            if !review.summary.isEmpty {
                                Text(review.summary).font(.caption).foregroundStyle(.secondary)
                            }
                            if let error = review.error {
                                Text(error).font(.caption).foregroundStyle(.red)
                            }
                            ForEach(Array(review.suggestions.enumerated()), id: \.element.id) { index, suggestion in
                                VStack(alignment: .leading, spacing: 4) {
                                    HStack {
                                        Text(suggestion.action.capitalized)
                                            .font(.caption2.weight(.semibold))
                                            .padding(.horizontal, 6).padding(.vertical, 1)
                                            .background(.fill.secondary, in: Capsule())
                                        Text(suggestion.name).font(.callout.weight(.semibold))
                                        Spacer()
                                        Button("Apply") {
                                            Task { await applySuggestion(at: index) }
                                        }
                                        .buttonStyle(.bordered)
                                        .controlSize(.mini)
                                    }
                                    Text("Model: \(store.modelName(suggestion.suggestedModelId))")
                                        .font(.caption2).foregroundStyle(.secondary)
                                    Text(suggestion.rationale).font(.caption).foregroundStyle(.secondary)
                                }
                                .padding(.vertical, 2)
                            }
                        }

                        ForEach(ws.subagentTemplates ?? []) { template in
                            Button {
                                editingTemplate = template
                                showTemplateEditor = true
                            } label: {
                                VStack(alignment: .leading, spacing: 3) {
                                    HStack {
                                        Text(template.name).font(.body.weight(.medium)).foregroundStyle(.primary)
                                        Spacer()
                                        Text(store.modelName(template.modelId))
                                            .font(.caption).foregroundStyle(.secondary)
                                    }
                                    Text(template.purpose)
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                        .lineLimit(2)
                                }
                            }
                            .swipeActions {
                                Button(role: .destructive) {
                                    Task { await removeTemplate(id: template.id) }
                                } label: { Label("Delete", systemImage: "trash") }
                            }
                        }

                        Button {
                            editingTemplate = nil
                            showTemplateEditor = true
                        } label: {
                            Label("Add Subagent", systemImage: "plus")
                        }
                    } header: {
                        Text("Available Subagents")
                    }
                }

                Section("Connection") {
                    LabeledContent("Server", value: store.client?.baseURL.absoluteString ?? "-")
                    LabeledContent("Status") {
                        HStack(spacing: 6) {
                            ConnectionBadge(connection: store.connection)
                            Text(statusText)
                        }
                    }
                    if let peer = store.peer {
                        LabeledContent("Signed in as", value: peer.login)
                        if let node = peer.nodeName { LabeledContent("This device", value: node) }
                    }
                    if let ts = store.snapshot?.tailscale {
                        LabeledContent("Mac", value: ts.dnsName ?? ts.tailscaleIpv4 ?? "-")
                    }
                    LabeledContent("Clients connected", value: "\(store.snapshot?.connectedClients ?? 0)")
                }

                Section {
                    Button("Disconnect") { store.disconnect() }
                    Button("Forget server", role: .destructive) { store.disconnect(forget: true) }
                }
            }
            .navigationTitle("Settings")
            .sheet(isPresented: $showTemplateEditor) {
                SubagentTemplateSheet(store: store, existing: editingTemplate) { saved in
                    Task { await upsertTemplate(saved) }
                }
            }
        }
    }

    private func runReview() async {
        guard let client = store.client else { return }
        reviewing = true
        defer { reviewing = false }
        do {
            reviewData = try await client.reviewSubagents()
        } catch {
            store.lastError = error.localizedDescription
        }
    }

    private func upsertTemplate(_ template: SubagentTemplate) async {
        var current = store.workspace?.subagentTemplates ?? []
        if let idx = current.firstIndex(where: { $0.id == template.id }) {
            current[idx] = template
        } else {
            current.append(template)
        }
        await store.perform { try await $0.updateSettings(UpdateSettingsRequest(subagentTemplates: current)) }
    }

    private func removeTemplate(id: String) async {
        let updated = (store.workspace?.subagentTemplates ?? []).filter { $0.id != id }
        await store.perform { try await $0.updateSettings(UpdateSettingsRequest(subagentTemplates: updated)) }
    }

    private func applySuggestion(at index: Int) async {
        guard var review = reviewData, index < review.suggestions.count else { return }
        let suggestion = review.suggestions.remove(at: index)
        reviewData = review
        if suggestion.action.lowercased() == "remove" {
            await removeTemplate(id: suggestion.templateId)
        } else {
            await upsertTemplate(SubagentTemplate(
                id: suggestion.templateId,
                name: suggestion.name,
                purpose: suggestion.purpose,
                rolePrompt: suggestion.rolePrompt,
                defaultKind: suggestion.defaultKind,
                modelId: suggestion.suggestedModelId
            ))
        }
    }

    private var statusText: String {
        switch store.connection {
        case .live: "Live"
        case .connecting: "Connecting…"
        case .reconnecting(let why): "Reconnecting (\(why))"
        case .disconnected: "Disconnected"
        }
    }

    private func binding<V: Equatable>(_ current: V, _ make: @escaping (V) -> UpdateSettingsRequest) -> Binding<V> {
        Binding(
            get: { current },
            set: { newValue in
                guard newValue != current else { return }
                Task { await store.perform { try await $0.updateSettings(make(newValue)) } }
            }
        )
    }
}

private struct SubagentTemplateSheet: View {
    let store: RemoteStore
    let existing: SubagentTemplate?
    let onSave: (SubagentTemplate) -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var name = ""
    @State private var purpose = ""
    @State private var rolePrompt = ""
    @State private var kind: SubagentKind = .temporary
    @State private var modelId: String?

    var body: some View {
        NavigationStack {
            Form {
                TextField("Name (e.g. Comment Reviewer)", text: $name)
                TextField("Purpose (when orchestrator should pick it)", text: $purpose, axis: .vertical)
                    .lineLimit(2...4)
                Picker("Default kind", selection: $kind) {
                    Text("Temporary").tag(SubagentKind.temporary)
                    Text("Permanent").tag(SubagentKind.permanent)
                }
                Picker("Model", selection: $modelId) {
                    Text("Active model").tag(String?.none)
                    ForEach(store.snapshot?.models ?? []) { model in
                        Text(model.name).tag(Optional(model.id))
                    }
                }
                Section("Instructions") {
                    TextField("Optional worker instructions", text: $rolePrompt, axis: .vertical)
                        .lineLimit(3...6)
                }
            }
            .navigationTitle(existing == nil ? "New Subagent" : "Edit Subagent")
            .inlineTitle()
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Save") {
                        let trimmedName = name.trimmingCharacters(in: .whitespacesAndNewlines)
                        let slug = existing?.id ?? trimmedName
                            .lowercased()
                            .replacingOccurrences(of: " ", with: "-")
                        onSave(SubagentTemplate(
                            id: slug,
                            name: trimmedName,
                            purpose: purpose.trimmingCharacters(in: .whitespacesAndNewlines),
                            rolePrompt: rolePrompt.trimmingCharacters(in: .whitespacesAndNewlines),
                            defaultKind: kind,
                            modelId: modelId
                        ))
                        dismiss()
                    }
                    .disabled(name.trimmingCharacters(in: .whitespaces).isEmpty || purpose.trimmingCharacters(in: .whitespaces).isEmpty)
                }
            }
            .onAppear {
                if let existing {
                    name = existing.name
                    purpose = existing.purpose
                    rolePrompt = existing.rolePrompt
                    kind = existing.defaultKind
                    modelId = existing.modelId
                }
            }
        }
    }
}

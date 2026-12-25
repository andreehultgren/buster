import BusterKit
import SwiftUI

enum ChatRoute: Hashable {
    case project(String)
    case subagent(project: String, subagent: String)
    case new(repo: String)
}

struct ProjectsView: View {
    let store: RemoteStore
    @State private var path: [ChatRoute] = []
    @State private var showArchived = false

    var body: some View {
        NavigationStack(path: $path) {
            List {
                ForEach(store.repos) { repo in
                    let projects = (store.workspace?.projects ?? [])
                        .filter { ($0.repoId ?? "buster") == repo.id && (showArchived || !$0.isArchived) }
                    Section {
                        Button {
                            path.append(.new(repo: repo.id))
                        } label: {
                            Label("New chat", systemImage: "square.and.pencil")
                        }
                        ForEach(projects.reversed()) { project in
                            NavigationLink(value: ChatRoute.project(project.id)) {
                                ProjectRow(project: project,
                                           isActiveOnMac: store.workspace?.activeProjectId == project.id)
                            }
                            .swipeActions(edge: .trailing) {
                                Button(role: .destructive) {
                                    Task { await store.perform { try await $0.deleteProject(project.id) } }
                                } label: { Label("Delete", systemImage: "trash") }
                                Button {
                                    Task { await store.perform { try await $0.setArchived(project.id, !project.isArchived) } }
                                } label: {
                                    Label(project.isArchived ? "Unarchive" : "Archive", systemImage: "archivebox")
                                }
                                .tint(.orange)
                            }
                        }
                    } header: {
                        Text(repo.name)
                    }
                }
            }
            .navigationTitle("Buster")
            .toolbar {
                ToolbarItem(placement: .trailing) {
                    Menu {
                        Toggle("Show archived", isOn: $showArchived)
                    } label: {
                        HStack(spacing: 6) {
                            ConnectionBadge(connection: store.connection)
                            Image(systemName: "line.3.horizontal.decrease.circle")
                        }
                    }
                }
            }
            .refreshable {
                await store.perform { try await $0.state() }
            }
            .navigationDestination(for: ChatRoute.self) { route in
                ChatView(store: store, route: route, path: $path)
            }
        }
    }
}

private struct ProjectRow: View {
    let project: Project
    let isActiveOnMac: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 6) {
                if project.isBlocked {
                    Circle().fill(.red).frame(width: 7, height: 7)
                } else if project.isRunning {
                    Circle().fill(.orange).frame(width: 7, height: 7)
                }
                Text(project.name).font(.body.weight(.medium)).lineLimit(1)
                Spacer(minLength: 4)
                if project.isBlocked {
                    Text("Blocked")
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(.red)
                        .padding(.horizontal, 6).padding(.vertical, 2)
                        .background(Color.red.opacity(0.14), in: Capsule())
                } else if project.isRunning {
                    let count = project.runningSubagents.count
                    Text(count > 0 ? "\(count) working" : "Working")
                        .font(.caption2.weight(.medium))
                        .foregroundStyle(.orange)
                        .padding(.horizontal, 6).padding(.vertical, 2)
                        .background(Color.orange.opacity(0.14), in: Capsule())
                } else if isActiveOnMac {
                    Image(systemName: "desktopcomputer").font(.caption).foregroundStyle(.secondary)
                }
            }
            if let blocker = project.blocker {
                Text(blocker.title)
                    .font(.caption)
                    .foregroundStyle(.red)
                    .lineLimit(1)
            } else if let last = project.messages?.last(where: { !$0.body.isEmpty }) {
                Text(last.body)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
            }
            HStack(spacing: 6) {
                Text("Step \(project.currentPhase.stepNumber)/6 · \(project.currentPhase.label)")
                if let subs = project.subagents, !subs.isEmpty {
                    Text("· \(subs.count) subagent\(subs.count == 1 ? "" : "s")")
                }
            }
            .font(.caption2)
            .foregroundStyle(.tertiary)
        }
        .padding(.vertical, 2)
    }
}

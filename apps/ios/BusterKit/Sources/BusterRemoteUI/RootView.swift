import BusterKit
import SwiftUI

public struct RootView: View {
    @State private var store = RemoteStore()
    @Environment(\.scenePhase) private var scenePhase
    @State private var autoTried = false

    public init() {}

    public var body: some View {
        Group {
            if store.client == nil {
                ConnectView(store: store, autoConnect: !autoTried)
                    .onAppear { autoTried = true }
            } else {
                MainTabs(store: store)
            }
        }
        .onChange(of: scenePhase) { _, phase in
            switch phase {
            case .active:
                if store.client == nil {
                    Task { await store.autoDiscoverAndConnect() }
                } else {
                    store.resume()
                }
            case .background: store.suspend()
            default: break
            }
        }
        .alert("Buster", isPresented: Binding(
            get: { store.lastError != nil && store.client != nil },
            set: { if !$0 { store.lastError = nil } }
        )) {
            Button("OK", role: .cancel) {}
        } message: {
            Text(store.lastError ?? "")
        }
    }
}

struct MainTabs: View {
    let store: RemoteStore

    private var blockedCount: Int {
        (store.workspace?.projects ?? []).filter { !$0.isArchived && $0.isBlocked }.count
    }

    var body: some View {
        TabView {
            ProjectsView(store: store)
                .tabItem { Label("Projects", systemImage: "bubble.left.and.bubble.right") }
                .badge(blockedCount)
            TicketsView(store: store)
                .tabItem { Label("Tickets", systemImage: "checklist") }
            PullRequestsView(store: store)
                .tabItem { Label("PRs", systemImage: "arrow.triangle.pull") }
            BrainView(store: store)
                .tabItem { Label("Brain", systemImage: "brain") }
            SettingsView(store: store)
                .tabItem { Label("Settings", systemImage: "gearshape") }
        }
    }
}

struct ConnectionBadge: View {
    let connection: RemoteStore.Connection

    var body: some View {
        switch connection {
        case .live:
            Image(systemName: "circle.fill").foregroundStyle(.green).font(.caption2)
                .accessibilityLabel("Live")
        case .connecting, .reconnecting:
            ProgressView().controlSize(.mini).accessibilityLabel("Reconnecting")
        case .disconnected:
            Image(systemName: "circle.fill").foregroundStyle(.red).font(.caption2)
                .accessibilityLabel("Disconnected")
        }
    }
}

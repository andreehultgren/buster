import BusterKit
import SwiftUI

struct ConnectView: View {
    let store: RemoteStore
    var autoConnect: Bool

    @State private var server = ""
    @State private var busy = false
    @State private var searching = false
    @State private var error: String?

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    Button {
                        Task { await autoDiscover() }
                    } label: {
                        HStack {
                            Label(
                                searching ? "Finding your Mac on Tailscale…" : "Auto-connect over Tailscale",
                                systemImage: "dot.radiowaves.left.and.right"
                            )
                            Spacer()
                            if searching { ProgressView() }
                        }
                    }
                    .disabled(searching || busy)
                }

                Section {
                    TextField("my-mac.tailnet.ts.net", text: $server)
                        .urlField()
                        .onSubmit { Task { await connect() } }
                    Button {
                        Task { await connect() }
                    } label: {
                        HStack {
                            Text("Connect")
                            Spacer()
                            if busy { ProgressView() }
                        }
                    }
                    .disabled(server.trimmingCharacters(in: .whitespaces).isEmpty || busy || searching)
                } header: {
                    Text("Manual server")
                } footer: {
                    Text("Use the Mac's MagicDNS name or 100.x address. Plain hosts connect to http://host:7842. For a `tailscale serve` HTTPS URL, enter https://….")
                }

                if let error {
                    Section("Couldn't connect") {
                        Text(error).foregroundStyle(.red).font(.callout)
                    }
                }

                Section("Checklist") {
                    Label("Tailscale is on, on this iPhone and on the Mac", systemImage: "network")
                    Label("Both devices use the same Tailscale account", systemImage: "person.badge.key")
                    Label("busterd was started after Tailscale connected (so it binds the tailnet IP)", systemImage: "terminal")
                }
                .font(.callout)
                .foregroundStyle(.secondary)
            }
            .navigationTitle("Buster Remote")
        }
        .task {
            server = store.savedServer
            if server.isEmpty, let firstDefault = store.defaultServers.first {
                server = firstDefault
            }
            if autoConnect {
                await autoDiscover()
            }
        }
    }

    private func autoDiscover() async {
        searching = true
        error = nil
        defer { searching = false }
        let connected = await store.autoDiscoverAndConnect()
        if !connected {
            error = "Could not reach Buster on Tailscale. Make sure Tailscale is connected on both devices."
        }
    }

    private func connect() async {
        busy = true
        defer { busy = false }
        do {
            try await store.connect(to: server)
            error = nil
        } catch {
            self.error = error.localizedDescription
        }
    }
}

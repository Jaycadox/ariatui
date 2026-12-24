import SwiftUI

@main
struct AriaTUIApp: App {
    @StateObject private var store: DeviceStore
    @StateObject private var session: Session
    @Environment(\.scenePhase) private var phase

    init() {
        let store = DeviceStore()
        let session = Session(store: store)
        session.select(store.selected)
        _store = StateObject(wrappedValue: store)
        _session = StateObject(wrappedValue: session)
    }

    var body: some Scene {
        WindowGroup {
            RootView()
                .environmentObject(store)
                .environmentObject(session)
                .environmentObject(session.queue)
                .environmentObject(session.torrents)
                .environmentObject(session.speed)
                .environmentObject(session.history)
                .environmentObject(session.config)
                .environmentObject(session.starlink)
        }
        .onChange(of: phase) { phase in
            switch phase {
            case .active: session.resume()
            case .background: session.suspend()
            default: break
            }
        }
    }
}

struct RootView: View {
    enum Sheet: Identifiable {
        case add(String), torrent(URL), pair(PairingLink)

        var id: String {
            switch self {
            case .add(let text): return "add \(text)"
            case .torrent(let url): return "torrent \(url)"
            case .pair(let link): return "pair \(link.url)"
            }
        }
    }

    @EnvironmentObject private var store: DeviceStore
    @EnvironmentObject private var session: Session
    @State private var sheet: Sheet?

    var body: some View {
        Group {
            if store.devices.isEmpty {
                WelcomeView()
            } else {
                TabView {
                    DownloadsView(add: { sheet = .add("") })
                        .tabItem { Label("Downloads", systemImage: "arrow.down.circle.fill") }
                    TorrentsTab(add: { sheet = .add("") })
                        .tabItem { Label("Torrents", systemImage: "point.3.connected.trianglepath.dotted") }
                    HistoryView()
                        .tabItem { Label("History", systemImage: "clock.fill") }
                    SpeedView()
                        .tabItem { Label("Speed", systemImage: "gauge") }
                    SettingsView()
                        .tabItem { Label("Settings", systemImage: "gearshape.fill") }
                }
            }
        }
        .tint(.primary)
        .overlay(alignment: .top) { ToastView(toast: $session.toast) }
        .sheet(item: $sheet) { sheet in
            Group {
                switch sheet {
                case .add(let text): AddSheet(text: text)
                case .torrent(let url): AddSheet(text: "", file: url)
                case .pair(let link): PairSheet(link: link, store: store)
                }
            }
            .tint(.primary)
        }
        .onOpenURL { url in
            if let link = PairingLink(url) {
                sheet = .pair(link)
            } else if url.scheme == "magnet" {
                sheet = .add(url.absoluteString)
            } else if url.isFileURL {
                sheet = .torrent(url)
            }
        }
    }
}

private struct AddSheet: View {
    @EnvironmentObject private var store: DeviceStore
    @EnvironmentObject private var session: Session
    @Environment(\.dismiss) private var dismiss
    @State private var model: AddModel?
    let text: String
    var file: URL?

    var body: some View {
        NavigationView {
            Group {
                if let model = model {
                    AddForm(model: model, devices: store.devices)
                        .onReceive(model.$sending) { sending in
                            guard case .sent(let name) = sending else { return }
                            UINotificationFeedbackGenerator().notificationOccurred(.success)
                            session.toast = Toast(text: "Added \(name)")
                            // Show the download where it went.
                            session.select(model.device)
                            dismiss()
                        }
                }
            }
            .navigationTitle("Add download")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
            }
        }
        .navigationViewStyle(.stack)
        .onAppear {
            guard model == nil else { return }
            let model = AddModel(text: text, device: session.device)
            if let file = file { model.open([file]) }
            self.model = model
        }
    }
}

private struct ToastView: View {
    @Binding var toast: Toast?

    var body: some View {
        ZStack {
            if let toast = toast {
                Label {
                    Text(toast.text).lineLimit(3)
                } icon: {
                    Image(systemName: toast.isError ? "exclamationmark.circle.fill" : "checkmark.circle.fill")
                        .foregroundColor(toast.isError ? .red : .flow)
                }
                .font(.subheadline.weight(.medium))
                .padding(.horizontal, 16)
                .padding(.vertical, 11)
                .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 22, style: .continuous))
                .shadow(color: .black.opacity(0.12), radius: 12, y: 4)
                .padding(.horizontal, 20)
                .padding(.top, 6)
                .onTapGesture { self.toast = nil }
                .transition(.move(edge: .top).combined(with: .opacity))
                .task(id: toast.id) {
                    UIAccessibility.post(notification: .announcement, argument: toast.text)
                    try? await Task.sleep(nanoseconds: toast.isError ? 4_500_000_000 : 2_200_000_000)
                    if !Task.isCancelled { self.toast = nil }
                }
            }
        }
        .animation(.spring(response: 0.35, dampingFraction: 0.85), value: toast)
    }
}

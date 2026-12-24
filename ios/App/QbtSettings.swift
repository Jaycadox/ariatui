import SwiftUI

/// Shown on the Torrents tab until there is a qBittorrent to show.
struct ConnectView: View {
    @EnvironmentObject private var session: Session
    @EnvironmentObject private var config: ConfigModel

    var body: some View {
        Form {
            Section {
                VStack(alignment: .leading, spacing: 8) {
                    Image(systemName: icon).font(.title).foregroundColor(.secondary)
                    Text(title).font(.title3.weight(.semibold))
                    Text(detail).font(.subheadline).foregroundColor(.secondary)
                    if let error = config.qbt.error, config.qbt.link != .searching { Notice(text: error, tint: .orange).padding(.top, 4) }
                }
                .padding(.vertical, 8)
            }
            if config.qbt.link == .off {
                Button("Use qBittorrent") { Task { await session.update(["qbittorrent": ["enabled": true]]) } }
            } else {
                ConnectFields()
            }
        }
    }

    private var icon: String {
        switch config.qbt.link {
        case .needsLogin: return "lock"
        case .offline: return "wifi.slash"
        default: return "point.3.connected.trianglepath.dotted"
        }
    }

    private var title: String {
        switch config.qbt.link {
        case .needsLogin: return "qBittorrent needs a login"
        case .offline: return "qBittorrent isn't answering"
        case .off: return "qBittorrent is turned off"
        default: return "No qBittorrent here yet"
        }
    }

    private var detail: String {
        let device = session.device?.name ?? "this device"
        switch config.qbt.link {
        case .needsLogin: return "\(device) found it. Sign in once and it stays connected."
        case .offline: return "New torrents wait until it's back, so nothing downloads outside its VPN."
        case .off: return "Turn it on to manage its torrents from here."
        default: return "\(device) looks for it by itself. If yours runs somewhere else, type its address."
        }
    }
}

/// Where qBittorrent is and how to sign in.
struct ConnectFields: View {
    var done: () -> Void = {}
    @EnvironmentObject private var session: Session
    @EnvironmentObject private var config: ConfigModel
    @State private var url = ""
    @State private var username = "admin"
    @State private var password = ""
    @State private var usesKey = false
    @State private var error: String?
    @State private var busy = false

    var body: some View {
        Section {
            TextField("Address, blank to find it", text: $url).verbatimInput().keyboardType(.URL)
            Picker("Sign in with", selection: $usesKey) {
                Text("Password").tag(false)
                Text("API key").tag(true)
            }
            .pickerStyle(.segmented)
            if !usesKey { TextField("Name", text: $username).verbatimInput().textContentType(.username) }
            SecureField(usesKey ? "API key" : "Password", text: $password).textContentType(.password)
        } footer: {
            FieldFooter(text: "Kept on \(session.device?.name ?? "the device"), not on this phone. Leave it empty if qBittorrent doesn't ask.", error: error)
        }
        Section {
            Button { Task { await connect() } } label: {
                HStack {
                    Text("Connect").fontWeight(.semibold)
                    Spacer()
                    if busy { ProgressView() }
                }
            }
            .disabled(busy)
        }
        .onAppear { if config.qbt.customURL { url = config.qbt.url } }
    }

    private func connect() async {
        busy = true
        defer { busy = false }
        error = nil
        var login: [String: Any] = ["url": url]
        if usesKey {
            login["api_key"] = password
        } else if !password.isEmpty {
            login["username"] = username
            login["password"] = password
        }
        do {
            try await session.api?.request("connect_qbittorrent", login)
            password = ""
            session.toast = Toast(text: "Connected to qBittorrent")
            done()
        } catch {
            self.error = error.localizedDescription
        }
    }
}

/// How AriaTUI and qBittorrent work together, and qBittorrent's own settings.
struct QbtSettingsSheet: View {
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationView {
            QbtSettingsView()
                .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
        }
        .navigationViewStyle(.stack)
    }
}

struct QbtSettingsView: View {
    @EnvironmentObject private var session: Session
    @EnvironmentObject private var config: ConfigModel
    @State private var groups: [PreferenceGroup]?
    @State private var search = ""

    var body: some View {
        let qbt = config.qbt
        List {
            if search.isEmpty {
                Section {
                    Toggle("Use qBittorrent", isOn: setting("enabled", qbt.link != .off)).tint(.flow)
                    MenuRow(selection: Binding(get: { qbt.torrentsTo }, set: { to in Task { await session.update(["qbittorrent": ["torrents_to": to]]) } })) {
                        Text("qBittorrent").tag("automatic")
                        Text("Built in").tag("built_in")
                    } title: { Text("New torrents") }
                    NavigationLink("Connection") { ConnectionPage() }
                } footer: {
                    Text(qbt.torrentsTo == "automatic"
                        ? "If qBittorrent stops answering, new torrents wait rather than download outside its VPN."
                        : "The built-in engine doesn't use qBittorrent's VPN.")
                }
                Section {
                    Toggle("Share the speed limit", isOn: setting("sync_speed", qbt.speed.sync)).tint(.flow).disabled(!qbt.isLocal)
                    if qbt.link == .connected {
                        Toggle("Alternative limits", isOn: Binding(
                            get: { qbt.stats.alternative }, set: { on in session.run("alternative_limits", ["enabled": on]) }
                        )).tint(.flow)
                    }
                } footer: {
                    Text(qbt.isLocal
                        ? "AriaTUI's limit and schedule cover qBittorrent too. While both download they split it. Uploads are never touched."
                        : "Sharing only makes sense for a qBittorrent on the same machine.")
                }
            }
            if qbt.link == .connected { preferences }
        }
        .listStyle(.insetGrouped)
        .searchable(text: $search, prompt: "Find a setting")
        .navigationTitle("qBittorrent")
        .navigationBarTitleDisplayMode(.inline)
        .task(id: qbt.link) { if qbt.link == .connected { await load() } }
    }

    @ViewBuilder private var preferences: some View {
        if let groups = groups {
            if search.isEmpty {
                Section {
                    ForEach(groups) { group in
                        NavigationLink(group.title) {
                            List { ForEach(fields(group.title)) { PreferenceRow(field: $0, save: save) } }
                                .navigationTitle(group.title).navigationBarTitleDisplayMode(.inline)
                        }
                    }
                } footer: { Text("Version \(config.qbt.version)") }
            } else {
                Section {
                    ForEach(groups.flatMap(\.fields).filter { $0.label.localizedCaseInsensitiveContains(search) || ($0.help ?? "").localizedCaseInsensitiveContains(search) }) {
                        PreferenceRow(field: $0, save: save)
                    }
                }
            }
        } else {
            Section { ProgressView() }
        }
    }

    private func fields(_ title: String) -> [Preference] { groups?.first { $0.title == title }?.fields ?? [] }

    private func setting(_ key: String, _ value: Bool) -> Binding<Bool> {
        Binding(get: { value }, set: { on in Task { await session.update(["qbittorrent": [key: on]]) } })
    }

    private func load() async {
        if let groups: [PreferenceGroup] = try? await session.api?.ask("torrent_preferences") { self.groups = groups }
    }

    private func save(_ key: String, _ value: Any) async {
        await session.perform("set_torrent_preferences", ["values": [key: value]])
        await load()
    }
}

private struct ConnectionPage: View {
    @EnvironmentObject private var session: Session
    @EnvironmentObject private var config: ConfigModel
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        Form {
            ConnectFields { dismiss() }
            Section {
                Button("Forget address and login", role: .destructive) { session.run("forget_qbittorrent", done: "Forgotten") }
            }
        }
        .navigationTitle("Connection")
        .navigationBarTitleDisplayMode(.inline)
    }
}

/// One setting, drawn from its description.
private struct PreferenceRow: View {
    let field: Preference
    let save: (String, Any) async -> Void
    @State private var text = ""
    @FocusState private var focused: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            control.disabled(field.locked != nil)
            if let note = field.locked ?? field.help, !note.isEmpty { Text(note).font(.footnote).foregroundColor(.secondary) }
        }
        .padding(.vertical, 2)
        .onAppear { text = shown }
        .onChange(of: field.value) { _ in text = shown }
        .onChange(of: focused) { if !$0 { commit() } }
    }

    @ViewBuilder private var control: some View {
        switch field.kind {
        case "switch":
            Toggle(field.label, isOn: Binding(get: { field.value == .flag(true) }, set: { send($0) })).tint(.flow)
        case "choice":
            MenuRow(selection: Binding(get: { field.value }, set: { send($0.json) })) {
                ForEach(field.options ?? [], id: \.value) { Text($0.label).tag($0.value) }
            } title: { Text(field.label) }
        case "speed":
            LimitRow(title: field.label, limit: Binding(get: { number.flatMap { $0 > 0 ? Int64($0) : nil } }, set: { send($0.json) }))
        case "text":
            VStack(alignment: .leading, spacing: 4) {
                Text(field.label)
                TextField("Empty", text: $text).verbatimInput().focused($focused).foregroundColor(.secondary)
            }
        default:
            HStack {
                Text(field.label)
                TextField(field.unlimited == nil ? "" : "No limit", text: $text)
                    .keyboardType(field.kind == "decimal" ? .decimalPad : .numberPad)
                    .multilineTextAlignment(.trailing).focused($focused).foregroundColor(.secondary).monospacedDigit()
                if let unit = field.unit, !unit.isEmpty { Text(unit).foregroundColor(.secondary) }
            }
        }
    }

    private var number: Double? {
        if case .number(let number) = field.value { return number }
        return nil
    }

    private var shown: String {
        switch field.value {
        case .text(let text): return text
        case .number(let number): return number == field.unlimited ? "" : String(format: "%.15g", number)
        default: return ""
        }
    }

    private func commit() {
        guard text != shown else { return }
        if field.kind == "text" { return send(text) }
        if let number = Double(text.replacingOccurrences(of: ",", with: ".")) {
            send(Preference.Value.number(number).json)
        } else if text.isEmpty, let unlimited = field.unlimited {
            send(Preference.Value.number(unlimited).json)
        } else {
            text = shown
        }
    }

    private func send(_ value: Any) { Task { await save(field.key, value) } }
}

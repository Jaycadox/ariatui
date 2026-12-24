import SwiftUI

struct SettingsView: View {
    @EnvironmentObject private var store: DeviceStore
    @EnvironmentObject private var session: Session
    @EnvironmentObject private var config: ConfigModel
    @EnvironmentObject private var model: QueueModel
    @EnvironmentObject private var star: StarlinkModel

    var body: some View {
        NavigationView {
            List {
                Section {
                    NavigationLink { DevicesView() } label: {
                        row("Devices", "desktopcomputer", "\(store.devices.count)")
                    }
                    Toggle(isOn: $store.quickSend) { Label("Share without asking", systemImage: "square.and.arrow.up") }
                        .tint(.flow)
                } footer: {
                    Text("Links you share go straight to \(session.device?.name ?? "the selected device") instead of opening the form.")
                }
                if session.hasState { deviceSettings }
            }
            .listStyle(.insetGrouped)
            .deviceTitle("Settings")
        }
        .navigationViewStyle(.stack)
    }

    private var deviceSettings: some View {
        Group {
            Section(session.device?.name ?? "") {
                Stepper(value: Binding(
                    get: { model.queue.slots },
                    set: { slots in Task { await session.update(["queue_slots": slots]) } }
                ), in: 1...16) {
                    Label { Text("Download \(model.queue.slots) at once").monospacedDigit() } icon: { Image(systemName: "square.stack.3d.down.right") }
                }
                MenuRow(selection: Binding(
                    get: { config.scheduler.cancelBehavior },
                    set: { value in Task { await session.update(["remembered_cancel_behavior": value.rawValue]) } }
                )) {
                    Text("Ask").tag(Scheduler.CancelBehavior.ask)
                    Text("Keep").tag(Scheduler.CancelBehavior.keep)
                    Text("Delete").tag(Scheduler.CancelBehavior.delete)
                } title: { Label("Cancelled files", systemImage: "trash") }
                NavigationLink { FoldersView(routing: config.routing) } label: {
                    row("Folders", "folder", ruleCount)
                }
                NavigationLink { TorrentsView(torrents: config.torrents) } label: {
                    row("Built-in torrents", "point.3.connected.trianglepath.dotted", config.torrents.mode == .off ? "" : "Streaming")
                }
                NavigationLink { QbtSettingsView() } label: { row("qBittorrent", "shippingbox", qbtText) }
                NavigationLink { StarlinkView() } label: { row("Starlink", "antenna.radiowaves.left.and.right", star.status?.present == true ? star.status?.summary ?? "" : "Not found") }
                NavigationLink { WebhookView(webhook: config.webhook) } label: {
                    row("Discord alerts", "bell", config.webhook.url.isEmpty ? "Off" : "On")
                }
                NavigationLink { AccessView(access: config.access) } label: { row("Access", "lock.shield", "") }
                NavigationLink { StatusView() } label: {
                    row("Status", "waveform.path.ecg", isHealthy ? "Healthy" : "Needs attention")
                }
            }
        }
    }

    private var ruleCount: String {
        let count = config.routing.rules.count
        return count == 0 ? "" : count == 1 ? "1 rule" : "\(count) rules"
    }

    private var qbtText: String {
        switch config.qbt.link {
        case .connected: return "Connected"
        case .needsLogin: return "Needs a login"
        case .offline: return "Not answering"
        case .off: return "Off"
        case .searching: return "Not found"
        }
    }

    private var isHealthy: Bool { config.engine.lifecycle == "ready" && config.warnings.isEmpty }

    private func row(_ title: String, _ icon: String, _ value: String) -> some View {
        HStack {
            Label(title, systemImage: icon)
            Spacer()
            Text(value).foregroundColor(.secondary).monospacedDigit()
        }
    }
}

/// Saves a draft and leaves the screen, or stays with the daemon's complaint
/// in a toast.
private struct SaveButton: ToolbarContent {
    let isDirty: Bool
    let save: () async -> Bool
    @State private var busy = false
    @Environment(\.dismiss) private var dismiss

    var body: some ToolbarContent {
        ToolbarItem(placement: .confirmationAction) {
            Button("Save") {
                busy = true
                Task {
                    if await save() { dismiss() }
                    busy = false
                }
            }
            .disabled(!isDirty || busy)
        }
    }
}

// MARK: - Folders

struct FoldersView: View {
    private struct Draft: Equatable, Identifiable {
        let id = UUID()
        var rule: Rule

        static func == (left: Draft, right: Draft) -> Bool { left.rule == right.rule }
    }

    let routing: Routing
    @EnvironmentObject private var session: Session
    @State private var folder: String
    @State private var rules: [Draft]
    @State private var sample = ""
    @State private var preview: RulesPreview?

    init(routing: Routing) {
        self.routing = routing
        _folder = State(initialValue: routing.defaultFolder)
        _rules = State(initialValue: routing.rules.map { Draft(rule: $0) })
    }

    var body: some View {
        List {
            Section {
                TextField("~/Downloads", text: $folder).verbatimInput()
            } header: {
                Text("Default folder")
            } footer: {
                FieldFooter(text: preview?.fallback.text, error: preview?.fallback.error)
            }
            Section {
                ForEach($rules) { $draft in
                    let index = rules.firstIndex { $0.id == draft.id } ?? 0
                    VStack(alignment: .leading, spacing: 8) {
                        HStack {
                            Image(systemName: "doc.text.magnifyingglass").foregroundColor(.secondary).frame(width: 22)
                            TextField(#"Pattern, like \.(mkv|mp4)$"#, text: $draft.rule.pattern)
                                .font(.system(.subheadline, design: .monospaced))
                            if preview?.samples.first?.rule == index {
                                Image(systemName: "checkmark.circle.fill").foregroundColor(.flow).accessibilityLabel("Matches the test")
                            }
                        }
                        HStack {
                            Image(systemName: "folder").foregroundColor(.secondary).frame(width: 22)
                            TextField("Folder", text: $draft.rule.directory).font(.subheadline)
                        }
                        if let error = error(index) { Text(error).font(.footnote).foregroundColor(.red) }
                    }
                    .verbatimInput()
                    .padding(.vertical, 4)
                }
                .onDelete { rules.remove(atOffsets: $0) }
                .onMove { rules.move(fromOffsets: $0, toOffset: $1) }
                Button { rules.append(Draft(rule: Rule(pattern: "", directory: folder))) } label: {
                    Label("Add rule", systemImage: "plus")
                }
            } header: {
                HStack {
                    Text("Rules")
                    Spacer()
                    if rules.count > 1 { EditButton().font(.footnote).textCase(nil) }
                }
            } footer: {
                Text("A file goes to the folder of the first pattern that matches its name. Patterns are regular expressions.")
            }
            Section("Test a file name") {
                TextField("Show.S01E02.mkv", text: $sample).verbatimInput()
                if let destination = preview?.samples.first?.destination {
                    Label(destination, systemImage: "arrow.turn.down.right").font(.subheadline).foregroundColor(.secondary)
                }
            }
        }
        .navigationTitle("Folders")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            SaveButton(isDirty: isDirty && isValid) {
                await session.update(["routing": ["default_download_dir": folder, "rules": json]], done: "Folders saved")
            }
        }
        .task(id: [folder, sample] + rules.flatMap { [$0.rule.pattern, $0.rule.directory] }) {
            guard (try? await Task.sleep(nanoseconds: 200_000_000)) != nil, let api = session.api,
                  let reply: RulesPreview = try? await api.preview("rules", [
                      "default_download_dir": folder, "rules": json, "samples": [sample],
                  ]), !Task.isCancelled else { return }
            preview = reply
        }
    }

    private var json: [[String: String]] {
        rules.map { ["pattern": $0.rule.pattern, "directory": $0.rule.directory] }
    }

    private var isDirty: Bool { folder != routing.defaultFolder || rules.map(\.rule) != routing.rules }
    private var isValid: Bool { preview?.fallback.error == nil && preview?.ruleErrors.contains { $0 != nil } != true }

    private func error(_ index: Int) -> String? {
        // A rule just added isn't wrong yet.
        guard let errors = preview?.ruleErrors, errors.indices.contains(index), rules.indices.contains(index),
              !rules[index].rule.pattern.isEmpty else { return nil }
        return errors[index]
    }

}

// MARK: - Torrents

struct TorrentsView: View {
    let torrents: Torrents
    @EnvironmentObject private var session: Session
    @State private var mode: Torrents.Mode
    @State private var head: String
    @State private var tail: String

    init(torrents: Torrents) {
        self.torrents = torrents
        _mode = State(initialValue: torrents.mode)
        _head = State(initialValue: String(torrents.headMiB))
        _tail = State(initialValue: String(torrents.tailMiB))
    }

    var body: some View {
        List {
            Section {
                Picker("Download order", selection: $mode) {
                    Text("Fastest first").tag(Torrents.Mode.off)
                    Text("Start to end").tag(Torrents.Mode.start)
                    Text("Start and end first").tag(Torrents.Mode.startAndEnd)
                }
                .pickerStyle(.inline)
                .labelsHidden()
            } header: {
                Text("Download order")
            } footer: {
                Text(explanation)
            }
            if mode != .off {
                Section {
                    size("Read ahead", $head)
                    if mode == .startAndEnd { size("From the end", $tail) }
                } footer: {
                    FieldFooter(text: nil, error: isValid ? nil : "Sizes go from 1 to 8192 MB.")
                }
            }
        }
        .navigationTitle("Built-in torrents")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            SaveButton(isDirty: isDirty && isValid) {
                await session.update(["torrent_streaming": [
                    "mode": mode.rawValue, "head_size_mib": Int(head) ?? 0, "tail_size_mib": Int(tail) ?? 0,
                ]], done: "Torrent settings saved")
            }
        }
    }

    private var explanation: String {
        switch mode {
        case .off: return "New torrents take whichever pieces arrive soonest."
        case .start: return "New torrents download in order, so video can start playing early."
        case .startAndEnd: return "In order, with the end of each file early too. Many players read it first."
        }
    }

    private func size(_ title: String, _ value: Binding<String>) -> some View {
        HStack {
            Text(title)
            TextField("MB", text: value).keyboardType(.numberPad).multilineTextAlignment(.trailing)
            Text("MB").foregroundColor(.secondary)
        }
    }

    private var isValid: Bool { [head, tail].allSatisfy { Int($0).map { (1...8192).contains($0) } == true } }
    private var isDirty: Bool {
        mode != torrents.mode || head != String(torrents.headMiB) || tail != String(torrents.tailMiB)
    }
}

// MARK: - Discord

struct WebhookView: View {
    let webhook: Webhook
    @EnvironmentObject private var session: Session
    @State private var url: String
    @State private var ping: Webhook.Ping
    @State private var pingID: String

    init(webhook: Webhook) {
        self.webhook = webhook
        _url = State(initialValue: webhook.url)
        _ping = State(initialValue: webhook.ping)
        _pingID = State(initialValue: webhook.pingID ?? "")
    }

    var body: some View {
        List {
            Section {
                TextField("https://discord.com/api/webhooks/…", text: $url).verbatimInput().keyboardType(.URL)
            } header: {
                Text("Webhook link")
            } footer: {
                Text("Get a Discord message when downloads finish or fail. Leave empty to turn it off.")
            }
            Section {
                MenuRow(selection: $ping) {
                    Text("Nobody").tag(Webhook.Ping.none)
                    Text("Everyone").tag(Webhook.Ping.everyone)
                    Text("A user or role").tag(Webhook.Ping.specific)
                } title: { Text("Mention") }
                if ping == .specific { TextField("User or role ID", text: $pingID).keyboardType(.numberPad) }
            }
            Section {
                Button("Send a test") { session.run("test_webhook", done: "Test sent") }
                    .disabled(webhook.url.isEmpty || isDirty)
            }
        }
        .navigationTitle("Discord alerts")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            SaveButton(isDirty: isDirty) {
                await session.update(["webhook": [
                    "discord_webhook_url": url.trimmingCharacters(in: .whitespaces), "ping_mode": ping.rawValue,
                    "ping_id": ping == .specific ? pingID as Any : NSNull(),
                ]], done: "Alerts saved")
            }
        }
    }

    private var isDirty: Bool { url != webhook.url || ping != webhook.ping || pingID != (webhook.pingID ?? "") }
}

// MARK: - Access

struct AccessView: View {
    let access: Access
    @EnvironmentObject private var session: Session
    @EnvironmentObject private var config: ConfigModel
    @State private var tailnet: Bool
    @State private var networks: [String]
    @State private var hosts: [String]
    @State private var bind: String
    @State private var port: String
    @State private var newNetwork = ""
    @State private var newHost = ""
    @State private var confirms: Confirmation?

    private enum Confirmation { case turnOff, lockOut }

    init(access: Access) {
        self.access = access
        _tailnet = State(initialValue: access.allowTailnet)
        _networks = State(initialValue: access.trustedNetworks)
        _hosts = State(initialValue: access.allowedHosts)
        _bind = State(initialValue: access.bindAddress)
        _port = State(initialValue: String(access.port))
    }

    var body: some View {
        List {
            if let error = access.error { Section { Notice(text: error) } }
            Section {
                Toggle("Devices on your tailnet", isOn: $tailnet).tint(.flow)
            } header: {
                Text("Who gets in")
            } footer: {
                Text(access.tailscale.running
                    ? "Tailscale is running\(access.tailscale.name.map { " as \($0)" } ?? "")."
                    : "Tailscale isn't running there.")
            }
            Section {
                values($networks)
                adder("192.168.1.0/24", $newNetwork) { networks.append($0) }
            } header: {
                Text("Trusted networks")
            } footer: {
                FieldFooter(text: "Every device on these networks can control AriaTUI.")
            }
            Section {
                values($hosts)
                adder("downloads.example.com", $newHost) { hosts.append($0) }
            } header: {
                Text("Extra host names")
            } footer: {
                Text("Only needed behind a reverse proxy with its own name.")
            }
            Section("Listener") {
                field("Address", $bind, .numbersAndPunctuation)
                field("Port", $port, .numberPad)
                Button("Turn off remote access", role: .destructive) { confirms = .turnOff }
            }
            recent
        }
        .navigationTitle("Access")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            SaveButton(isDirty: isDirty && Int(port).map { (1...65535).contains($0) } == true) {
                if risksLockout {
                    confirms = .lockOut
                    return false
                }
                return await save()
            }
        }
        .confirmationDialog(
            confirms == .turnOff ? "Turn off remote access?" : "This may disconnect this phone",
            isPresented: Binding(get: { confirms != nil }, set: { if !$0 { confirms = nil } }),
            titleVisibility: .visible,
            presenting: confirms
        ) { confirmation in
            switch confirmation {
            case .turnOff:
                Button("Turn off", role: .destructive) { session.run("update_settings", ["web_ui": ["enabled": false]]) }
            case .lockOut:
                Button("Save anyway", role: .destructive) { Task { await save() } }
            }
        } message: { confirmation in
            Text(confirmation == .turnOff
                ? "This phone and the web UI stop working until you turn it back on from that machine."
                : "The new settings may not let this phone back in. You can undo them on that machine.")
        }
    }

    private var recent: some View {
        Section("Recent devices") {
            ForEach(config.access.recentClients) { client in
                HStack {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(client.device ?? "Unnamed device")
                        Text([client.via, client.user].compactMap { $0 }.joined(separator: " · "))
                            .font(.footnote).foregroundColor(.secondary).lineLimit(1)
                    }
                    Spacer()
                    Text(client.ip == config.client?.ip ? "This phone" : Format.ago(client.lastSeen))
                        .font(.footnote).foregroundColor(.secondary)
                }
            }
        }
    }

    private func values(_ list: Binding<[String]>) -> some View {
        ForEach(list.wrappedValue, id: \.self) { Text($0) }.onDelete { list.wrappedValue.remove(atOffsets: $0) }
    }

    private func adder(_ placeholder: String, _ text: Binding<String>, add: @escaping (String) -> Void) -> some View {
        let value = text.wrappedValue.trimmingCharacters(in: .whitespaces)
        let submit = {
            guard !value.isEmpty, !(networks + hosts).contains(value) else { return }
            add(value)
            text.wrappedValue = ""
        }
        return HStack {
            TextField(placeholder, text: text).verbatimInput().onSubmit(submit)
            Button("Add", action: submit).buttonStyle(.borderless).disabled(value.isEmpty)
        }
    }

    private func field(_ title: String, _ value: Binding<String>, _ keyboard: UIKeyboardType) -> some View {
        HStack {
            Text(title)
            TextField(title, text: value).keyboardType(keyboard).verbatimInput().multilineTextAlignment(.trailing)
        }
    }

    private var isDirty: Bool {
        tailnet != access.allowTailnet || networks != access.trustedNetworks || hosts != access.allowedHosts || movesListener
    }

    private var movesListener: Bool { bind != access.bindAddress || port != String(access.port) }

    /// Whether saving takes away what let this phone in.
    private var risksLockout: Bool {
        let kind = config.client?.kind
        return movesListener || (kind == "tailnet" && !tailnet)
            || (kind == "trusted" && !Set(access.trustedNetworks).isSubset(of: networks))
    }

    private func save() async -> Bool {
        var patch: [String: Any] = ["allow_tailnet": tailnet, "trusted_networks": networks, "allowed_hosts": hosts]
        // Sending these restarts the listener, so only when they change.
        if movesListener {
            patch["bind_address"] = bind.trimmingCharacters(in: .whitespaces)
            patch["port"] = Int(port) ?? access.port
        }
        return await session.update(["web_ui": patch], done: "Access saved")
    }
}

// MARK: - Status

private struct StatusView: View {
    @EnvironmentObject private var session: Session
    @EnvironmentObject private var config: ConfigModel

    var body: some View {
        List {
            if !config.warnings.isEmpty {
                Section("Recent problems") {
                    ForEach(Array(config.warnings.enumerated().reversed()), id: \.offset) {
                        Notice(text: $1, icon: "exclamationmark.triangle.fill", tint: .orange)
                    }
                }
            }
            Section("aria2") {
                Detail("State", config.engine.lifecycle.capitalized)
                Detail("Restarts", "\(config.engine.restarts)")
                if let error = config.engine.error {
                    // The daemon keeps this after recovering.
                    if config.engine.lifecycle == "ready" { Detail("Last error", error) } else { Notice(text: error) }
                }
            }
            Section("Connection") {
                if let device = session.device { Detail("Connected over", device.route) }
                if let client = config.client {
                    Detail("Let in as", client.via)
                    if let name = client.device { Detail("This phone", name) }
                }
            }
            Section("Daemon") {
                Detail("Process", "\(config.daemon.pid)")
                Detail("Build", config.daemon.build)
                Detail("Program", config.daemon.executable)
                Detail("Config", config.daemon.config)
            }
        }
        .navigationTitle("Status")
        .navigationBarTitleDisplayMode(.inline)
    }
}

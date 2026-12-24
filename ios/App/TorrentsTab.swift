import SwiftUI

extension Torrent {
    var tint: Color {
        switch state {
        case .downloading, .metadata: return .flow
        case .seeding: return .blue
        case .stalled, .queued: return .orange
        case .error, .missingFiles: return .red
        default: return .secondary
        }
    }

    var stateText: String {
        switch state {
        case .downloading: return "Downloading"
        case .metadata: return "Finding files"
        case .stalled: return "Stalled"
        case .queued, .queuedSeed: return "Queued"
        case .stopped: return "Stopped"
        case .seeding: return "Seeding"
        case .idle: return "Idle"
        case .done: return "Done"
        case .checking: return "Checking"
        case .moving: return "Moving"
        case .error: return "Error"
        case .missingFiles: return "Files missing"
        case .unknown: return "Unknown"
        }
    }
}

/// Every torrent in the device's qBittorrent.
struct TorrentsTab: View {
    enum Filter: String, CaseIterable {
        case all = "All", downloading = "Downloading", seeding = "Seeding", stopped = "Stopped", active = "Active", problems = "Problems"

        func includes(_ torrent: Torrent) -> Bool {
            switch self {
            case .all: return true
            case .downloading: return torrent.isDownloading
            case .seeding: return torrent.isSeeding
            case .stopped: return torrent.isStopped
            case .active: return torrent.isMoving
            case .problems: return torrent.hasProblem
            }
        }
    }

    enum Sort: String, CaseIterable {
        case activity = "Activity", newest = "Newest", name = "Name", size = "Size", ratio = "Ratio"
    }

    let add: () -> Void

    @EnvironmentObject private var session: Session
    @EnvironmentObject private var model: TorrentModel
    @EnvironmentObject private var config: ConfigModel
    @AppStorage("torrents.filter") private var filter = Filter.all
    @AppStorage("torrents.sort") private var sort = Sort.activity
    @State private var label = ""
    @State private var search = ""
    @State private var editMode = EditMode.inactive
    @State private var chosen: Set<String> = []
    @State private var removing: [Torrent] = []
    @State private var labelling: [Torrent] = []
    @State private var showsSettings = false

    var body: some View {
        NavigationView {
            Group {
                if session.hasState, config.qbt.link != .connected {
                    ConnectView()
                } else {
                    list
                }
            }
            .deviceTitle("Torrents")
            .toolbar {
                ToolbarItemGroup(placement: .navigationBarTrailing) {
                    if editMode == .active {
                        Button("Done") { withAnimation { editMode = .inactive } }
                    } else if config.qbt.link == .connected {
                        menu
                        Button(action: add) { Image(systemName: "plus") }.accessibilityLabel("Add torrent")
                    }
                }
            }
            .sheet(isPresented: $showsSettings) { QbtSettingsSheet().tint(.primary) }
        }
        .navigationViewStyle(.stack)
    }

    private var list: some View {
        List(selection: $chosen) {
            if session.hasState {
                Section { QbtHeader() }
                filters
                Section {
                    ForEach(visible) { torrent in
                        NavigationLink { TorrentDetailView(hash: torrent.hash, name: torrent.name) } label: {
                            TorrentRow(torrent: torrent) { session.toggle(torrent) }
                        }
                        .swipeActions(edge: .trailing) {
                            Button { removing = [torrent] } label: { Label("Remove", systemImage: "trash") }.tint(.red)
                            Button { labelling = [torrent] } label: { Label("Labels", systemImage: "tag") }.tint(.indigo)
                        }
                        .swipeActions(edge: .leading, allowsFullSwipe: true) {
                            Button { session.toggle(torrent) } label: {
                                torrent.isStopped ? Label("Start", systemImage: "play.fill") : Label("Stop", systemImage: "pause.fill")
                            }
                            .tint(torrent.isStopped ? .green : .orange)
                        }
                        .contextMenu {
                            TorrentActions(torrent: torrent)
                            Button { labelling = [torrent] } label: { Label("Category and tags…", systemImage: "tag") }
                            Button(role: .destructive) { removing = [torrent] } label: { Label("Remove…", systemImage: "trash") }
                        }
                    }
                }
            }
        }
        .listStyle(.insetGrouped)
        .searchable(text: $search, prompt: "Name, tag or tracker")
        .refreshable { await session.refresh() }
        .environment(\.editMode, $editMode)
        .onChange(of: editMode) { if $0 == .inactive { chosen = [] } }
        .overlay { if let placeholder = placeholder { placeholder } }
        .safeAreaInset(edge: .bottom) { if editMode == .active { bulkBar } }
        .removeTorrents($removing) { editMode = .inactive }
        .sheet(isPresented: Binding(get: { !labelling.isEmpty }, set: { if !$0 { labelling = [] } })) {
            LabelsSheet(torrents: labelling).tint(.primary)
        }
    }

    private var visible: [Torrent] {
        let needle = search.trimmingCharacters(in: .whitespaces)
        let torrents = model.items.filter {
            filter.includes($0) && hasLabel($0) && (needle.isEmpty || $0.matches(needle))
        }
        switch sort {
        // The list arrives newest first.
        case .newest: return torrents
        case .activity: return torrents.filter(\.isMoving) + torrents.filter { !$0.isMoving && $0.isDownloading }
            + torrents.filter { !$0.isMoving && !$0.isDownloading }
        case .name: return torrents.sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
        case .size: return torrents.sorted { $0.total > $1.total }
        case .ratio: return torrents.sorted { $0.ratio > $1.ratio }
        }
    }

    private func hasLabel(_ torrent: Torrent) -> Bool {
        label.isEmpty || (label.hasPrefix("#") ? torrent.tags.contains(String(label.dropFirst())) : torrent.category == label)
    }

    private var filters: some View {
        Section {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(Filter.allCases, id: \.self) { each in
                        let count = model.items.filter { each.includes($0) && hasLabel($0) }.count
                        if each != .problems || count > 0 || filter == .problems { chip(each, count) }
                    }
                }
            }
            .listRowInsets(EdgeInsets())
            .listRowBackground(Color.clear)
        }
    }

    private func chip(_ each: Filter, _ count: Int) -> some View {
        let isOn = filter == each
        return Button { filter = each } label: {
            HStack(spacing: 6) {
                Text(each.rawValue).fontWeight(.semibold)
                Text("\(count)").monospacedDigit().opacity(0.6)
            }
            .font(.footnote)
            .foregroundColor(isOn ? Color(.systemBackground) : .primary)
            .padding(.horizontal, 13)
            .frame(minHeight: 34)
            .background(isOn ? Color(.label) : .card, in: Capsule())
        }
        .buttonStyle(.borderless)
        .accessibilityAddTraits(isOn ? .isSelected : [])
    }

    private var menu: some View {
        Menu {
            Section {
                Button { withAnimation { editMode = .active } } label: { Label("Select", systemImage: "checkmark.circle") }
                Picker(selection: $sort) {
                    ForEach(Sort.allCases, id: \.self) { Text($0.rawValue).tag($0) }
                } label: { Label("Sort by", systemImage: "arrow.up.arrow.down") }
                .pickerStyle(.menu)
                if !config.qbt.categories.isEmpty || !config.qbt.tags.isEmpty {
                    Picker(selection: $label) {
                        Text("Any").tag("")
                        ForEach(config.qbt.categories, id: \.name) { Text($0.name).tag($0.name) }
                        ForEach(config.qbt.tags, id: \.self) { Text("#\($0)").tag("#\($0)") }
                    } label: { Label("Category or tag", systemImage: "tag") }
                    .pickerStyle(.menu)
                }
            }
            Section {
                Button { session.torrents(["all"], "start", done: "Started everything") } label: { Label("Start all", systemImage: "play") }
                Button { session.torrents(["all"], "stop", done: "Stopped everything") } label: { Label("Stop all", systemImage: "pause") }
            }
            Section {
                Button { showsSettings = true } label: { Label("qBittorrent settings", systemImage: "slider.horizontal.3") }
            }
        } label: {
            Image(systemName: label.isEmpty ? "ellipsis.circle" : "tag.circle.fill")
        }
        .accessibilityLabel("Torrent options")
    }

    private var bulkBar: some View {
        let torrents = model.items.filter { chosen.contains($0.hash) }
        return HStack {
            Button { chosen = Set(chosen.count == visible.count ? [] : visible.map(\.hash)) } label: {
                Text(chosen.count == visible.count && !chosen.isEmpty ? "None" : "All")
            }
            Spacer()
            Button { session.torrents(Array(chosen), "start") } label: { Image(systemName: "play.fill") }.accessibilityLabel("Start")
            Spacer()
            Button { session.torrents(Array(chosen), "stop") } label: { Image(systemName: "pause.fill") }.accessibilityLabel("Stop")
            Spacer()
            Button { labelling = torrents } label: { Image(systemName: "tag.fill") }.accessibilityLabel("Category and tags")
            Spacer()
            Button { removing = torrents } label: { Image(systemName: "trash.fill") }.tint(.red).accessibilityLabel("Remove")
        }
        .font(.body.weight(.semibold))
        .overlay(alignment: .top) {
            Text(chosen.isEmpty ? "Choose torrents" : "\(chosen.count) chosen")
                .font(.caption).foregroundColor(.secondary).monospacedDigit().offset(y: -20)
        }
        .disabled(false)
        .padding(.horizontal, 24)
        .padding(.top, 28)
        .padding(.bottom, 12)
        .background(.bar)
    }

    private var placeholder: AnyView? {
        if !session.hasState { return AnyView(ConnectionPlaceholder()) }
        guard visible.isEmpty else { return nil }
        if model.items.isEmpty {
            return AnyView(Placeholder(icon: "point.3.connected.trianglepath.dotted", title: "No torrents",
                                       detail: "Share a magnet or a .torrent file to AriaTUI, or add one here.") {
                Button("Add torrent", action: add).buttonStyle(PrimaryButtonStyle()).frame(width: 200)
            })
        }
        return AnyView(Placeholder(icon: "magnifyingglass", title: "No matches", detail: "") {
            Button("Show everything") {
                search = ""
                filter = .all
                label = ""
            }
        }
        .offset(y: 90))
    }
}

struct TorrentRow: View {
    let torrent: Torrent
    let toggle: () -> Void

    var body: some View {
        HStack(spacing: 14) {
            Button(action: toggle) {
                ZStack {
                    Circle().stroke(Color.track, lineWidth: 3)
                    Circle().trim(from: 0, to: torrent.progress)
                        .stroke(torrent.tint, style: StrokeStyle(lineWidth: 3, lineCap: .round))
                        .rotationEffect(.degrees(-90))
                    Image(systemName: torrent.isStopped ? "play.fill" : "pause.fill").font(.system(size: 12, weight: .bold))
                }
                .frame(width: 36, height: 36)
                .contentShape(Rectangle().inset(by: -8))
            }
            .buttonStyle(.borderless)
            .foregroundColor(.primary)
            .accessibilityLabel(torrent.isStopped ? "Start" : "Stop")
            VStack(alignment: .leading, spacing: 4) {
                Text(torrent.name).font(.subheadline.weight(.semibold)).lineLimit(2).truncationMode(.middle)
                HStack(spacing: 6) {
                    Text(left)
                    Spacer(minLength: 4)
                    Text(right).foregroundColor(torrent.isMoving || torrent.hasProblem ? torrent.tint : .secondary)
                }
                .font(.footnote).foregroundColor(.secondary).monospacedDigit().lineLimit(1)
                if !torrent.category.isEmpty || !torrent.tags.isEmpty {
                    HStack(spacing: 6) {
                        if !torrent.category.isEmpty { Text(torrent.category).fontWeight(.medium) }
                        ForEach(torrent.tags.prefix(3), id: \.self) { Text("#\($0)") }
                    }
                    .font(.caption).foregroundColor(.secondary).lineLimit(1)
                }
            }
        }
        .padding(.vertical, 5)
    }

    private var left: String {
        guard torrent.total > 0 else { return "Size unknown" }
        return torrent.progress < 1
            ? "\(Format.percent(torrent.progress)) · \(Format.bytes(torrent.total))"
            : "\(Format.bytes(torrent.total)) · ratio \(String(format: "%.2f", torrent.ratio))"
    }

    private var right: String {
        if torrent.speed > 0 {
            return [Format.speed(torrent.speed), Format.duration(torrent.eta)].compactMap { $0 }.joined(separator: " · ")
        }
        return torrent.uploadSpeed > 0 ? "↑ \(Format.speed(torrent.uploadSpeed))" : torrent.stateText
    }
}

/// Quick actions shared by the list's menu and the details.
struct TorrentActions: View {
    let torrent: Torrent
    @EnvironmentObject private var session: Session
    @EnvironmentObject private var config: ConfigModel

    var body: some View {
        Button { session.toggle(torrent) } label: {
            torrent.isStopped ? Label("Start", systemImage: "play") : Label("Stop", systemImage: "pause")
        }
        toggle("Ignore the queue", "bolt", torrent.forced, "force_start")
        toggle("Download in order", "arrow.right.to.line", torrent.sequential, "sequential")
        toggle("First and last pieces first", "film", torrent.firstLast, "first_last")
        if config.qbt.queueing, torrent.position != nil {
            Menu {
                Button("Top") { move("top") }
                Button("Up") { move("up") }
                Button("Down") { move("down") }
                Button("Bottom") { move("bottom") }
            } label: { Label("Queue", systemImage: "list.number") }
        }
        Button { act("reannounce", done: "Asked for more peers") } label: { Label("Ask for more peers", systemImage: "antenna.radiowaves.left.and.right") }
        Button { act("recheck", done: "Checking files") } label: { Label("Check files", systemImage: "checkmark.shield") }
        Button {
            UIPasteboard.general.string = "magnet:?xt=urn:btih:\(torrent.hash)"
            session.toast = Toast(text: "Magnet link copied")
        } label: { Label("Copy magnet link", systemImage: "link") }
    }

    private func act(_ action: String, _ fields: [String: Any] = [:], done: String? = nil) {
        session.torrents([torrent.hash], action, fields, done: done)
    }

    private func move(_ place: String) { act("queue", ["to": place]) }

    private func toggle(_ title: String, _ icon: String, _ isOn: Bool, _ action: String) -> some View {
        Button { act(action, ["enabled": !isOn]) } label: { Label(title, systemImage: isOn ? "checkmark" : icon) }
    }
}

/// Speeds, the VPN, and the limit shared with AriaTUI.
struct QbtHeader: View {
    @EnvironmentObject private var config: ConfigModel

    var body: some View {
        let qbt = config.qbt
        VStack(alignment: .leading, spacing: 14) {
            HStack(alignment: .firstTextBaseline, spacing: 14) {
                Text(Format.speed(qbt.stats.download))
                    .font(.system(.title, design: .rounded).weight(.bold)).monospacedDigit()
                Label(Format.speed(qbt.stats.upload), systemImage: "arrow.up")
                    .labelStyle(.titleAndIcon).font(.footnote.weight(.medium)).monospacedDigit().foregroundColor(.secondary)
                Spacer()
                if let free = qbt.stats.freeSpace {
                    Text("\(Format.bytes(free)) free").font(.footnote).foregroundColor(.secondary).monospacedDigit()
                }
            }
            HStack(spacing: 8) {
                Image(systemName: icon(qbt.network)).foregroundColor(tint(qbt.network))
                Text(reach(qbt.network))
                Spacer(minLength: 0)
                if qbt.network.isUp { Text("port \(String(qbt.network.port))").foregroundColor(.secondary).monospacedDigit() }
            }
            .font(.subheadline.weight(.medium))
            ShareBar()
        }
        .padding(.vertical, 6)
    }

    private func icon(_ network: QbtStatus.Network) -> String {
        guard network.isUp else { return "lock.slash.fill" }
        return network.vpn ? "lock.shield.fill" : "network"
    }

    private func tint(_ network: QbtStatus.Network) -> Color {
        guard network.isUp, network.status != "disconnected" else { return .red }
        return network.status == "connected" ? .flow : .orange
    }

    private func reach(_ network: QbtStatus.Network) -> String {
        guard network.isUp else { return "VPN is down" }
        let reach = network.status == "connected" ? "reachable" : network.status == "firewalled" ? "not reachable" : "no connection"
        return network.vpn ? "VPN on, \(reach)" : reach.prefix(1).uppercased() + reach.dropFirst()
    }
}

/// How the one speed limit is divided right now.
struct ShareBar: View {
    @EnvironmentObject private var config: ConfigModel
    @EnvironmentObject private var speed: SpeedModel

    var body: some View {
        let qbt = config.qbt
        if qbt.link == .connected, qbt.isLocal, qbt.speed.sync, let whole = config.scheduler.effectiveLimit, whole > 0 {
            VStack(alignment: .leading, spacing: 8) {
                Text("One limit, \(Format.limit(whole))").font(.footnote.weight(.semibold)).monospacedDigit()
                GeometryReader { proxy in
                    HStack(spacing: 2) {
                        Capsule().fill(Color.blue).frame(width: width(speed.own.download, whole, proxy))
                        Capsule().fill(Color.flow).frame(width: width(qbt.stats.download, whole, proxy))
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Color.track, in: Capsule())
                    .clipShape(Capsule())
                }
                .frame(height: 7)
                HStack(spacing: 14) {
                    legend(.blue, "AriaTUI", speed.own.download)
                    legend(.flow, "qBittorrent", qbt.stats.download)
                    Spacer(minLength: 0)
                }
                .font(.caption).monospacedDigit().lineLimit(1).minimumScaleFactor(0.8)
            }
            .animation(.easeOut(duration: 0.5), value: qbt.stats.download)
            .accessibilityElement(children: .combine)
        }
    }

    private func width(_ speed: Int64, _ whole: Int64, _ proxy: GeometryProxy) -> CGFloat {
        proxy.size.width * CGFloat(min(1, Double(speed) / Double(whole)))
    }

    private func legend(_ color: Color, _ name: String, _ speed: Int64) -> some View {
        HStack(spacing: 5) {
            Circle().fill(color).frame(width: 7, height: 7)
            Text(name).foregroundColor(.secondary)
            Text(Format.speed(speed)).fontWeight(.medium)
        }
    }
}

private struct RemoveDialog: ViewModifier {
    @Binding var torrents: [Torrent]
    let done: () -> Void
    @EnvironmentObject private var session: Session
    @State private var last: [Torrent] = []

    func body(content: Content) -> some View {
        content
            .onChange(of: torrents) { if !$0.isEmpty { last = $0 } }
            .confirmationDialog(
                last.count == 1 ? last[0].name : "Remove \(last.count) torrents?",
                isPresented: Binding(get: { !torrents.isEmpty }, set: { if !$0 { torrents = [] } }),
                titleVisibility: .visible, presenting: torrents
            ) { torrents in
                Button("Remove and delete files", role: .destructive) { remove(torrents, true) }
                Button("Remove and keep files") { remove(torrents, false) }
                Button("Cancel", role: .cancel) {}
            } message: { torrents in
                Text("\(Format.bytes(torrents.reduce(0) { $0 + $1.completed })) on disk. Deleting can't be undone.")
            }
    }

    private func remove(_ torrents: [Torrent], _ files: Bool) {
        session.torrents(torrents.map(\.hash), "delete", ["delete_files": files],
                         done: torrents.count == 1 ? "Removed \(torrents[0].name)" : "Removed \(torrents.count) torrents")
        done()
    }
}

extension View {
    func removeTorrents(_ torrents: Binding<[Torrent]>, done: @escaping () -> Void = {}) -> some View {
        modifier(RemoveDialog(torrents: torrents, done: done))
    }
}

/// The category and tags of one or several torrents.
struct LabelsSheet: View {
    let torrents: [Torrent]
    @EnvironmentObject private var session: Session
    @EnvironmentObject private var config: ConfigModel
    @Environment(\.dismiss) private var dismiss
    @State private var category: String?
    @State private var tags: Set<String> = []
    @State private var newCategory = ""
    @State private var newTag = ""
    @State private var busy = false

    private var common: Set<String> {
        torrents.dropFirst().reduce(Set(torrents.first?.tags ?? [])) { $0.intersection($1.tags) }
    }

    var body: some View {
        NavigationView {
            Form {
                Section("Category") {
                    row("None", isOn: newCategory.isEmpty && category == "") { pick("") }
                    ForEach(config.qbt.categories, id: \.name) { entry in
                        row(entry.name, detail: entry.folder, isOn: newCategory.isEmpty && category == entry.name) { pick(entry.name) }
                    }
                    TextField("New category", text: $newCategory).verbatimInput()
                }
                Section("Tags") {
                    ForEach(Array(Set(config.qbt.tags).union(tags)).sorted(), id: \.self) { tag in
                        row(tag, isOn: tags.contains(tag)) { if tags.remove(tag) == nil { tags.insert(tag) } }
                    }
                    TextField("New tag", text: $newTag).verbatimInput().onSubmit(addTag)
                }
            }
            .navigationTitle(torrents.count == 1 ? "Labels" : "\(torrents.count) torrents")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) { Button("Save") { Task { await save() } }.disabled(busy) }
            }
        }
        .navigationViewStyle(.stack)
        .onAppear {
            guard category == nil else { return }
            if Set(torrents.map(\.category)).count == 1 { category = torrents[0].category }
            tags = common
        }
    }

    private func pick(_ name: String) {
        category = name
        newCategory = ""
    }

    private func addTag() {
        let tag = newTag.trimmingCharacters(in: .whitespaces)
        if !tag.isEmpty { tags.insert(tag) }
        newTag = ""
    }

    private func save() async {
        addTag()
        busy = true
        defer { busy = false }
        let hashes = torrents.map(\.hash)
        let created = newCategory.trimmingCharacters(in: .whitespaces)
        if !created.isEmpty, !config.qbt.categories.contains(where: { $0.name == created }) {
            guard await session.perform("torrent_labels", ["change": "save_category", "name": created]) else { return }
        }
        if let name = created.isEmpty ? category : created {
            guard await session.act(hashes, "set_category", ["category": name]) else { return }
        }
        let (add, remove) = (tags.subtracting(common), common.subtracting(tags))
        if !add.isEmpty { guard await session.act(hashes, "add_tags", ["tags": Array(add)]) else { return } }
        if !remove.isEmpty { guard await session.act(hashes, "remove_tags", ["tags": Array(remove)]) else { return } }
        dismiss()
    }

    private func row(_ title: String, detail: String = "", isOn: Bool, tap: @escaping () -> Void) -> some View {
        Button(action: tap) {
            HStack {
                VStack(alignment: .leading, spacing: 2) {
                    Text(title).foregroundColor(.primary)
                    if !detail.isEmpty { Text(detail).font(.footnote).foregroundColor(.secondary).lineLimit(1).truncationMode(.head) }
                }
                Spacer()
                if isOn { Image(systemName: "checkmark").font(.body.weight(.semibold)) }
            }
        }
        .accessibilityAddTraits(isOn ? .isSelected : [])
    }
}

import SwiftUI

struct TorrentDetailView: View {
    enum Page: String, CaseIterable { case info = "Info", files = "Files", trackers = "Trackers", peers = "Peers" }

    let hash: String
    let name: String

    @EnvironmentObject private var session: Session
    @EnvironmentObject private var model: TorrentModel
    @State private var page = Page.info
    @State private var details: TorrentDetails?
    @State private var removing: [Torrent] = []
    @State private var labelling = false
    @State private var limiting = false
    @State private var prompt: Prompt?
    @Environment(\.dismiss) private var dismiss

    private var torrent: Torrent? { model.items.first { $0.hash == hash } }

    var body: some View {
        List {
            if let torrent = torrent {
                Section { summary(torrent) }
                if torrent.isDownloading { ForecastSection(gid: "qbt:\(hash)") }
                Section {
                    Picker("Page", selection: $page) { ForEach(Page.allCases, id: \.self) { Text($0.rawValue).tag($0) } }
                        .pickerStyle(.segmented)
                        .listRowInsets(EdgeInsets())
                        .listRowBackground(Color.clear)
                }
                switch page {
                case .info: info(torrent)
                case .files: files
                case .trackers: trackers(torrent)
                case .peers: peers
                }
            }
        }
        .listStyle(.insetGrouped)
        .overlay { if torrent == nil { Placeholder(icon: "tray", title: "No longer here", detail: name) {} } }
        .navigationTitle("Torrent")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            if let torrent = torrent {
                Menu {
                    TorrentActions(torrent: torrent)
                    Button { prompt = .rename(torrent.name) } label: { Label("Rename…", systemImage: "pencil") }
                    Button { prompt = .move(torrent.folder) } label: { Label("Move files…", systemImage: "folder") }
                } label: { Image(systemName: "ellipsis.circle") }
                .accessibilityLabel("Torrent actions")
            }
        }
        .removeTorrents($removing) { dismiss() }
        .sheet(isPresented: $labelling) { if let torrent = torrent { LabelsSheet(torrents: [torrent]).tint(.primary) } }
        .sheet(isPresented: $limiting) { if let torrent = torrent { TorrentLimitsSheet(torrent: torrent).tint(.primary) } }
        .sheet(item: $prompt) { prompt in PromptSheet(prompt: prompt) { await submit(prompt, $0) }.tint(.primary) }
        .task(id: session.link == .live) { await follow() }
    }

    // MARK: Summary

    private func summary(_ torrent: Torrent) -> some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(torrent.name).font(.headline).fixedSize(horizontal: false, vertical: true)
            HStack(alignment: .firstTextBaseline) {
                Text(Format.percent(torrent.progress)).font(.system(size: 40, weight: .bold, design: .rounded)).monospacedDigit()
                Spacer()
                VStack(alignment: .trailing, spacing: 2) {
                    Text(torrent.speed > 0 ? Format.speed(torrent.speed) : torrent.uploadSpeed > 0 ? "↑ \(Format.speed(torrent.uploadSpeed))" : torrent.stateText)
                        .foregroundColor(torrent.tint).fontWeight(.semibold)
                    if torrent.isDownloading, let left = Format.duration(torrent.eta) { Text("\(left) left").foregroundColor(.secondary) }
                }
                .font(.subheadline).monospacedDigit()
            }
            if let pieces = details?.pieces, !pieces.isEmpty {
                PieceMap(pieces: pieces).frame(height: 14)
            } else {
                ProgressView(value: torrent.progress).tint(torrent.tint)
            }
            if torrent.isMoving {
                Sparkline(values: model.samples[hash] ?? []).frame(height: 44)
            }
            HStack(spacing: 10) {
                Button { session.toggle(torrent) } label: {
                    Label(torrent.isStopped ? "Start" : "Stop", systemImage: torrent.isStopped ? "play.fill" : "pause.fill").frame(maxWidth: .infinity)
                }
                .tint(.primary)
                Button(role: .destructive) { removing = [torrent] } label: {
                    Label("Remove", systemImage: "trash").frame(maxWidth: .infinity)
                }
                .tint(.red)
            }
            .buttonStyle(.bordered).controlSize(.large).font(.subheadline.weight(.semibold))
        }
        .padding(.vertical, 8)
    }

    // MARK: Pages

    @ViewBuilder private func info(_ torrent: Torrent) -> some View {
        Section {
            Detail("Downloaded", "\(Format.bytes(torrent.completed)) of \(Format.bytes(torrent.total))")
            Detail("Uploaded", "\(Format.bytes(torrent.uploaded)), ratio \(String(format: "%.2f", torrent.ratio))")
            Detail("Seeds", "\(torrent.seeds) of \(torrent.seedsTotal)")
            Detail("Peers", "\(torrent.peers) of \(torrent.peersTotal)")
            if let position = torrent.position { Detail("Queue", "#\(position)") }
        }
        Section {
            editRow("Category", torrent.category.isEmpty ? "None" : torrent.category) { labelling = true }
            editRow("Tags", torrent.tags.isEmpty ? "None" : torrent.tags.joined(separator: ", ")) { labelling = true }
            editRow("Limits", limits(torrent)) { limiting = true }
            editRow("Folder", torrent.folder) { prompt = .move(torrent.folder) }
        }
        Section {
            Detail("Added", date(torrent.added))
            if let finished = torrent.finished { Detail("Finished", date(finished)) }
            if let details = details {
                Detail("Active for", Format.duration(details.activeSeconds) ?? "")
                if details.seedingSeconds > 0 { Detail("Seeding for", Format.duration(details.seedingSeconds) ?? "") }
                Detail("Pieces", "\(details.piecesHave) of \(details.piecesTotal), \(Format.bytes(details.pieceSize)) each")
                if !details.comment.isEmpty { Detail("Comment", details.comment) }
            }
            Detail("Info hash", torrent.hash)
        }
    }

    private func editRow(_ title: String, _ value: String, edit: @escaping () -> Void) -> some View {
        Button(action: edit) {
            HStack(spacing: 12) {
                Text(title).foregroundColor(.primary)
                Spacer(minLength: 0)
                Text(value).foregroundColor(.secondary).lineLimit(1).truncationMode(.middle).monospacedDigit()
                Image(systemName: "chevron.right").font(.footnote.weight(.semibold)).foregroundColor(Color(.tertiaryLabel))
            }
        }
    }

    private func limits(_ torrent: Torrent) -> String {
        let limits = [torrent.downloadLimit.map { "↓ \(Format.limit($0))" }, torrent.uploadLimit.map { "↑ \(Format.limit($0))" }].compactMap { $0 }
        return limits.isEmpty ? "None" : limits.joined(separator: "  ")
    }

    private func date(_ unix: Double) -> String {
        Date(timeIntervalSince1970: unix).formatted(date: .abbreviated, time: .shortened)
    }

    @ViewBuilder private var files: some View {
        if let files = details?.files {
            Section {
                FileTreeRows(files: files, setPriority: setPriority) { prompt = .file($0) }
                if files.isEmpty { Text("The files show up once a peer sends the list.").foregroundColor(.secondary) }
            } header: {
                HStack {
                    Text("\(files.filter { $0.priority != 0 }.count) of \(files.count) files").monospacedDigit()
                    Spacer()
                    if files.count > 1 { FilePicks(files: files, setPriority: setPriority) }
                }
            } footer: {
                if !files.isEmpty { Text("Hold a file or folder to download it first or rename it.") }
            }
        } else {
            Section { ProgressView() }
        }
    }

    @ViewBuilder private func trackers(_ torrent: Torrent) -> some View {
        Section {
            ForEach((details?.trackers ?? []).filter { !(torrent.isPrivate && $0.builtin) }, id: \.url) { tracker in
                HStack(spacing: 12) {
                    Circle().fill(tracker.status == "working" ? Color.flow : tracker.status == "failing" ? .red : Color(.tertiaryLabel))
                        .frame(width: 8, height: 8)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(tracker.host).font(.subheadline)
                        Text(tracker.message.isEmpty ? tracker.status.prefix(1).uppercased() + tracker.status.dropFirst() : tracker.message)
                            .font(.footnote).foregroundColor(.secondary).lineLimit(2)
                    }
                    Spacer(minLength: 0)
                    if !tracker.builtin, let seeds = tracker.seeds {
                        Text(seeds == 1 ? "1 seed" : "\(seeds) seeds").font(.footnote).foregroundColor(.secondary).monospacedDigit()
                    }
                }
                .swipeActions {
                    if !tracker.builtin {
                        Button(role: .destructive) { change("remove_trackers", ["urls": [tracker.url]]) } label: { Label("Remove", systemImage: "trash") }
                    }
                }
                .contextMenu {
                    if !tracker.builtin {
                        // It can hold a personal key, so it is never just shown.
                        Button { UIPasteboard.general.string = tracker.url } label: { Label("Copy address", systemImage: "doc.on.doc") }
                    }
                }
            }
            Button { prompt = .trackers } label: { Label("Add trackers…", systemImage: "plus") }
        }
    }

    @ViewBuilder private var peers: some View {
        Section {
            ForEach(details?.peers ?? [], id: \.address) { peer in
                HStack(spacing: 12) {
                    Text(peer.flag.isEmpty ? "•" : peer.flag).frame(width: 24)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(peer.client.isEmpty ? "Unknown client" : peer.client).font(.subheadline).lineLimit(1)
                        Text("\(peer.address) · \(Format.percent(peer.progress))").font(.footnote).foregroundColor(.secondary).lineLimit(1)
                    }
                    Spacer(minLength: 0)
                    VStack(alignment: .trailing, spacing: 2) {
                        if peer.speed > 0 { Text("↓ \(Format.speed(peer.speed))").foregroundColor(.flow) }
                        if peer.uploadSpeed > 0 { Text("↑ \(Format.speed(peer.uploadSpeed))").foregroundColor(.blue) }
                    }
                    .font(.footnote)
                }
                .monospacedDigit()
                .swipeActions {
                    Button(role: .destructive) { change("ban_peers", ["peers": [peer.address]], done: "Peer banned") } label: { Label("Ban", systemImage: "hand.raised") }
                }
            }
            if details?.peers.isEmpty != false { Text("No peers connected").foregroundColor(.secondary) }
        }
    }

    // MARK: Changes

    private func change(_ action: String, _ fields: [String: Any], done: String? = nil) {
        Task {
            await session.act([hash], action, fields, done: done)
            await load()
        }
    }

    private func setPriority(_ files: [Int], _ priority: Int) {
        // Show the choice at once; the next look confirms it.
        for index in details?.files.indices ?? 0..<0 where files.contains(details!.files[index].index) {
            details?.files[index].priority = priority
        }
        change("file_priority", ["files": files, "priority": priority])
    }

    private func submit(_ prompt: Prompt, _ text: String) async -> Bool {
        let done: Bool
        switch prompt {
        case .rename: done = await session.act([hash], "rename", ["name": text])
        case .move: done = await session.act([hash], "move_to", ["path": text], done: "Moving files")
        case .trackers:
            done = await session.act([hash], "add_trackers", ["urls": text.components(separatedBy: .whitespacesAndNewlines).filter { !$0.isEmpty }])
        case .file(let file):
            let folder = file.path.components(separatedBy: "/").dropLast()
            done = await session.act([hash], "rename_file", ["from": file.path, "to": (folder + [text]).joined(separator: "/")])
        }
        if done { await load() }
        return done
    }

    private func load() async {
        if let details: TorrentDetails = try? await session.api?.ask("torrent_details", ["hash": hash]) { self.details = details }
    }

    private func follow() async {
        while !Task.isCancelled, session.link == .live {
            await load()
            try? await Task.sleep(nanoseconds: 2_000_000_000)
        }
    }
}

/// The torrent as a strip: solid where pieces are there, orange where they
/// arrive. One character per part, as the daemon describes.
struct PieceMap: View {
    let pieces: String

    var body: some View {
        Canvas { context, size in
            let parts = Array(pieces.utf8)
            let width = size.width / CGFloat(max(parts.count, 1))
            for (index, part) in parts.enumerated() {
                let rect = CGRect(x: CGFloat(index) * width, y: 0, width: width + 0.5, height: size.height)
                if part == UInt8(ascii: "*") {
                    context.fill(Path(rect), with: .color(.orange))
                } else if part > UInt8(ascii: "0") {
                    context.fill(Path(rect), with: .color(.flow.opacity(0.25 + 0.75 * Double(part - UInt8(ascii: "0")) / 8)))
                }
            }
        }
        .background(Color.track)
        .clipShape(RoundedRectangle(cornerRadius: 4, style: .continuous))
        .accessibilityHidden(true)
    }
}

/// Something to type for a torrent.
enum Prompt: Identifiable {
    case rename(String), move(String), trackers, file(TorrentFile)

    var id: String { title }

    var title: String {
        switch self {
        case .rename: return "Rename"
        case .move: return "Move files"
        case .trackers: return "Add trackers"
        case .file: return "Rename file"
        }
    }

    var start: String {
        switch self {
        case .rename(let text), .move(let text): return text
        case .file(let file): return file.name
        case .trackers: return ""
        }
    }

    var note: String {
        switch self {
        case .rename: return "Changes the name in the list, not the files."
        case .move: return "qBittorrent moves the files itself, so it needs access to the folder."
        case .trackers: return "Separate several addresses with spaces."
        case .file: return "Renames the file on disk."
        }
    }
}

private struct PromptSheet: View {
    let prompt: Prompt
    let submit: (String) async -> Bool
    @EnvironmentObject private var config: ConfigModel
    @Environment(\.dismiss) private var dismiss
    @State private var text = ""
    @State private var busy = false
    @FocusState private var focused: Bool

    var body: some View {
        NavigationView {
            Form {
                Section { TextField(prompt.title, text: $text).verbatimInput().focused($focused).onSubmit(send) } footer: { Text(prompt.note) }
                if case .move = prompt {
                    let folders = Set([config.qbt.defaultFolder] + config.qbt.categories.map(\.folder)).filter { !$0.isEmpty }.sorted()
                    Section("Suggestions") { ForEach(folders, id: \.self) { folder in Button(folder) { text = folder }.foregroundColor(.primary) } }
                }
            }
            .navigationTitle(prompt.title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) { Button("Save", action: send).disabled(busy || text.trimmingCharacters(in: .whitespaces).isEmpty) }
            }
        }
        .navigationViewStyle(.stack)
        .onAppear {
            text = prompt.start
            focused = true
        }
    }

    private func send() {
        busy = true
        Task {
            if await submit(text.trimmingCharacters(in: .whitespacesAndNewlines)) { dismiss() }
            busy = false
        }
    }
}

/// Speed limits and when to stop seeding.
private struct TorrentLimitsSheet: View {
    enum Seeding: String, CaseIterable { case global = "Global", never = "Never", custom = "When…" }

    let torrent: Torrent
    @EnvironmentObject private var session: Session
    @Environment(\.dismiss) private var dismiss
    @State private var down: Int64?
    @State private var up: Int64?
    @State private var seeding: Seeding
    @State private var ratio: String
    @State private var minutes: String
    @State private var idle: String
    @State private var busy = false

    init(torrent: Torrent) {
        self.torrent = torrent
        _down = State(initialValue: torrent.downloadLimit)
        _up = State(initialValue: torrent.uploadLimit)
        let isCustom = torrent.ratioLimit >= 0 || torrent.seedingMinutes >= 0 || torrent.idleMinutes >= 0
        _seeding = State(initialValue: isCustom ? .custom : torrent.ratioLimit == -1 ? .never : .global)
        _ratio = State(initialValue: torrent.ratioLimit >= 0 ? String(format: "%g", torrent.ratioLimit) : "")
        _minutes = State(initialValue: torrent.seedingMinutes >= 0 ? String(torrent.seedingMinutes) : "")
        _idle = State(initialValue: torrent.idleMinutes >= 0 ? String(torrent.idleMinutes) : "")
    }

    var body: some View {
        NavigationView {
            Form {
                Section("Speed") {
                    LimitRow(title: "Download", limit: $down)
                    LimitRow(title: "Upload", limit: $up)
                }
                Section("Stop seeding") {
                    Picker("Stop seeding", selection: $seeding) { ForEach(Seeding.allCases, id: \.self) { Text($0.rawValue).tag($0) } }
                        .pickerStyle(.segmented)
                    if seeding == .custom {
                        field("At ratio", $ratio, .decimalPad)
                        field("After seeding, minutes", $minutes, .numberPad)
                        field("After idling, minutes", $idle, .numberPad)
                    }
                }
            }
            .navigationTitle("Limits")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) { Button("Save") { Task { await save() } }.disabled(busy) }
            }
        }
        .navigationViewStyle(.stack)
    }

    private func field(_ title: String, _ text: Binding<String>, _ keyboard: UIKeyboardType) -> some View {
        HStack {
            Text(title)
            TextField("No limit", text: text).keyboardType(keyboard).multilineTextAlignment(.trailing)
        }
    }

    private func save() async {
        busy = true
        defer { busy = false }
        let none = seeding == .global ? -2 : -1
        let share: [String: Any] = seeding == .custom ? [
            "ratio": Double(ratio.replacingOccurrences(of: ",", with: ".")) ?? -1,
            "seeding_minutes": Int(minutes) ?? -1, "inactive_minutes": Int(idle) ?? -1,
        ] : ["ratio": none, "seeding_minutes": none, "inactive_minutes": none] as [String: Any]
        // Unlimited is written out: a missing or empty limit means "leave it".
        let limits: [String: Any] = ["download": down.map { $0 as Any } ?? "unlimited", "upload": up.map { $0 as Any } ?? "unlimited"]
        guard await session.act([torrent.hash], "limits", limits),
              await session.act([torrent.hash], "share_limits", share) else { return }
        dismiss()
    }
}

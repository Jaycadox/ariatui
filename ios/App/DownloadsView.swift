import SwiftUI

struct DownloadsView: View {
    enum Filter: String, CaseIterable {
        case all = "All", active = "Active", waiting = "Queued", paused = "Paused", held = "Held"

        func includes(_ item: Download) -> Bool {
            switch self {
            case .all: return true
            case .active: return item.status == .active
            case .waiting: return item.status == .waiting && !item.held
            case .paused: return item.status == .paused && !item.held
            case .held: return item.held
            }
        }
    }

    enum Sort: String, CaseIterable {
        case queue = "Queue order", name = "Name", progress = "Progress", speed = "Speed", eta = "Time left"
    }

    let add: () -> Void

    @EnvironmentObject private var session: Session
    @EnvironmentObject private var model: QueueModel
    @AppStorage("downloads.filter") private var filter = Filter.all
    @AppStorage("downloads.sort") private var sort = Sort.queue
    @State private var search = ""
    @State private var editMode = EditMode.inactive
    @State private var cancelling: Download?
    @State private var batching: Download?

    var body: some View {
        NavigationView {
            List {
                if session.hasState {
                    Section {
                        SpeedHeader()
                        StarlinkRow()
                    }
                    if model.queue.batches.contains(where: { $0.target != nil }) {
                        BatchStrip(queue: model.queue)
                    }
                    downloads
                }
            }
            .listStyle(.insetGrouped)
            .searchable(text: $search, prompt: "Name, link or folder")
            .refreshable { await session.refresh() }
            .overlay { if let placeholder = placeholder { placeholder } }
            .environment(\.editMode, $editMode)
            .deviceTitle("Downloads")
            .toolbar {
                ToolbarItemGroup(placement: .navigationBarTrailing) {
                    if editMode == .active {
                        Button("Done") { withAnimation { editMode = .inactive } }
                    } else {
                        menu
                        Button(action: add) { Image(systemName: "plus") }.accessibilityLabel("Add download")
                    }
                }
            }
            .sheet(item: $batching) { BatchSheet(item: $0).tint(.primary) }
            .cancelDialog($cancelling)
        }
        .navigationViewStyle(.stack)
    }

    private var visible: [Download] {
        let needle = search.trimmingCharacters(in: .whitespaces)
        let items = model.items.filter { filter.includes($0) && (needle.isEmpty || $0.matches(needle)) }
        switch sort {
        case .queue: return items
        case .name: return items.sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
        case .progress: return items.sorted { $0.progress > $1.progress }
        case .speed: return items.sorted { $0.speed > $1.speed }
        case .eta: return items.sorted { model.eta[$0.gid] ?? .infinity < model.eta[$1.gid] ?? .infinity }
        }
    }

    private var isLost: Bool {
        if case .lost = session.link { return true }
        return false
    }

    private var canReorder: Bool { sort == .queue && filter == .all && search.isEmpty }

    private var downloads: some View {
        Section {
            ForEach(visible) { item in
                NavigationLink {
                    DownloadDetailView(gid: item.gid, name: item.name)
                } label: {
                    DownloadRow(item: item, eta: model.eta[item.gid], pending: model.pending[item.gid]) {
                        session.toggle(item)
                    }
                    .opacity(isLost ? 0.5 : 1)
                }
                .swipeActions(edge: .trailing) {
                    Button { cancel(item) } label: { Label("Cancel", systemImage: "xmark") }.tint(.red)
                    Button { batching = item } label: { Label("Batch", systemImage: "square.stack.3d.up") }.tint(.indigo)
                }
                .swipeActions(edge: .leading, allowsFullSwipe: true) {
                    Button { session.toggle(item) } label: {
                        item.canResume ? Label("Resume", systemImage: "play.fill") : Label("Pause", systemImage: "pause.fill")
                    }
                    .tint(item.canResume ? .green : .orange)
                }
                .contextMenu { actions(item) }
                .moveDisabled(!canReorder || !item.isMovable)
            }
            .onMove { session.reorder(from: $0, to: $1) }
        }
    }

    @ViewBuilder private func actions(_ item: Download) -> some View {
        DownloadActions(item: item)
        Button { batching = item } label: { Label("Set batch…", systemImage: "square.stack.3d.up") }
        if canReorder, item.isMovable, let index = model.items.firstIndex(where: { $0.gid == item.gid }) {
            let first = model.items.firstIndex(where: \.isMovable) ?? 0
            if index > first {
                Button { session.move(item, by: first - index) } label: { Label("Move to top", systemImage: "arrow.up.to.line") }
            }
            if index < model.items.count - 1 {
                Button { session.move(item, by: model.items.count - 1 - index) } label: { Label("Move to bottom", systemImage: "arrow.down.to.line") }
            }
        }
        Button(role: .destructive) { cancel(item) } label: { Label("Cancel download", systemImage: "xmark") }
    }

    private func cancel(_ item: Download) {
        switch session.config.scheduler.cancelBehavior {
        case .ask: cancelling = item
        case .keep: session.cancel(item, deleteFiles: false)
        case .delete: session.cancel(item, deleteFiles: true)
        }
    }

    private var menu: some View {
        Menu {
            Section {
                Button { session.run("pause_all", done: "Paused everything") } label: { Label("Pause all", systemImage: "pause") }
                Button { session.run("resume_all", done: "Resumed everything") } label: { Label("Resume all", systemImage: "play") }
            }
            Section {
                Picker(selection: $filter) {
                    ForEach(Filter.allCases, id: \.self) { Text($0.rawValue).tag($0) }
                } label: { Label("Show", systemImage: "line.3.horizontal.decrease") }
                .pickerStyle(.menu)
                Picker(selection: $sort) {
                    ForEach(Sort.allCases, id: \.self) { Text($0.rawValue).tag($0) }
                } label: { Label("Sort by", systemImage: "arrow.up.arrow.down") }
                .pickerStyle(.menu)
                if canReorder {
                    Button { withAnimation { editMode = .active } } label: { Label("Reorder", systemImage: "line.3.horizontal") }
                }
            }
        } label: {
            Image(systemName: filter == .all ? "ellipsis.circle" : "line.3.horizontal.decrease.circle.fill")
        }
        .accessibilityLabel("Queue options")
        .disabled(!session.hasState)
    }

    private var placeholder: AnyView? {
        if !session.hasState { return AnyView(ConnectionPlaceholder()) }
        guard visible.isEmpty else { return nil }
        if model.items.isEmpty {
            return AnyView(Placeholder(icon: "arrow.down.circle", title: "Nothing downloading",
                                       detail: "Share a link to AriaTUI from any app, or add one here.") {
                Button("Add download", action: add).buttonStyle(PrimaryButtonStyle()).frame(width: 200)
            })
        }
        return AnyView(Placeholder(icon: "magnifyingglass", title: "No matches", detail: "") {
            Button("Show everything") {
                search = ""
                filter = .all
            }
        })
    }
}

/// Pause, resume and link actions shared by the list's menu and the details.
struct DownloadActions: View {
    let item: Download
    @EnvironmentObject private var session: Session

    var body: some View {
        if item.canResume {
            Button { session.resume(item) } label: { Label("Resume", systemImage: "play") }
        } else {
            Button { session.pause(item) } label: { Label("Pause", systemImage: "pause") }
            if !item.isTorrent, item.status == .active {
                Button { session.pause(item, now: true) } label: { Label("Pause immediately", systemImage: "pause.circle") }
            }
        }
        if let source = item.source {
            Button {
                UIPasteboard.general.string = source
                session.toast = Toast(text: "Link copied")
            } label: { Label("Copy link", systemImage: "link") }
        }
    }
}

struct DownloadRow: View {
    let item: Download
    let eta: Double?
    let pending: String?
    let toggle: () -> Void

    var body: some View {
        HStack(spacing: 14) {
            Button(action: toggle) {
                ZStack {
                    Circle().stroke(Color.track, lineWidth: 3)
                    Circle().trim(from: 0, to: item.progress)
                        .stroke(item.tint, style: StrokeStyle(lineWidth: 3, lineCap: .round))
                        .rotationEffect(.degrees(-90))
                    if pending != nil {
                        ProgressView().scaleEffect(0.7)
                    } else {
                        Image(systemName: item.canResume ? "play.fill" : "pause.fill")
                            .font(.system(size: 12, weight: .bold))
                    }
                }
                .frame(width: 36, height: 36)
                .contentShape(Rectangle().inset(by: -8))
            }
            .buttonStyle(.borderless)
            .foregroundColor(.primary)
            .disabled(pending != nil)
            .accessibilityLabel(item.canResume ? "Resume" : "Pause")

            VStack(alignment: .leading, spacing: 4) {
                Text(item.name)
                    .font(.subheadline.weight(.semibold))
                    .lineLimit(2)
                    .truncationMode(.middle)
                HStack(spacing: 6) {
                    Text(left)
                    Spacer(minLength: 4)
                    Text(right).foregroundColor(item.status == .active && item.speed > 0 ? .flow : .secondary)
                }
                .font(.footnote)
                .foregroundColor(.secondary)
                .monospacedDigit()
                .lineLimit(1)
            }
        }
        .padding(.vertical, 5)
    }

    private var left: String {
        var parts: [String] = []
        if item.total > 0 { parts = [Format.percent(item.progress), Format.bytes(item.total)] }
        if let batch = item.batch { parts.append("#\(batch)") }
        return parts.isEmpty ? (item.isTorrent ? "Torrent" : "Size unknown") : parts.joined(separator: " · ")
    }

    private var right: String {
        if let pending = pending { return pending }
        let state = item.held ? "Held" : item.status == .active && item.speed > 0 ? Format.speed(item.speed) : item.statusText
        return [state, Format.duration(eta)].compactMap { $0 }.joined(separator: " · ")
    }
}

/// Live speed, its recent history, and the limit in force.
private struct SpeedHeader: View {
    @EnvironmentObject private var session: Session
    @EnvironmentObject private var speed: SpeedModel
    @EnvironmentObject private var config: ConfigModel
    @EnvironmentObject private var queue: QueueModel

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .firstTextBaseline) {
                Text(Format.speed(speed.now.download))
                    .font(.system(.title, design: .rounded).weight(.bold))
                    .monospacedDigit()
                Spacer()
                if speed.now.upload > 0 {
                    Label(Format.speed(speed.now.upload), systemImage: "arrow.up")
                        .labelStyle(.titleAndIcon)
                        .font(.footnote.weight(.medium)).monospacedDigit().foregroundColor(.secondary)
                }
                SpeedMenu()
            }
            Sparkline(values: speed.samples).frame(height: 36)
            if let all = queue.forecasts["all"], queue.forecasts.count > 2 {
                Text("All \(queue.forecasts.count - 1) done around \(Forecast.clock(all.likely))")
                    .font(.footnote).foregroundColor(.secondary).monospacedDigit()
            }
        }
        .padding(.vertical, 6)
    }
}

/// Switches limits in two taps, like the web UI's header control.
private struct SpeedMenu: View {
    @EnvironmentObject private var session: Session
    @EnvironmentObject private var config: ConfigModel

    var body: some View {
        let scheduler = config.scheduler
        Menu {
            Button { set(["mode": "scheduled"]) } label: {
                Label("Follow schedule", systemImage: scheduler.mode == .scheduled ? "checkmark" : "calendar")
            }
            ForEach(LimitEditor.presets, id: \.self) { preset in
                Button { set(["mode": "manual", "manual_limit": preset.json]) } label: {
                    if scheduler.mode == .manual, scheduler.manualLimit == preset {
                        Label(Format.limit(preset), systemImage: "checkmark")
                    } else {
                        Text(Format.limit(preset))
                    }
                }
            }
        } label: {
            HStack(spacing: 5) {
                Image(systemName: scheduler.mode == .scheduled ? "calendar" : "gauge")
                Text(Format.limit(scheduler.effectiveLimit)).monospacedDigit()
            }
            .font(.footnote.weight(.semibold))
            .foregroundColor(.primary)
            .padding(.horizontal, 11)
            .frame(minHeight: 30)
            .background(Color.track, in: Capsule())
        }
        .accessibilityLabel("Speed limit: \(Format.limit(scheduler.effectiveLimit))")
    }

    private func set(_ patch: [String: Any]) { Task { await session.update(patch) } }
}

struct Sparkline: View {
    let values: [Int64]

    var body: some View {
        GeometryReader { proxy in
            let line = path(in: proxy.size)
            ZStack {
                if values.count > 1 {
                    closed(line, in: proxy.size).fill(
                        LinearGradient(colors: [.flow.opacity(0.28), .flow.opacity(0)], startPoint: .top, endPoint: .bottom)
                    )
                    line.stroke(Color.flow, style: StrokeStyle(lineWidth: 2, lineCap: .round, lineJoin: .round))
                } else {
                    Capsule().fill(Color.track).frame(height: 2).frame(maxHeight: .infinity, alignment: .bottom)
                }
            }
        }
        .accessibilityHidden(true)
    }

    private func path(in size: CGSize) -> Path {
        let top = CGFloat(max(values.max() ?? 1, 1))
        let step = size.width / CGFloat(max(values.count - 1, 1))
        return Path { path in
            path.addLines(values.enumerated().map { index, value in
                CGPoint(x: CGFloat(index) * step, y: 1 + (size.height - 2) * (1 - CGFloat(value) / top))
            })
        }
    }

    private func closed(_ line: Path, in size: CGSize) -> Path {
        var area = line
        area.addLine(to: CGPoint(x: size.width, y: size.height))
        area.addLine(to: CGPoint(x: 0, y: size.height))
        area.closeSubpath()
        return area
    }
}

private struct BatchStrip: View {
    let queue: Queue
    @EnvironmentObject private var session: Session

    var body: some View {
        Section {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) { ForEach(queue.batches) { chip($0) } }
            }
            .listRowInsets(EdgeInsets())
            .listRowBackground(Color.clear)
        }
    }

    private func chip(_ batch: Batch) -> some View {
        let target: [String: Any] = ["target": batch.target.map { $0 as Any } ?? NSNull()]
        return Menu {
            Button { session.run("start_batch", target, done: "\(batch.title) started") } label: { Label("Start now", systemImage: "play") }
            Button { session.run("hold_batch", target, done: "\(batch.title) held") } label: { Label("Hold until started", systemImage: "pause") }
        } label: {
            HStack(spacing: 7) {
                Circle().fill(queue.isActive(batch) ? Color.flow : Color(.tertiaryLabel)).frame(width: 7, height: 7)
                Text(batch.title).fontWeight(.semibold)
                Text("\(batch.count)").foregroundColor(.secondary).monospacedDigit()
            }
            .font(.footnote)
            .foregroundColor(.primary)
            .padding(.horizontal, 13)
            .frame(minHeight: 36)
            .background(Color.card, in: Capsule())
        }
        .accessibilityLabel("\(batch.title), \(batch.count) downloads\(queue.isActive(batch) ? ", running" : "")")
    }
}

private struct BatchSheet: View {
    let item: Download
    @EnvironmentObject private var session: Session
    @EnvironmentObject private var model: QueueModel
    @Environment(\.dismiss) private var dismiss
    @State private var text = ""
    @FocusState private var focused: Bool

    var body: some View {
        NavigationView {
            Form {
                Section {
                    TextField("None", text: $text).keyboardType(.numberPad).focused($focused)
                } header: {
                    Text("Batch number")
                } footer: {
                    Text(isValid ? "Lower numbers download first. Downloads without a batch go last." : "Batches go from 0 to 9999.")
                        .foregroundColor(isValid ? .secondary : .red)
                }
                let known = model.queue.batches.compactMap(\.target)
                if !known.isEmpty {
                    Section("In use") {
                        ForEach(known, id: \.self) { number in
                            Button("Batch \(number)") { save(number) }.foregroundColor(.primary)
                        }
                    }
                }
            }
            .navigationTitle("Batch")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) { Button("Save") { save(Int(text)) }.disabled(!isValid) }
            }
        }
        .navigationViewStyle(.stack)
        .onAppear {
            text = item.batch.map(String.init) ?? ""
            focused = true
        }
    }

    private var isValid: Bool { text.isEmpty || Int(text).map { (0...9999).contains($0) } == true }

    private func save(_ batch: Int?) {
        if batch != item.batch { session.setBatch(item, batch) }
        dismiss()
    }
}

private struct CancelDialog: ViewModifier {
    @Binding var item: Download?
    @EnvironmentObject private var session: Session
    /// Holds the wording still while the dialog animates away.
    @State private var last: Download?

    func body(content: Content) -> some View {
        content
            .onChange(of: item) { if let item = $0 { last = item } }
            .confirmationDialog(
                last?.name ?? "Cancel download?",
                isPresented: Binding(get: { item != nil }, set: { if !$0 { item = nil } }),
                titleVisibility: .visible,
                presenting: item
            ) { item in
                Button("Cancel and delete files", role: .destructive) { session.cancel(item, deleteFiles: true) }
                Button("Cancel and keep files") { session.cancel(item, deleteFiles: false) }
                Button("Keep downloading", role: .cancel) {}
            } message: { item in
                Text("\(Format.bytes(item.completed)) downloaded so far.")
            }
    }
}

extension View {
    func cancelDialog(_ item: Binding<Download?>) -> some View { modifier(CancelDialog(item: item)) }
}

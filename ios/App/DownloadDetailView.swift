import SwiftUI

struct DownloadDetailView: View {
    let gid: String
    let name: String

    @EnvironmentObject private var session: Session
    @EnvironmentObject private var model: QueueModel
    @EnvironmentObject private var history: HistoryModel
    @EnvironmentObject private var config: ConfigModel
    @State private var projection: ProjectionReply.Projection?
    @State private var cancelling: Download?

    private var live: Download? { model.items.first { $0.gid == gid } }
    /// Finishing while on screen moves a download to the history.
    private var item: Download? { live ?? history.items.first { $0.gid == gid } }

    var body: some View {
        List {
            if let item = item {
                Section { summary(item) }
                if let error = item.error { Section { Notice(text: error) } }
                if live != nil, let projection = projection, projection.phases.count > 1 {
                    ProjectionSection(projection: projection)
                }
                facts(item)
                if let torrent = config.torrents.downloads.first(where: { $0.gid == gid }) { files(torrent) }
            }
        }
        .listStyle(.insetGrouped)
        .overlay {
            if item == nil { Placeholder(icon: "tray", title: "No longer here", detail: name) {} }
        }
        .navigationTitle("Download")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            if let item = live { Menu { DownloadActions(item: item) } label: { Image(systemName: "ellipsis.circle") } }
        }
        .cancelDialog($cancelling)
        .task(id: live != nil) { await followProjection() }
    }

    private func summary(_ item: Download) -> some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(item.name).font(.headline).fixedSize(horizontal: false, vertical: true)
            HStack(alignment: .firstTextBaseline) {
                Text(Format.percent(item.status == .complete ? 1 : item.progress))
                    .font(.system(size: 40, weight: .bold, design: .rounded)).monospacedDigit()
                Spacer()
                VStack(alignment: .trailing, spacing: 2) {
                    Text(item.speed > 0 ? Format.speed(item.speed) : item.statusText)
                        .foregroundColor(item.tint).fontWeight(.semibold)
                    if let left = Format.duration(model.eta[gid]) { Text("\(left) left").foregroundColor(.secondary) }
                }
                .font(.subheadline).monospacedDigit()
            }
            ProgressView(value: item.status == .complete ? 1 : item.progress).tint(item.tint)
            if item.status == .active { Sparkline(values: model.samples[gid] ?? []).frame(height: 44) }
            if live != nil {
                HStack(spacing: 10) {
                    Button { session.toggle(item) } label: {
                        Label(model.pending[gid] ?? (item.canResume ? "Resume" : "Pause"),
                              systemImage: item.canResume ? "play.fill" : "pause.fill")
                            .frame(maxWidth: .infinity)
                    }
                    .tint(.primary)
                    Button(role: .destructive) { cancelling = item } label: {
                        Label("Cancel", systemImage: "xmark").frame(maxWidth: .infinity)
                    }
                    .tint(.red)
                }
                .buttonStyle(.bordered)
                .controlSize(.large)
                .font(.subheadline.weight(.semibold))
                .disabled(model.pending[gid] != nil)
            }
        }
        .padding(.vertical, 8)
    }

    private func facts(_ item: Download) -> some View {
        Section {
            Detail("Downloaded", item.total > 0
                ? "\(Format.bytes(item.completed)) of \(Format.bytes(item.total))" : Format.bytes(item.completed))
            if live != nil { Detail("Batch", item.batch.map(String.init) ?? "None") }
            if item.uploadSpeed > 0 { Detail("Uploading", Format.speed(item.uploadSpeed)) }
            if let connections = item.connections, item.status == .active {
                Detail(item.isTorrent ? "Peers" : "Connections",
                       item.seeders.map { "\(connections), \($0) seeding" } ?? "\(connections)")
            }
            if let path = item.path { Detail("Saved to", path) }
            if let source = item.source { Detail("Link", source) }
            if let hash = item.infoHash { Detail("Info hash", hash) }
            Detail("ID", item.gid)
        }
    }

    private func files(_ torrent: Torrents.Item) -> some View {
        Section {
            ForEach(torrent.files, id: \.name) { file in
                VStack(alignment: .leading, spacing: 5) {
                    Text(file.name).font(.subheadline).lineLimit(2).truncationMode(.middle)
                    ProgressView(value: file.length > 0 ? min(1, Double(file.completed) / Double(file.length)) : 0).tint(.flow)
                    Text("\(Format.bytes(file.completed)) of \(Format.bytes(file.length))\(file.included ? "" : " · skipped")")
                        .font(.footnote).foregroundColor(.secondary).monospacedDigit()
                }
                .padding(.vertical, 2)
            }
        } header: {
            Text("\(torrent.files.count) files")
        } footer: {
            Text("\(torrent.livePeers) peers connected, \(torrent.seenPeers) seen\(torrent.sequential ? ". Downloading in order." : ".")")
        }
    }

    private func followProjection() async {
        guard live != nil else { return }
        while !Task.isCancelled {
            if session.link == .live, let reply = try? await session.api?.projection(gid: gid) {
                projection = reply.projection
            }
            try? await Task.sleep(nanoseconds: 5_000_000_000)
        }
    }
}

/// How the schedule and the queue are expected to change this download's speed.
private struct ProjectionSection: View {
    let projection: ProjectionReply.Projection
    @State private var opened = Date()

    var body: some View {
        Section {
            ForEach(Array(projection.phases.prefix(6).enumerated()), id: \.offset) { index, phase in
                HStack {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(index == 0 ? "Now" : clock(phase.start)).font(.subheadline.weight(.medium))
                        Text(reason(phase)).font(.footnote).foregroundColor(.secondary).lineLimit(1)
                    }
                    Spacer()
                    Text(Format.speed(Int64(phase.speed))).font(.subheadline).foregroundColor(.secondary)
                }
                .monospacedDigit()
            }
        } header: {
            Text("What to expect")
        } footer: {
            Text("Should finish around \(clock(projection.eta)).")
        }
    }

    private func clock(_ offset: Double) -> String {
        let date = Date().addingTimeInterval(offset)
        let style: Date.FormatStyle = Calendar.current.isDateInToday(date)
            ? .dateTime.hour().minute() : .dateTime.weekday().hour().minute()
        return date.formatted(style)
    }

    private func reason(_ phase: ProjectionReply.Phase) -> String {
        switch phase.end {
        case "done": return "Until it finishes"
        case "peer": return "Until \(phase.finishedPeer ?? "another download") finishes"
        default: return "Until the schedule changes"
        }
    }
}

import SwiftUI

struct DownloadDetailView: View {
    let gid: String
    let name: String

    @EnvironmentObject private var session: Session
    @EnvironmentObject private var model: QueueModel
    @EnvironmentObject private var history: HistoryModel
    @EnvironmentObject private var config: ConfigModel
    @State private var cancelling: Download?

    private var live: Download? { model.items.first { $0.gid == gid } }
    /// Finishing while on screen moves a download to the history.
    private var item: Download? { live ?? history.items.first { $0.gid == gid } }

    var body: some View {
        List {
            if let item = item {
                Section { summary(item) }
                if let error = item.error { Section { Notice(text: error) } }
                if live != nil { ForecastSection(gid: gid) }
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
}

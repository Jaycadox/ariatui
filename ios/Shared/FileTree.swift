import SwiftUI

/// A folder or file in a torrent, as one row of a tree.
private struct FileNode: Identifiable {
    let id: String
    let name: String
    let depth: Int
    let isFolder: Bool
    var files: [TorrentFile]

    var bytes: Int64 { files.reduce(0) { $0 + $1.bytes } }
    var progress: Double {
        let bytes = self.bytes
        guard bytes > 0 else { return 1 }
        return files.reduce(0) { $0 + Double($1.bytes) * ($1.progress ?? 0) } / Double(bytes)
    }
    var chosen: Int { files.filter { $0.priority != 0 }.count }
    var priority: Int? { Set(files.map(\.priority)).count == 1 ? files.first?.priority : nil }

    /// Rows in order, leaving out what is inside closed folders.
    static func rows(_ files: [TorrentFile], closed: Set<String>) -> [FileNode] {
        var rows: [FileNode] = []
        var folders: [String: Int] = [:]
        let sorted = files.sorted { $0.path.localizedStandardCompare($1.path) == .orderedAscending }
        for file in sorted {
            let parts = file.path.components(separatedBy: "/")
            var path = ""
            var hidden = false
            for (depth, name) in parts.dropLast().enumerated() {
                path += (path.isEmpty ? "" : "/") + name
                if hidden { break }
                if let row = folders[path] {
                    rows[row].files.append(file)
                } else {
                    folders[path] = rows.count
                    rows.append(FileNode(id: path, name: name, depth: depth, isFolder: true, files: [file]))
                }
                hidden = closed.contains(path)
            }
            if !hidden {
                rows.append(FileNode(id: "#\(file.index)", name: parts.last ?? "", depth: parts.count - 1, isFolder: false, files: [file]))
            }
        }
        return rows
    }
}

enum FilePriority: Int, CaseIterable {
    case first = 7, high = 6, normal = 1, skip = 0

    var title: String {
        switch self {
        case .first: return "Download first"
        case .high: return "High priority"
        case .normal: return "Normal"
        case .skip: return "Skip"
        }
    }

    var icon: String {
        switch self {
        case .first: return "bolt.fill"
        case .high: return "arrow.up"
        case .normal: return "checkmark"
        case .skip: return "slash.circle"
        }
    }
}

/// Rows for a torrent's files: tap to choose or skip, hold to prioritise.
struct FileTreeRows: View {
    let files: [TorrentFile]
    let setPriority: ([Int], Int) -> Void
    var rename: ((TorrentFile) -> Void)?
    @State private var closed: Set<String> = []

    var body: some View {
        ForEach(FileNode.rows(files, closed: closed)) { node in row(node) }
    }

    private func row(_ node: FileNode) -> some View {
        HStack(spacing: 12) {
            Button { toggle(node) } label: {
                Image(systemName: node.chosen == 0 ? "circle" : node.chosen == node.files.count ? "checkmark.circle.fill" : "minus.circle.fill")
                    .font(.title3)
                    .foregroundColor(node.chosen == 0 ? Color(.tertiaryLabel) : .flow)
                    .contentShape(Rectangle().inset(by: -10))
            }
            .buttonStyle(.borderless)
            .accessibilityLabel(node.chosen == node.files.count ? "Skip \(node.name)" : "Download \(node.name)")
            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 6) {
                    if node.isFolder { Image(systemName: "folder.fill").font(.footnote).foregroundColor(.secondary) }
                    Text(node.name).font(.subheadline.weight(node.isFolder ? .semibold : .regular)).lineLimit(2).truncationMode(.middle)
                }
                HStack(spacing: 8) {
                    Text(Format.bytes(node.bytes))
                    if node.files.first?.progress != nil, node.chosen > 0 { Text(Format.percent(node.progress)) }
                    if let mark = mark(node) { Text(mark.0).foregroundColor(mark.1) }
                }
                .font(.footnote).foregroundColor(.secondary).monospacedDigit()
                if node.files.first?.progress != nil, node.chosen > 0, node.progress < 1 {
                    ProgressView(value: node.progress).tint(.flow)
                }
            }
            .opacity(node.chosen == 0 ? 0.5 : 1)
            Spacer(minLength: 0)
            if node.isFolder {
                Image(systemName: "chevron.right").font(.footnote.weight(.semibold)).foregroundColor(Color(.tertiaryLabel))
                    .rotationEffect(.degrees(closed.contains(node.id) ? 0 : 90))
            }
        }
        .padding(.leading, CGFloat(min(node.depth, 5)) * 18)
        .padding(.vertical, 2)
        .contentShape(Rectangle())
        .onTapGesture {
            guard node.isFolder else { return toggle(node) }
            withAnimation { if closed.remove(node.id) == nil { closed.insert(node.id) } }
        }
        .contextMenu {
            ForEach(FilePriority.allCases, id: \.self) { priority in
                Button { setPriority(node.files.map(\.index), priority.rawValue) } label: { Label(priority.title, systemImage: priority.icon) }
            }
            if let rename = rename, !node.isFolder, let file = node.files.first {
                Button { rename(file) } label: { Label("Rename…", systemImage: "pencil") }
            }
        }
        .accessibilityElement(children: .combine)
    }

    private func toggle(_ node: FileNode) {
        UISelectionFeedbackGenerator().selectionChanged()
        setPriority(node.files.map(\.index), node.chosen == node.files.count ? 0 : 1)
    }

    private func mark(_ node: FileNode) -> (String, Color)? {
        switch node.priority.flatMap(FilePriority.init) {
        case .first: return ("First", .orange)
        case .high: return ("High", .flow)
        case .skip: return ("Skipped", .secondary)
        default: return nil
        }
    }
}

/// Quick picks for torrents with many files.
struct FilePicks: View {
    let files: [TorrentFile]
    let setPriority: ([Int], Int) -> Void

    private static let video = ["mkv", "mp4", "avi", "mov", "webm", "m4v", "ts"]
    private static let audio = ["mp3", "flac", "m4a", "m4b", "ogg", "opus", "wav"]

    var body: some View {
        Menu {
            Button("Everything") { setPriority(files.map(\.index), 1) }
            if has(Self.video) { Button("Only videos") { only { Self.kind($0, Self.video) } } }
            if has(Self.audio) { Button("Only audio") { only { Self.kind($0, Self.audio) } } }
            Button("Only the largest file") {
                let largest = files.max { $0.bytes < $1.bytes }
                only { $0.index == largest?.index }
            }
            Button("Nothing") { setPriority(files.map(\.index), 0) }
        } label: {
            Text("Select").font(.footnote.weight(.semibold))
        }
        .textCase(nil)
    }

    private static func kind(_ file: TorrentFile, _ types: [String]) -> Bool {
        types.contains((file.path as NSString).pathExtension.lowercased())
    }

    private func has(_ types: [String]) -> Bool { files.contains { Self.kind($0, types) } }

    private func only(_ keep: (TorrentFile) -> Bool) {
        let off = files.filter { !keep($0) }.map(\.index)
        setPriority(files.filter(keep).map(\.index), 1)
        if !off.isEmpty { setPriority(off, 0) }
    }
}

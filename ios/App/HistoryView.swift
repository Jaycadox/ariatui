import SwiftUI

struct HistoryView: View {
    enum Filter: String, CaseIterable {
        case all = "All", complete = "Complete", error = "Failed", removed = "Removed"

        func includes(_ item: Download) -> Bool {
            switch self {
            case .all: return true
            case .complete: return item.status == .complete
            case .error: return item.status == .error
            case .removed: return item.status == .removed
            }
        }
    }

    enum Sort: String, CaseIterable {
        case recent = "Most recent", name = "Name", size = "Size"
    }

    @EnvironmentObject private var session: Session
    @EnvironmentObject private var model: HistoryModel
    @State private var filter = Filter.all
    @AppStorage("history.sort") private var sort = Sort.recent
    @State private var search = ""
    @State private var confirmsClear = false

    var body: some View {
        NavigationView {
            // One pass over a history that can hold hundreds of entries.
            let items = visible
            List {
                if !model.items.isEmpty {
                    Section {
                        ForEach(items) { item in
                            NavigationLink { DownloadDetailView(gid: item.gid, name: item.name) } label: { HistoryRow(item: item) }
                                .swipeActions {
                                    Button { forget(item) } label: { Label("Remove", systemImage: "trash") }.tint(.red)
                                    if item.source != nil {
                                        Button { again(item) } label: { Label("Again", systemImage: "arrow.clockwise") }.tint(.blue)
                                    }
                                }
                                .contextMenu { actions(item) }
                        }
                    } header: {
                        Picker("Show", selection: $filter) {
                            ForEach(Filter.allCases, id: \.self) { Text($0.rawValue).tag($0) }
                        }
                        .pickerStyle(.segmented)
                        .textCase(nil)
                        .listRowInsets(EdgeInsets(top: 0, leading: 0, bottom: 12, trailing: 0))
                    }
                }
            }
            .listStyle(.insetGrouped)
            .searchable(text: $search, prompt: "Name, link or folder")
            .refreshable { await session.refresh() }
            .overlay {
                if !session.hasState {
                    ConnectionPlaceholder()
                } else if model.items.isEmpty {
                    Placeholder(icon: "clock", title: "No history yet", detail: "Finished and failed downloads show up here.") {}
                } else if items.isEmpty {
                    Placeholder(icon: "magnifyingglass", title: "No matches", detail: "") {}
                }
            }
            .deviceTitle("History")
            .toolbar {
                Menu {
                    Picker("Sort by", selection: $sort) { ForEach(Sort.allCases, id: \.self) { Text($0.rawValue).tag($0) } }
                    Button(role: .destructive) { confirmsClear = true } label: { Label("Clear history…", systemImage: "trash") }
                } label: { Image(systemName: "ellipsis.circle") }
                .accessibilityLabel("History options")
                .disabled(model.items.isEmpty)
            }
            .confirmationDialog("Clear history?", isPresented: $confirmsClear, titleVisibility: .visible) {
                Button("Clear \(model.items.count) entries", role: .destructive) { session.run("purge_history", done: "History cleared") }
            } message: { Text("Downloaded files stay where they are.") }
        }
        .navigationViewStyle(.stack)
    }

    private var visible: [Download] {
        let needle = search.trimmingCharacters(in: .whitespaces)
        let items = model.items.filter { filter.includes($0) && (needle.isEmpty || $0.matches(needle)) }
        switch sort {
        case .recent: return items
        case .name: return items.sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
        case .size: return items.sorted { $0.total > $1.total }
        }
    }

    @ViewBuilder private func actions(_ item: Download) -> some View {
        if let source = item.source {
            Button { again(item) } label: { Label("Download again", systemImage: "arrow.clockwise") }
            Button {
                UIPasteboard.general.string = source
                session.toast = Toast(text: "Link copied")
            } label: { Label("Copy link", systemImage: "link") }
        }
        Button(role: .destructive) { forget(item) } label: { Label("Remove from history", systemImage: "trash") }
    }

    private func again(_ item: Download) {
        guard let source = item.source else { return }
        var params: [String: Any] = ["url": source]
        // Torrents name themselves; the daemon rejects a chosen name.
        if !item.isTorrent { params["filename"] = item.name }
        session.run("add_download", params, done: "Added \(item.name)")
    }

    private func forget(_ item: Download) { session.run("remove_history", ["gid": item.gid]) }
}

private struct HistoryRow: View {
    let item: Download

    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: icon).font(.title3).foregroundColor(item.tint).frame(width: 26)
            VStack(alignment: .leading, spacing: 3) {
                Text(item.name).font(.subheadline.weight(.medium)).lineLimit(2).truncationMode(.middle)
                Text(detail).font(.footnote).foregroundColor(.secondary).lineLimit(1)
            }
        }
        .padding(.vertical, 3)
    }

    private var icon: String {
        switch item.status {
        case .complete: return "checkmark.circle.fill"
        case .error: return "exclamationmark.circle.fill"
        default: return "minus.circle.fill"
        }
    }

    private var detail: String {
        if let error = item.error { return error }
        return item.total > 0 ? "\(item.statusText) · \(Format.bytes(item.total))" : item.statusText
    }
}

import SwiftUI

/// Everything the add form collects, and the requests it turns into.
@MainActor
final class AddModel: ObservableObject {
    enum Check: Equatable {
        case idle, checking
        case ready(ResolvedLink)
        case failed(APIError)
    }

    enum Sending: Equatable {
        case idle, busy
        case sent(String)
        case failed(String)
    }

    @Published var text = ""
    @Published var device: Device? {
        didSet {
            guard device?.id != oldValue?.id else { return }
            if batch.isEmpty || batch == oldValue?.defaultBatch.map(String.init) {
                batch = device?.defaultBatch.map(String.init) ?? ""
            }
            // Folders belong to the machine they are on.
            folder = ""
            folders = []
        }
    }
    @Published var name = "" { didSet { nameIsEdited = name != suggestedName } }
    @Published var folder = ""
    @Published var batch = ""
    @Published var paused = false
    @Published var connections = 0
    @Published var limit: Int64?
    @Published var referer = ""
    @Published var userAgent = ""
    @Published var checksum = ""
    @Published var headers = ""
    @Published var otherOptions = ""

    @Published private(set) var check = Check.idle
    @Published private(set) var destination: DestinationPreview?
    @Published private(set) var folders: [FoldersPreview.Folder] = []
    @Published private(set) var sending = Sending.idle

    private var suggestedName = ""
    private var nameIsEdited = false
    /// Sent with each link, so trying again after a lost reply can't add twice.
    private var keys: [String: String] = [:]

    init(text: String = "", device: Device?) {
        self.text = text
        self.device = device
        batch = device?.defaultBatch.map(String.init) ?? ""
    }

    var links: [String] { Links.find(in: text) }

    var resolved: ResolvedLink? {
        if case .ready(let link) = check { return link }
        return nil
    }

    var batchIsValid: Bool {
        batch.isEmpty || Int(batch).map { (0...9999).contains($0) } == true
    }

    /// Sending doesn't wait for the preview: the daemon resolves links too.
    var canSend: Bool {
        guard device != nil, !links.isEmpty, batchIsValid, sending != .busy else { return false }
        if links.count == 1, case .failed(let error) = check, error.kind != .unreachable { return false }
        return destination?.error == nil && destination?.nameError == nil
    }

    // MARK: Previews

    /// What the previews depend on; a change restarts them.
    var linkKey: String { "\(device?.url.absoluteString ?? "") \(links.count == 1 ? links[0] : "")" }
    var destinationKey: String { [linkKey, name, folder, "\(resolved != nil)"].joined(separator: "\n") }

    func checkLink() async {
        guard let device = device, links.count == 1, let link = links.first else {
            check = .idle
            return
        }
        check = .checking
        do {
            // Let typing settle first.
            try await Task.sleep(nanoseconds: 250_000_000)
            let preview: LinkPreview = try await API(device: device).preview("link", ["url": link])
            try Task.checkCancellation()
            guard let resolved = preview.resolved else {
                check = .failed(APIError(kind: .rejected, message: preview.error ?? "That link doesn't work."))
                return
            }
            let keepsName = nameIsEdited && !name.isEmpty
            suggestedName = resolved.candidates.first?.name ?? ""
            if !keepsName { name = suggestedName }
            check = .ready(resolved)
        } catch let error as APIError {
            check = .failed(error)
        } catch {}
    }

    func checkDestination() async {
        guard let device = device, resolved != nil else {
            destination = nil
            return
        }
        do {
            try await Task.sleep(nanoseconds: 120_000_000)
            var fields: [String: Any] = ["name": name.isEmpty ? suggestedName : name]
            if !folder.isEmpty { fields["directory"] = folder }
            let preview: DestinationPreview = try await API(device: device).preview("destination", fields)
            try Task.checkCancellation()
            destination = preview
        } catch {}
    }

    func loadFolders() async {
        guard let device = device,
              let preview: FoldersPreview = try? await API(device: device).preview("directories")
        else { return }
        folders = preview.directories
    }

    // MARK: Sending

    func send() async {
        guard let device = device, canSend else { return }
        let links = self.links
        sending = .busy
        var added = 0
        do {
            let options = try self.options()
            var last = ""
            for link in links {
                let key = keys[link] ?? UUID().uuidString
                keys[link] = key
                var params: [String: Any] = ["url": link, "paused": paused, "idempotency_key": key]
                if let batch = Int(batch) { params["batch"] = batch }
                if !folder.isEmpty { params["directory"] = folder }
                if links.count == 1, resolved?.isFile != false, !name.isEmpty { params["filename"] = name }
                if resolved?.isFile != false, !options.isEmpty { params["options"] = options }
                last = try await API(device: device).add(params).name
                added += 1
            }
            sending = .sent(added == 1 ? last : "\(added) downloads")
        } catch {
            let message = error.localizedDescription
            sending = .failed(added > 0 ? "Added \(added) of \(links.count). \(message)" : message)
        }
    }

    /// The advanced fields as aria2 options, the way the CLI maps its flags.
    func options() throws -> [String: String] {
        func lines(_ text: String) -> [String] {
            text.components(separatedBy: .newlines)
                .map { $0.trimmingCharacters(in: .whitespaces) }
                .filter { !$0.isEmpty }
        }
        var options: [String: String] = [:]
        let headers = lines(self.headers)
        if let bad = headers.first(where: { !$0.contains(":") }) {
            throw APIError(kind: .rejected, message: "The header “\(bad)” needs a colon, like “Name: value”.")
        }
        if !headers.isEmpty { options["header"] = headers.joined(separator: "\n") }
        for (key, value) in [("referer", referer), ("user-agent", userAgent), ("checksum", checksum)] {
            let value = value.trimmingCharacters(in: .whitespaces)
            if !value.isEmpty { options[key] = value }
        }
        if connections > 0 {
            options["max-connection-per-server"] = String(connections)
            options["split"] = String(connections)
        }
        if let limit = limit { options["max-download-limit"] = String(limit) }
        for line in lines(otherOptions) {
            guard let equals = line.firstIndex(of: "="), equals != line.startIndex else {
                throw APIError(kind: .rejected, message: "The option “\(line)” must look like “name=value”.")
            }
            options[String(line[..<equals])] = String(line[line.index(after: equals)...])
        }
        return options
    }
}

struct AddForm: View {
    @ObservedObject var model: AddModel
    let devices: [Device]
    /// Off in the share sheet, where the link is already known.
    var editsLink = true

    @State private var showsOptions = false
    @FocusState private var linkFocused: Bool

    var body: some View {
        Form {
            if editsLink { linkSection } else { sharedLinkSection }
            fileSection
            Section {
                if devices.count > 1 { devicePicker }
                folderRow
                batchRow
            } footer: {
                FieldFooter(
                    text: model.destination?.exists == false ? "This folder will be created." : nil,
                    error: model.batchIsValid ? nil : "Batches go from 0 to 9999."
                )
            }
            optionsSection
        }
        .safeAreaInset(edge: .bottom) { footer }
        .task(id: model.linkKey) { await model.checkLink() }
        .task(id: model.destinationKey) { await model.checkDestination() }
        .task(id: model.device?.id) { await model.loadFolders() }
        .onAppear { linkFocused = editsLink && model.text.isEmpty }
    }

    // MARK: Link

    private var linkSection: some View {
        Section {
            HStack {
                TextField("Link or magnet", text: $model.text)
                    .verbatimInput()
                    .keyboardType(.URL)
                    .focused($linkFocused)
                    .submitLabel(.done)
                if model.text.isEmpty {
                    pasteButton
                } else {
                    Button { model.text = "" } label: {
                        Image(systemName: "xmark.circle.fill").foregroundColor(Color(.tertiaryLabel))
                    }
                    .buttonStyle(.borderless)
                    .accessibilityLabel("Clear link")
                }
            }
        } footer: {
            FieldFooter(text: "Separate several links with spaces to add them all.")
        }
    }

    @ViewBuilder private var pasteButton: some View {
        // The system button pastes without asking for permission each time.
        if #available(iOS 16, *) {
            PasteButton(payloadType: String.self) { strings in
                Task { @MainActor in paste(strings.joined(separator: " ")) }
            }
            .labelStyle(.titleOnly)
            .buttonBorderShape(.capsule)
            .tint(.primary)
        } else {
            Button("Paste") { paste(UIPasteboard.general.string ?? "") }
                .buttonStyle(.borderless)
                .font(.body.weight(.medium))
        }
    }

    private func paste(_ text: String) {
        model.text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        linkFocused = false
    }

    private var sharedLinkSection: some View {
        Section {
            ForEach(model.links.prefix(5), id: \.self) { link in
                Text(link).font(.subheadline).foregroundColor(.secondary).lineLimit(2).truncationMode(.middle)
            }
            if model.links.count > 5 { Text("and \(model.links.count - 5) more").foregroundColor(.secondary) }
        }
    }

    // MARK: File

    @ViewBuilder private var fileSection: some View {
        if model.links.count > 1 {
            if editsLink {
                Section { Label("\(model.links.count) links", systemImage: "square.stack.3d.up") }
            }
        } else if !model.links.isEmpty {
            switch model.check {
            case .idle, .checking:
                Section {
                    HStack(spacing: 10) {
                        ProgressView()
                        Text("Checking the link…").foregroundColor(.secondary)
                    }
                }
            case .failed(let error):
                Section { Notice(text: error.message) }
            case .ready(let link):
                Section {
                    if link.isFile {
                        TextField("File name", text: $model.name).verbatimInput()
                        if link.candidates.count > 1 { nameChoices(link) }
                    } else {
                        Text(link.candidates.first?.name ?? "Torrent").lineLimit(3)
                    }
                    if let warning = link.warning { Notice(text: warning, tint: .orange) }
                } header: {
                    Text(link.isFile ? "Save as" : "Torrent")
                } footer: {
                    FieldFooter(text: link.total.map(Format.bytes), error: model.destination?.nameError)
                }
            }
        }
    }

    private func nameChoices(_ link: ResolvedLink) -> some View {
        Menu {
            ForEach(link.candidates, id: \.name) { candidate in
                Button { model.name = candidate.name } label: {
                    Text(candidate.name)
                    Text(candidate.label)
                }
            }
        } label: {
            Label("Other names", systemImage: "text.badge.checkmark").font(.subheadline)
        }
    }

    // MARK: Where

    private var devicePicker: some View {
        MenuRow(selection: Binding(
            get: { model.device?.id },
            set: { id in model.device = devices.first { $0.id == id } }
        )) {
            ForEach(devices) { Text($0.name).tag(Optional($0.id)) }
        } title: { Text("Device") }
    }

    private var folderRow: some View {
        NavigationLink {
            FolderPicker(folder: $model.folder, folders: model.folders)
        } label: {
            HStack(spacing: 16) {
                Text("Folder")
                Spacer(minLength: 0)
                Text(folderText).foregroundColor(model.destination?.error == nil ? .secondary : .red)
                    .lineLimit(1).truncationMode(.head)
            }
        }
    }

    private var folderText: String {
        model.destination?.error ?? model.destination?.directory ?? (model.folder.isEmpty ? "Automatic" : model.folder)
    }

    private var batchRow: some View {
        HStack {
            Text("Batch")
            TextField("None", text: $model.batch)
                .keyboardType(.numberPad)
                .multilineTextAlignment(.trailing)
        }
    }

    // MARK: Options

    private var optionsSection: some View {
        Section {
            DisclosureGroup("More options", isExpanded: $showsOptions) {
                Toggle("Add paused", isOn: $model.paused).tint(.flow)
                if model.resolved?.isFile != false {
                    MenuRow(selection: $model.connections) {
                        Text("Automatic").tag(0)
                        ForEach([1, 2, 4, 8, 16], id: \.self) { Text("\($0)").tag($0) }
                    } title: { Text("Connections") }
                    LimitRow(title: "Speed limit", limit: $model.limit)
                    TextField("Referer", text: $model.referer).verbatimInput().keyboardType(.URL)
                    TextField("User agent", text: $model.userAgent).verbatimInput()
                    TextField("Checksum, like sha-256=…", text: $model.checksum).verbatimInput()
                    LinesField(title: "Headers, one per line", text: $model.headers)
                    LinesField(title: "aria2 options, name=value", text: $model.otherOptions)
                }
            }
        }
    }

    private var footer: some View {
        VStack(spacing: 10) {
            if case .failed(let message) = model.sending { Notice(text: message) }
            Button { Task { await model.send() } } label: {
                if model.sending == .busy {
                    ProgressView().tint(Color(.systemBackground))
                } else {
                    Text(model.links.count > 1 ? "Download \(model.links.count) files" : "Download")
                }
            }
            .buttonStyle(PrimaryButtonStyle())
            .disabled(!model.canSend)
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 10)
        .background(.bar)
    }
}

/// A few lines of verbatim text, with a placeholder.
private struct LinesField: View {
    let title: String
    @Binding var text: String

    var body: some View {
        TextEditor(text: $text)
            .verbatimInput()
            .frame(minHeight: 60)
            .overlay(alignment: .topLeading) {
                if text.isEmpty {
                    Text(title).foregroundColor(Color(.placeholderText))
                        .padding(.top, 8).padding(.leading, 4).allowsHitTesting(false)
                }
            }
            .padding(.leading, -4)
            .accessibilityLabel(title)
    }
}

struct FolderPicker: View {
    @Binding var folder: String
    let folders: [FoldersPreview.Folder]
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        List {
            Section {
                row("Automatic", detail: "Chosen by the folder rules", isOn: folder.isEmpty) { folder = "" }
            }
            Section("Another folder") {
                TextField("/path/to/folder", text: $folder).verbatimInput().submitLabel(.done)
                    .onSubmit { dismiss() }
            }
            if !folders.isEmpty {
                Section("Suggestions") {
                    ForEach(folders, id: \.self) { entry in
                        row(entry.path, detail: label(entry.source), isOn: folder == entry.path) { folder = entry.path }
                    }
                }
            }
        }
        .navigationTitle("Folder")
        .navigationBarTitleDisplayMode(.inline)
    }

    private func label(_ source: String) -> String {
        switch source {
        case "default": return "Default folder"
        case "rule": return "From a folder rule"
        default: return "Used recently"
        }
    }

    private func row(_ title: String, detail: String, isOn: Bool, pick: @escaping () -> Void) -> some View {
        Button {
            pick()
            dismiss()
        } label: {
            HStack {
                VStack(alignment: .leading, spacing: 2) {
                    Text(title).foregroundColor(.primary)
                    Text(detail).font(.footnote).foregroundColor(.secondary)
                }
                Spacer()
                if isOn { Image(systemName: "checkmark").font(.body.weight(.semibold)) }
            }
        }
    }
}

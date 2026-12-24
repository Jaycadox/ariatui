import SwiftUI

struct WelcomeView: View {
    @State private var adds: AddDeviceSheet.Start?

    var body: some View {
        VStack(spacing: 12) {
            Spacer()
            Image("Mark").resizable().frame(width: 84, height: 84)
                .clipShape(RoundedRectangle(cornerRadius: 19, style: .continuous))
                .shadow(color: .black.opacity(0.15), radius: 14, y: 6)
                .padding(.bottom, 14)
            Text("Download to your other devices").font(.title2.weight(.bold))
            Text("Send links from this phone to a computer running AriaTUI, and keep an eye on them from here.")
                .foregroundColor(.secondary)
            Spacer()
            Button { adds = .scan } label: { Label("Scan pairing code", systemImage: "qrcode.viewfinder") }
                .buttonStyle(PrimaryButtonStyle())
            Button("Enter an address instead") { adds = .type }.font(.body.weight(.medium)).frame(minHeight: 44)
        }
        .multilineTextAlignment(.center)
        .padding(.horizontal, 24)
        .padding(.bottom, 12)
        .frame(maxWidth: 480)
        .frame(maxWidth: .infinity)
        .background(Color(.systemGroupedBackground).ignoresSafeArea())
        .sheet(item: $adds) { AddDeviceSheet(start: $0).tint(.primary) }
    }
}

struct DevicesView: View {
    @EnvironmentObject private var store: DeviceStore
    @EnvironmentObject private var session: Session
    @State private var adds: AddDeviceSheet.Start?

    var body: some View {
        List {
            Section {
                ForEach(store.devices) { device in
                    NavigationLink { EditDeviceView(device: device) } label: { DeviceRow(device: device) }
                }
                .onDelete { $0.map { store.devices[$0] }.forEach(session.forget) }
                .onMove(perform: store.move)
            }
            Section {
                Button { adds = .scan } label: { Label("Scan pairing code", systemImage: "qrcode.viewfinder") }
                Button { adds = .type } label: { Label("Enter address", systemImage: "keyboard") }
            } footer: {
                PairingHelp()
            }
        }
        .navigationTitle("Devices")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar { if store.devices.count > 1 { EditButton() } }
        .sheet(item: $adds) { AddDeviceSheet(start: $0).tint(.primary) }
    }
}

private struct PairingHelp: View {
    var body: some View {
        Text("On the computer, choose Pair a phone in the web UI, press P on the Web UI tab in the terminal app, or run “ariatui web pair”.")
    }
}

private struct DeviceRow: View {
    let device: Device
    @EnvironmentObject private var store: DeviceStore
    @State private var status: Result<Client, APIError>?

    var body: some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(device.name).fontWeight(.medium)
                Text(detail).font(.footnote).foregroundColor(.secondary).lineLimit(1).truncationMode(.middle)
            }
            Spacer()
            switch status {
            case nil: ProgressView()
            case .success: Circle().fill(Color.flow).frame(width: 8, height: 8).accessibilityLabel("Reachable")
            case .failure: Circle().fill(Color.red).frame(width: 8, height: 8).accessibilityLabel("Not reachable")
            }
        }
        .task(id: device.url) {
            do {
                status = .success(try await API(device: device).whoami())
                if device.name == Device.unnamed, let identity = try? await API(device: device).identity() {
                    store.learn(device.id, name: identity.name, machine: identity.machine)
                }
            } catch let error as APIError {
                status = .failure(error)
            } catch {}
        }
    }

    private var detail: String {
        if case .failure(let error) = status, error.kind == .forbidden { return "Doesn't let this phone in" }
        return device.route
    }
}

private struct EditDeviceView: View {
    let device: Device
    @EnvironmentObject private var store: DeviceStore
    @EnvironmentObject private var session: Session
    @Environment(\.dismiss) private var dismiss
    @State private var name: String
    @State private var address: String
    @State private var batch: String
    @State private var confirmsRemoval = false

    init(device: Device) {
        self.device = device
        _name = State(initialValue: device.name)
        _address = State(initialValue: device.url.absoluteString)
        _batch = State(initialValue: device.defaultBatch.map(String.init) ?? "")
    }

    var body: some View {
        Form {
            Section("Name") { TextField("Name", text: $name) }
            Section {
                TextField("Address", text: $address).verbatimInput().keyboardType(.URL)
            } header: {
                Text("Address")
            } footer: {
                FieldFooter(text: nil, error: Address.parse(address) == nil ? "That isn't an address." : nil)
            }
            Section {
                HStack {
                    Text("Default batch")
                    TextField("None", text: $batch).keyboardType(.numberPad).multilineTextAlignment(.trailing)
                }
            } footer: {
                Text("Filled in for new downloads to this device.")
            }
            Section { Button("Remove device", role: .destructive) { confirmsRemoval = true } }
        }
        .navigationTitle(device.name)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .confirmationAction) { Button("Save", action: save).disabled(edited == nil) }
        }
        .confirmationDialog("Remove \(device.name)?", isPresented: $confirmsRemoval, titleVisibility: .visible) {
            Button("Remove", role: .destructive) {
                dismiss()
                session.forget(device)
            }
        } message: { Text("Its downloads carry on without this phone.") }
    }

    /// The device as typed, or nil when it's invalid or unchanged.
    private var edited: Device? {
        var edited = device
        edited.name = name.trimmingCharacters(in: .whitespaces)
        guard !edited.name.isEmpty, let url = Address.parse(address) else { return nil }
        edited.url = url
        edited.defaultBatch = Int(batch)
        guard batch.isEmpty || edited.defaultBatch.map({ (0...9999).contains($0) }) == true else { return nil }
        return edited == device ? nil : edited
    }

    private func save() {
        guard let edited = edited else { return }
        store.save(edited)
        if session.device?.id == edited.id { session.select(edited) }
        dismiss()
    }
}

/// Adds a device by scanning its code or typing its address.
struct AddDeviceSheet: View {
    enum Start: Identifiable {
        case scan, type
        var id: Self { self }
    }

    @EnvironmentObject private var store: DeviceStore
    @Environment(\.dismiss) private var dismiss
    @State private var scans: Bool
    @State private var found: PairingLink?
    @State private var address = ""

    init(start: Start) { _scans = State(initialValue: start == .scan) }

    var body: some View {
        if let found = found {
            PairSheet(link: found, store: store)
        } else {
            NavigationView {
                Group { if scans { scanner } else { form } }
                    .navigationTitle(scans ? "Scan pairing code" : "Enter address")
                    .navigationBarTitleDisplayMode(.inline)
                    .toolbar {
                        ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                        ToolbarItem(placement: .primaryAction) {
                            Button { scans.toggle() } label: { Image(systemName: scans ? "keyboard" : "qrcode.viewfinder") }
                                .accessibilityLabel(scans ? "Enter address" : "Scan code")
                        }
                    }
            }
            .navigationViewStyle(.stack)
        }
    }

    private var scanner: some View {
        VStack(spacing: 0) {
            ScannerView { code in
                guard found == nil, let link = PairingLink(code) else { return }
                UINotificationFeedbackGenerator().notificationOccurred(.success)
                found = link
            }
            .ignoresSafeArea(edges: .horizontal)
            PairingHelp().font(.subheadline).foregroundColor(.secondary).multilineTextAlignment(.center).padding(20)
        }
    }

    private var form: some View {
        Form {
            Section {
                TextField("192.168.1.5 or my-pc.tailnet.ts.net", text: $address)
                    .verbatimInput().keyboardType(.URL).submitLabel(.next).onSubmit(next)
            } footer: {
                Text("AriaTUI listens on port \(String(Address.defaultPort)) unless you changed it.")
            }
            Button("Next", action: next).disabled(link == nil)
        }
    }

    private var link: PairingLink? {
        // A pasted pairing link works here too.
        if let link = PairingLink(address) { return link }
        guard let url = Address.parse(address), let host = url.host else { return nil }
        var parts = URLComponents(string: "ariatui://pair")!
        parts.queryItems = [
            URLQueryItem(name: "name", value: Address.isIP(host) ? "" : host.components(separatedBy: ".")[0]),
            URLQueryItem(name: "url", value: url.absoluteString),
        ]
        return parts.url.flatMap { PairingLink($0) }
    }

    private func next() { found = link }
}

/// Checks a device answers, then adds it. Anything can open a pairing link,
/// so nothing is saved until the person says so.
struct PairSheet: View {
    let link: PairingLink
    @EnvironmentObject private var store: DeviceStore
    @EnvironmentObject private var session: Session
    @Environment(\.dismiss) private var dismiss
    @State private var name: String
    @State private var status: Result<Client, APIError>?
    @State private var attempt = 0
    @State private var identity: Identity?

    init(link: PairingLink, store: DeviceStore) {
        self.link = link
        let known = store.existing(for: link).flatMap { $0.name == Device.unnamed ? nil : $0.name }
        _name = State(initialValue: known ?? link.name)
    }

    /// The link, with the identifier a typed address doesn't carry.
    private var complete: PairingLink {
        var link = link
        link.machine = link.machine ?? identity?.machine
        return link
    }

    private var existing: Device? { store.existing(for: complete) }

    var body: some View {
        NavigationView {
            VStack(spacing: 0) {
                Form {
                    Section("Name") { TextField("Name", text: $name) }
                    Section {
                        Detail("Connects over", Address.route(link.url))
                        statusRow
                    } footer: {
                        if let existing = existing, existing.url != link.url {
                            Text("You already have this device, over \(existing.route). This switches it.")
                        }
                    }
                }
                Button(existing == nil ? "Add device" : "Update device", action: add)
                    .buttonStyle(PrimaryButtonStyle())
                    .disabled(name.trimmingCharacters(in: .whitespaces).isEmpty)
                    .padding(.horizontal, 16)
                    .padding(.vertical, 10)
            }
            .background(Color(.systemGroupedBackground).ignoresSafeArea())
            .navigationTitle("Pair device")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
        }
        .navigationViewStyle(.stack)
        .task(id: attempt) {
            status = nil
            let api = API(device: Device(name: link.name, url: link.url))
            do {
                status = .success(try await api.whoami())
                identity = try? await api.identity()
                if name == Device.unnamed, let identity = identity { name = identity.name }
            } catch let error as APIError {
                status = .failure(error)
            } catch {}
        }
    }

    @ViewBuilder private var statusRow: some View {
        switch status {
        case nil:
            HStack(spacing: 10) {
                ProgressView()
                Text("Checking the connection…").foregroundColor(.secondary)
            }
        case .success(let client):
            Notice(text: "Connected · \(client.via)", icon: "checkmark.circle.fill", tint: .flow)
        case .failure(let error):
            HStack {
                Notice(text: error.message)
                Spacer()
                Button("Retry") { attempt += 1 }.buttonStyle(.borderless).font(.subheadline.weight(.semibold))
            }
        }
    }

    private func add() {
        var device = store.pair(complete)
        device.name = name.trimmingCharacters(in: .whitespaces)
        store.save(device)
        UINotificationFeedbackGenerator().notificationOccurred(.success)
        session.select(device)
        dismiss()
    }
}

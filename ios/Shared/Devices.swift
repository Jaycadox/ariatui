import Foundation
import Network

/// A machine running AriaTUI that this phone controls.
struct Device: Codable, Equatable, Identifiable {
    var id = UUID()
    var name: String
    var url: URL
    var defaultBatch: Int?
    /// The machine's own identifier, known once it was paired or connected to.
    var machine: String?

    /// Stands in until the machine has said what it's called.
    static let unnamed = "New device"

    /// How the phone reaches it. Addresses are for editing, not for reading.
    var route: String { Address.route(url) }
}

/// The contents of a pairing QR code: `ariatui://pair?id=…&name=…&url=…`.
struct PairingLink: Equatable, Identifiable {
    var name: String
    var url: URL
    var machine: String?

    var id: URL { url }

    init?(_ link: URL) {
        guard link.scheme?.lowercased() == "ariatui", link.host == "pair",
              let items = URLComponents(url: link, resolvingAgainstBaseURL: false)?.queryItems
        else { return nil }
        // The daemon form-encodes the name, so a space arrives as "+".
        func value(_ name: String) -> String? {
            items.first { $0.name == name }?.value
        }
        guard let url = value("url").flatMap(Address.parse) else { return nil }
        self.url = url
        machine = value("id")
        let name = value("name")?.replacingOccurrences(of: "+", with: " ")
            .trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        self.name = name.isEmpty || Address.isIP(name) ? Device.unnamed : String(name.prefix(60))
    }

    init?(_ text: String) {
        guard let url = URL(string: text.trimmingCharacters(in: .whitespacesAndNewlines)) else { return nil }
        self.init(url)
    }
}

enum Address {
    static let defaultPort = 39123

    static func isIP(_ host: String) -> Bool {
        let host = host.trimmingCharacters(in: CharacterSet(charactersIn: "[]"))
        return IPv4Address(host) != nil || IPv6Address(host) != nil
    }

    /// Names the way an address goes, or its host when that is a real name.
    static func route(_ url: URL) -> String {
        guard let host = url.host else { return "" }
        if url.scheme == "https" { return host.hasSuffix(".ts.net") ? "Tailscale HTTPS" : host }
        if host.hasSuffix(".ts.net") { return "Tailscale" }
        guard isIP(host) else { return host }
        // Tailscale hands out 100.64.0.0/10 and fd7a:115c:a1e0::/48.
        let parts = host.split(separator: ".").compactMap { Int($0) }
        let isTailnet = parts.count == 4 ? parts[0] == 100 && (64...127).contains(parts[1]) : host.contains("fd7a:115c:a1e0")
        return isTailnet ? "Tailscale" : "Local network"
    }

    /// Reads what someone types, such as `192.168.1.5` or `nas.lan:8080`, as
    /// a base URL. Plain names and IPs get http and AriaTUI's usual port.
    static func parse(_ text: String) -> URL? {
        var text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return nil }
        let hasScheme = text.contains("://")
        if !hasScheme { text = "http://" + text }
        guard let parts = URLComponents(string: text), let host = parts.host, !host.isEmpty,
              let scheme = parts.scheme?.lowercased(), scheme == "http" || scheme == "https"
        else { return nil }
        var base = URLComponents()
        base.scheme = scheme
        base.host = host
        base.port = parts.port ?? (hasScheme ? nil : defaultPort)
        return base.url
    }
}

/// Saved devices and preferences, shared between the app and share extension.
final class DeviceStore: ObservableObject {
    static let group = "group.dev.jayphen.ariatui"

    @Published private(set) var devices: [Device]
    @Published var selectedID: UUID? {
        didSet { defaults.set(selectedID?.uuidString, forKey: "selected") }
    }
    /// Share straight to the default device without showing the form.
    @Published var quickSend: Bool {
        didSet { defaults.set(quickSend, forKey: "quickSend") }
    }

    private let defaults: UserDefaults

    init(defaults: UserDefaults? = nil) {
        let defaults = defaults ?? UserDefaults(suiteName: Self.group) ?? .standard
        self.defaults = defaults
        var devices = defaults.data(forKey: "devices")
            .flatMap { try? JSONDecoder().decode([Device].self, from: $0) } ?? []
        // Earlier versions named hand-typed devices after their address.
        for index in devices.indices where Address.isIP(devices[index].name) { devices[index].name = Device.unnamed }
        self.devices = devices
        selectedID = defaults.string(forKey: "selected").flatMap(UUID.init)
        quickSend = defaults.bool(forKey: "quickSend")
    }

    var selected: Device? {
        devices.first { $0.id == selectedID } ?? devices.first
    }

    /// The entry a pairing link would update rather than duplicate.
    func existing(for link: PairingLink) -> Device? {
        devices.first { ($0.machine != nil && $0.machine == link.machine) || $0.url == link.url }
    }

    @discardableResult
    func pair(_ link: PairingLink) -> Device {
        var device = existing(for: link) ?? Device(name: link.name, url: link.url)
        device.url = link.url
        device.machine = link.machine ?? device.machine
        save(device)
        return device
    }

    func save(_ device: Device) {
        if let index = devices.firstIndex(where: { $0.id == device.id }) {
            guard devices[index] != device else { return }
            devices[index] = device
        } else {
            devices.append(device)
        }
        write()
    }

    /// Take the machine's own name and identifier where they're missing.
    @discardableResult
    func learn(_ id: Device.ID, name: String?, machine: String?) -> Device? {
        guard var device = devices.first(where: { $0.id == id }) else { return nil }
        if device.name == Device.unnamed, let name = name, !name.isEmpty { device.name = name }
        if device.machine == nil, let machine = machine, !machine.isEmpty { device.machine = machine }
        save(device)
        return device
    }

    func remove(_ device: Device) {
        devices.removeAll { $0.id == device.id }
        if selectedID == device.id { selectedID = devices.first?.id }
        write()
    }

    func move(from source: IndexSet, to destination: Int) {
        devices.move(fromOffsets: source, toOffset: destination)
        write()
    }

    private func write() {
        defaults.set(try? JSONEncoder().encode(devices), forKey: "devices")
    }
}

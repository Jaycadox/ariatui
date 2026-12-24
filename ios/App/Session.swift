import Network
import SwiftUI

/// The live queue. Changes about once a second while downloading, so only the
/// screens that show it observe it.
final class QueueModel: ObservableObject {
    @Published fileprivate(set) var items: [Download] = []
    @Published fileprivate(set) var eta: [String: Double] = [:]
    @Published fileprivate(set) var forecasts: [String: Forecast] = [:]
    @Published fileprivate(set) var queue = Queue()
    /// What a download is being asked to do until the daemon confirms it.
    @Published fileprivate(set) var pending: [String: String] = [:]
    fileprivate(set) var samples: [String: [Int64]] = [:]
}

/// qBittorrent's torrents.
final class TorrentModel: ObservableObject {
    @Published fileprivate(set) var items: [Torrent] = []
    fileprivate(set) var samples: [String: [Int64]] = [:]
}

/// The Starlink the device is behind, if it is.
final class StarlinkModel: ObservableObject {
    @Published fileprivate(set) var status: Starlink?
}

final class SpeedModel: ObservableObject {
    /// AriaTUI's own downloads, without qBittorrent.
    @Published fileprivate(set) var own = Throughput()
    @Published fileprivate(set) var now = Throughput()
    @Published fileprivate(set) var samples: [Int64] = []
}

final class HistoryModel: ObservableObject {
    @Published fileprivate(set) var items: [Download] = []
}

/// Settings and status: things that rarely change.
final class ConfigModel: ObservableObject {
    @Published fileprivate(set) var scheduler = Scheduler()
    @Published fileprivate(set) var routing = Routing()
    @Published fileprivate(set) var torrents = Torrents()
    @Published fileprivate(set) var qbt = QbtStatus()
    @Published fileprivate(set) var webhook = Webhook()
    @Published fileprivate(set) var access = Access()
    @Published fileprivate(set) var engine = Engine()
    @Published fileprivate(set) var daemon = Daemon()
    @Published fileprivate(set) var client: Client?
    @Published fileprivate(set) var warnings: [String] = []
}

struct Toast: Equatable {
    var text: String
    var isError = false
    var id = UUID()
}

/// The connection to the selected device and everything known about it.
@MainActor
final class Session: ObservableObject {
    enum Link: Equatable {
        case connecting, live
        case lost(APIError)
    }

    @Published private(set) var device: Device?
    @Published private(set) var link = Link.connecting
    /// Whether there is anything to show, live or remembered.
    @Published private(set) var hasState = false
    @Published var toast: Toast?

    let queue = QueueModel()
    let torrents = TorrentModel()
    let speed = SpeedModel()
    let history = HistoryModel()
    let config = ConfigModel()
    let starlink = StarlinkModel()

    private let store: DeviceStore
    private var stream: EventStream?
    private var retry: DispatchWorkItem?
    private var failures = 0
    private var historyID: String?
    private var isActive = false
    private let monitor = NWPathMonitor()

    private static let sampleCount = 60

    init(store: DeviceStore) {
        self.store = store
        monitor.pathUpdateHandler = { [weak self] path in
            guard path.status == .satisfied else { return }
            Task { @MainActor in self?.networkChanged() }
        }
        monitor.start(queue: .global(qos: .utility))
    }

    // MARK: Connecting

    /// Follow a device, or nothing. Shows what was last known right away.
    func select(_ device: Device?) {
        guard device != self.device else { return }
        let sameMachine = device?.id == self.device?.id
        if !sameMachine {
            saveCache()
            reset()
        }
        self.device = device
        if let device = device {
            store.selectedID = device.id
            if !sameMachine { loadCache(device) }
        }
        reconnect()
    }

    func resume() {
        guard !isActive else { return }
        isActive = true
        reconnect()
    }

    func suspend() {
        guard isActive else { return }
        isActive = false
        disconnect()
        saveCache()
    }

    func reconnect() {
        failures = 0
        connect()
    }

    /// Pull to refresh: a fresh connection resends everything.
    func refresh() async {
        reconnect()
        for _ in 0..<30 where link == .connecting {
            try? await Task.sleep(nanoseconds: 100_000_000)
        }
    }

    private func networkChanged() {
        if case .lost = link { reconnect() }
    }

    private func disconnect() {
        retry?.cancel()
        retry = nil
        stream?.stop()
        stream = nil
    }

    private func connect() {
        disconnect()
        guard isActive, let device = device else { return }
        if failures == 0 { link = .connecting }
        let stream = EventStream(device: device) { [weak self] event in
            MainActor.assumeIsolated { self?.apply(event) }
        } onEnd: { [weak self] error in
            MainActor.assumeIsolated { self?.dropped(error) }
        }
        self.stream = stream
        stream.start(history: historyID)
    }

    private func dropped(_ error: APIError) {
        stream = nil
        failures += 1
        // One quiet retry: servers restart and networks change hands.
        if failures > 1 || error.kind == .forbidden {
            link = .lost(error)
            // Speeds and times left are only true while connected.
            set(Throughput(), speed, \.now)
            set(Throughput(), speed, \.own)
            set([:], queue, \.eta)
            set([:], queue, \.forecasts)
        }
        let work = DispatchWorkItem { [weak self] in self?.connect() }
        retry = work
        let delay = min(10, pow(1.8, Double(failures - 1)) * 0.6)
        DispatchQueue.main.asyncAfter(deadline: .now() + delay, execute: work)
    }

    // MARK: State

    private func set<Root: AnyObject, Value: Equatable>(
        _ value: Value?, _ root: Root, _ path: ReferenceWritableKeyPath<Root, Value>
    ) {
        // Publishing an equal value would redraw for nothing.
        if let value = value, root[keyPath: path] != value { root[keyPath: path] = value }
    }

    private func apply(_ event: StateEvent) {
        failures = 0
        if link != .live { link = .live }
        merge(event)
        if !hasState { hasState = true }
        rememberMachine()
    }

    private func merge(_ event: StateEvent) {
        set(event.current ?? event.currentDelta?.applied(to: queue.items), queue, \.items)
        set(event.eta, queue, \.eta)
        set(event.forecasts, queue, \.forecasts)
        if let star = event.starlink { set(Optional(star), starlink, \.status) }
        set(event.queue, queue, \.queue)
        set(event.history ?? event.historyDelta?.applied(to: history.items), history, \.items)
        historyID = event.historyID ?? historyID
        set(event.scheduler, config, \.scheduler)
        set(event.routing, config, \.routing)
        set(event.torrents, config, \.torrents)
        set(event.webhook, config, \.webhook)
        set(event.access, config, \.access)
        set(event.engine, config, \.engine)
        set(event.daemon, config, \.daemon)
        set(event.warnings, config, \.warnings)
        if let client = event.client { set(Optional(client), config, \.client) }

        set(event.qbt, config, \.qbt)
        set(event.qbtTorrents ?? event.qbtDelta?.applied(to: torrents.items), torrents, \.items)

        set(event.throughput, speed, \.own)
        let stats = config.qbt.stats
        set(Throughput(download: speed.own.download + stats.download, upload: speed.own.upload + stats.upload), speed, \.now)
        var moving: [String: [Int64]] = [:]
        for torrent in torrents.items where torrent.isMoving || torrents.samples[torrent.hash] != nil {
            moving[torrent.hash] = ((torrents.samples[torrent.hash] ?? []) + [max(torrent.speed, torrent.uploadSpeed)]).suffix(Self.sampleCount)
        }
        torrents.samples = moving
        if speed.now.download > 0 || speed.samples.contains(where: { $0 > 0 }) {
            speed.samples = (speed.samples + [speed.now.download]).suffix(Self.sampleCount)
        }
        var samples: [String: [Int64]] = [:]
        for item in queue.items {
            samples[item.gid] = ((queue.samples[item.gid] ?? []) + [item.speed]).suffix(Self.sampleCount)
        }
        queue.samples = samples
    }

    /// Learn who a hand-typed address belongs to, to name it and so that
    /// pairing updates it later.
    private func rememberMachine() {
        guard let device = device, device.machine == nil || device.name == Device.unnamed else { return }
        // Daemons from before pairing only know their tailnet name.
        let tailnetName = config.access.tailscale.name?.components(separatedBy: ".").first
        let learned = store.learn(device.id, name: config.access.hostName ?? tailnetName, machine: config.access.deviceID)
        if let learned = learned, learned != device { self.device = learned }
    }

    private func reset() {
        queue.items = []
        queue.eta = [:]
        queue.forecasts = [:]
        starlink.status = nil
        queue.queue = Queue()
        queue.pending = [:]
        queue.samples = [:]
        speed.now = Throughput()
        speed.samples = []
        history.items = []
        historyID = nil
        config.scheduler = Scheduler()
        config.routing = Routing()
        config.torrents = Torrents()
        config.qbt = QbtStatus()
        torrents.items = []
        torrents.samples = [:]
        speed.own = Throughput()
        config.webhook = Webhook()
        config.access = Access()
        config.engine = Engine()
        config.daemon = Daemon()
        config.client = nil
        config.warnings = []
        hasState = false
    }

    // MARK: Cache

    private static func cacheURL(_ device: Device) -> URL {
        FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("state-\(device.id.uuidString).json")
    }

    private func saveCache() {
        guard let device = device, hasState else { return }
        let state = StateEvent(
            daemon: config.daemon, engine: config.engine, scheduler: config.scheduler,
            torrents: config.torrents, routing: config.routing, webhook: config.webhook,
            access: config.access, throughput: nil, queue: queue.queue, current: queue.items,
            history: history.items, historyID: historyID, eta: nil, client: config.client,
            warnings: config.warnings, qbt: config.qbt, qbtTorrents: torrents.items,
            starlink: starlink.status
        )
        let url = Self.cacheURL(device)
        let task = UIApplication.shared.beginBackgroundTask()
        DispatchQueue.global(qos: .utility).async {
            try? JSONEncoder().encode(state).write(to: url, options: [.atomic, .completeFileProtectionUnlessOpen])
            DispatchQueue.main.async { UIApplication.shared.endBackgroundTask(task) }
        }
    }

    private func loadCache(_ device: Device) {
        guard let data = try? Data(contentsOf: Self.cacheURL(device)),
              let state = try? JSONDecoder().decode(StateEvent.self, from: data) else { return }
        merge(state)
        hasState = true
    }

    func forget(_ device: Device) {
        store.remove(device)
        try? FileManager.default.removeItem(at: Self.cacheURL(device))
        if self.device?.id == device.id {
            hasState = false
            select(store.selected)
        }
    }

    // MARK: Requests

    var api: API? { device.map(API.init) }

    /// Send a request, reporting how it went. Returns whether it worked.
    @discardableResult
    func perform(_ method: String, _ params: [String: Any]? = nil, done: String? = nil) async -> Bool {
        guard let api = api else { return false }
        do {
            try await api.request(method, params)
            if let done = done { toast = Toast(text: done) }
            return true
        } catch is CancellationError {
            return false
        } catch {
            UINotificationFeedbackGenerator().notificationOccurred(.error)
            toast = Toast(text: error.localizedDescription, isError: true)
            return false
        }
    }

    /// Do something to torrents in qBittorrent.
    @discardableResult
    func act(_ hashes: [String], _ action: String, _ fields: [String: Any] = [:], done: String? = nil) async -> Bool {
        await perform("torrents", fields.merging(["hashes": hashes, "action": action]) { $1 }, done: done)
    }

    func torrents(_ hashes: [String], _ action: String, _ fields: [String: Any] = [:], done: String? = nil) {
        guard !hashes.isEmpty else { return }
        UIImpactFeedbackGenerator(style: .light).impactOccurred()
        Task { await act(hashes, action, fields, done: done) }
    }

    func toggle(_ torrent: Torrent) { torrents([torrent.hash], torrent.isStopped ? "start" : "stop") }

    func run(_ method: String, _ params: [String: Any]? = nil, done: String? = nil) {
        Task { await perform(method, params, done: done) }
    }

    @discardableResult
    func update(_ settings: [String: Any], done: String? = nil) async -> Bool {
        await perform("update_settings", settings, done: done)
    }

    private func perform(on item: Download, _ label: String, _ method: String, _ params: [String: Any] = [:], done: String? = nil) {
        UIImpactFeedbackGenerator(style: .light).impactOccurred()
        queue.pending[item.gid] = label
        Task {
            await perform(method, params.merging(["gid": item.gid]) { $1 }, done: done)
            queue.pending[item.gid] = nil
        }
    }

    func pause(_ item: Download, now: Bool = false) {
        perform(on: item, "Pausing", "pause", ["force": now])
    }

    func resume(_ item: Download) { perform(on: item, "Resuming", "resume") }

    func toggle(_ item: Download) {
        item.canResume ? resume(item) : pause(item)
    }

    func cancel(_ item: Download, deleteFiles: Bool) {
        perform(on: item, "Cancelling", "cancel", ["delete_files": deleteFiles], done: "Cancelled \(item.name)")
    }

    func setBatch(_ item: Download, _ batch: Int?) {
        perform(on: item, "Moving", "set_batch", ["batch": batch.map { $0 as Any } ?? NSNull()])
    }

    func move(_ item: Download, by offset: Int) {
        guard offset != 0 else { return }
        perform(on: item, "Moving", "move_download", ["offset": offset])
    }

    /// Reorder on screen at once; the daemon's own order follows.
    func reorder(from source: IndexSet, to destination: Int) {
        guard let from = source.first, queue.items.indices.contains(from) else { return }
        let item = queue.items[from]
        let offset = (destination > from ? destination - 1 : destination) - from
        guard offset != 0 else { return }
        queue.items.move(fromOffsets: source, toOffset: destination)
        move(item, by: offset)
    }
}

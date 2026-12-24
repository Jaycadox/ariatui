import Foundation

// qBittorrent as the daemon reports it, described in src/qbt/model.rs.

struct QbtStatus: Codable, Equatable {
    enum Link: String, Codable {
        case off, searching, connected, offline
        case needsLogin = "needs_login"

        init(from decoder: Decoder) throws {
            self = Self(rawValue: try decoder.singleValueContainer().decode(String.self)) ?? .offline
        }
    }

    struct Stats: Codable, Equatable {
        var download: Int64 = 0
        var upload: Int64 = 0
        var uploadLimit: Int64?
        var freeSpace: Int64?
        var peers = 0
        var alternative = false
        var allTimeDownloaded: Int64 = 0
        var allTimeUploaded: Int64 = 0

        enum CodingKeys: String, CodingKey {
            case peers
            case download = "download_speed_bps"
            case upload = "upload_speed_bps"
            case uploadLimit = "upload_limit_bps"
            case freeSpace = "free_space"
            case alternative = "alternative_limits"
            case allTimeDownloaded = "all_time_downloaded"
            case allTimeUploaded = "all_time_uploaded"
        }
    }

    struct Network: Codable, Equatable {
        var status = ""
        var interface = ""
        var vpn = false
        var isUp = true
        var port = 0
        var externalIP = ""

        enum CodingKeys: String, CodingKey {
            case status, interface, vpn
            case isUp = "interface_up"
            case port = "listen_port"
            case externalIP = "external_ip"
        }
    }

    struct Speed: Codable, Equatable {
        var sync = false
        var own: Int64?
        var limit: Int64?
        var ariatui: Int64?

        enum CodingKeys: String, CodingKey {
            case sync
            case own = "own_limit_bps"
            case limit = "limit_bps"
            case ariatui = "ariatui_limit_bps"
        }
    }

    var link = Link.off
    var url = ""
    var version = ""
    var error: String?
    var isLocal = true
    var customURL = false
    var torrentsTo = "automatic"
    var takesTorrents = false
    var stats = Stats()
    var network = Network()
    var speed = Speed()
    var defaultFolder = ""
    var queueing = false
    var categories: [TorrentCategory] = []
    var tags: [String] = []

    enum CodingKeys: String, CodingKey {
        case link, url, version, error, stats, network, speed, queueing, categories, tags
        case isLocal = "local"
        case customURL = "custom_url"
        case torrentsTo = "torrents_to"
        case takesTorrents = "takes_torrents"
        case defaultFolder = "default_save_path"
    }
}

struct TorrentCategory: Codable, Equatable, Hashable {
    var name: String
    var folder: String

    enum CodingKeys: String, CodingKey {
        case name
        case folder = "save_path"
    }
}

struct Torrent: Codable, Equatable, Identifiable {
    enum State: String, Codable {
        case downloading, metadata, stalled, queued, stopped, seeding, idle, done, checking, moving, error, unknown
        case queuedSeed = "queued_seed"
        case missingFiles = "missing_files"

        init(from decoder: Decoder) throws {
            self = Self(rawValue: try decoder.singleValueContainer().decode(String.self)) ?? .unknown
        }
    }

    var hash = ""
    var name = ""
    var state = State.unknown
    var forced = false
    var total: Int64 = 0
    var completed: Int64 = 0
    var uploaded: Int64 = 0
    var ratio = 0.0
    var speed: Int64 = 0
    var uploadSpeed: Int64 = 0
    var eta: Double?
    var seeds = 0
    var seedsTotal = 0
    var peers = 0
    var peersTotal = 0
    var category = ""
    var tags: [String] = []
    var added = 0.0
    var finished: Double?
    var folder = ""
    var tracker = ""
    var position: Int?
    var isPrivate = false
    var sequential = false
    var firstLast = false
    var superSeeding = false
    var downloadLimit: Int64?
    var uploadLimit: Int64?
    /// -2 follows the global setting and -1 is no limit.
    var ratioLimit = -2.0
    var seedingMinutes = -2
    var idleMinutes = -2

    enum CodingKeys: String, CodingKey, CaseIterable {
        case hash, name, state, forced, ratio, seeds, peers, category, tags, tracker, position, sequential
        case total = "total_bytes"
        case completed = "completed_bytes"
        case uploaded = "uploaded_bytes"
        case speed = "download_speed_bps"
        case uploadSpeed = "upload_speed_bps"
        case eta = "eta_seconds"
        case seedsTotal = "seeds_total"
        case peersTotal = "peers_total"
        case added = "added_at"
        case finished = "completed_at"
        case folder = "save_path"
        case isPrivate = "private"
        case firstLast = "first_last"
        case superSeeding = "super_seeding"
        case downloadLimit = "download_limit_bps"
        case uploadLimit = "upload_limit_bps"
        case ratioLimit = "ratio_limit"
        case seedingMinutes = "seeding_minutes_limit"
        case idleMinutes = "inactive_minutes_limit"
    }

    init() {}

    init(from decoder: Decoder) throws { try update(from: decoder.container(keyedBy: CodingKeys.self)) }

    /// Take over the fields that are there and keep the rest.
    mutating func update(from values: KeyedDecodingContainer<CodingKeys>) throws {
        func read<Value: Decodable>(_ key: CodingKeys, into value: inout Value) throws {
            if values.contains(key) { value = try values.decode(Value.self, forKey: key) }
        }
        try read(.hash, into: &hash)
        try read(.name, into: &name)
        try read(.state, into: &state)
        try read(.forced, into: &forced)
        try read(.total, into: &total)
        try read(.completed, into: &completed)
        try read(.uploaded, into: &uploaded)
        try read(.ratio, into: &ratio)
        try read(.speed, into: &speed)
        try read(.uploadSpeed, into: &uploadSpeed)
        try read(.eta, into: &eta)
        try read(.seeds, into: &seeds)
        try read(.seedsTotal, into: &seedsTotal)
        try read(.peers, into: &peers)
        try read(.peersTotal, into: &peersTotal)
        try read(.category, into: &category)
        try read(.tags, into: &tags)
        try read(.added, into: &added)
        try read(.finished, into: &finished)
        try read(.folder, into: &folder)
        try read(.tracker, into: &tracker)
        try read(.position, into: &position)
        try read(.isPrivate, into: &isPrivate)
        try read(.sequential, into: &sequential)
        try read(.firstLast, into: &firstLast)
        try read(.superSeeding, into: &superSeeding)
        try read(.downloadLimit, into: &downloadLimit)
        try read(.uploadLimit, into: &uploadLimit)
        try read(.ratioLimit, into: &ratioLimit)
        try read(.seedingMinutes, into: &seedingMinutes)
        try read(.idleMinutes, into: &idleMinutes)
    }

    var id: String { hash }
    var progress: Double { total > 0 ? min(1, Double(completed) / Double(total)) : 0 }
    var isStopped: Bool { state == .stopped || state == .done }
    var isDownloading: Bool { [.downloading, .metadata, .stalled, .queued].contains(state) }
    var isSeeding: Bool { [.seeding, .idle, .queuedSeed].contains(state) }
    var isMoving: Bool { speed > 0 || uploadSpeed > 0 }
    var hasProblem: Bool { state == .error || state == .missingFiles }

    func matches(_ needle: String) -> Bool {
        ([name, category, tracker, hash] + tags).contains { $0.range(of: needle, options: .caseInsensitive) != nil }
    }
}

/// The changes to the torrent list: whole torrents that are new, and only the
/// changed fields of those already there.
struct TorrentDelta: Codable {
    struct Patch: Codable {
        let hash: String
        let values: KeyedDecodingContainer<Torrent.CodingKeys>

        init(from decoder: Decoder) throws {
            values = try decoder.container(keyedBy: Torrent.CodingKeys.self)
            hash = try values.decode(String.self, forKey: .hash)
        }

        // Only whole lists are ever saved.
        func encode(to _: Encoder) throws {}
    }

    var order: [String]?
    var changed: [Patch]

    func applied(to list: [Torrent]) -> [Torrent] {
        var torrents = Dictionary(list.map { ($0.hash, $0) }, uniquingKeysWith: { $1 })
        for patch in changed { try? torrents[patch.hash, default: Torrent()].update(from: patch.values) }
        return (order ?? list.map(\.hash)).compactMap { torrents[$0] }
    }
}

struct TorrentFile: Decodable, Equatable, Identifiable {
    var index: Int
    var path: String
    var bytes: Int64
    var progress: Double?
    /// 0 is skipped, 1 normal, 6 high, and 7 first.
    var priority: Int

    var id: Int { index }
    var name: String { path.components(separatedBy: "/").last ?? path }
}

struct TorrentDetails: Decodable, Equatable {
    struct Tracker: Decodable, Equatable {
        var url: String
        var host: String
        var status: String
        var message: String
        var builtin: Bool
        var seeds: Int?
        var peers: Int?
    }

    struct Peer: Decodable, Equatable {
        var address: String
        var client: String
        var country: String
        var progress: Double
        var speed: Int64
        var uploadSpeed: Int64

        enum CodingKeys: String, CodingKey {
            case address, client, country, progress
            case speed = "download_speed_bps"
            case uploadSpeed = "upload_speed_bps"
        }

        /// The country as a flag.
        var flag: String {
            guard country.count == 2 else { return "" }
            return String(String.UnicodeScalarView(country.uppercased().unicodeScalars.compactMap {
                UnicodeScalar(0x1F1A5 + $0.value)
            }))
        }
    }

    var hash: String
    var comment: String
    var pieces: String
    var pieceSize: Int64
    var piecesHave: Int
    var piecesTotal: Int
    var activeSeconds: Double
    var seedingSeconds: Double
    var files: [TorrentFile]
    var trackers: [Tracker]
    var peers: [Peer]

    enum CodingKeys: String, CodingKey {
        case hash, comment, pieces, files, trackers, peers
        case pieceSize = "piece_bytes"
        case piecesHave = "pieces_have"
        case piecesTotal = "pieces_total"
        case activeSeconds = "active_seconds"
        case seedingSeconds = "seeding_seconds"
    }
}

/// What a .torrent file holds, before it is added.
struct TorrentMeta: Decodable, Equatable {
    struct File: Decodable, Equatable {
        var path: String
        var bytes: Int64
    }

    var name: String
    var hash: String
    var total: Int64
    var files: [File]
    var alreadyAdded: Bool

    enum CodingKeys: String, CodingKey {
        case name, hash, files
        case total = "total_bytes"
        case alreadyAdded = "already_added"
    }
}

/// One of qBittorrent's settings, described by the daemon.
struct PreferenceGroup: Decodable, Equatable, Identifiable {
    var title: String
    var fields: [Preference]
    var id: String { title }
}

struct Preference: Decodable, Equatable, Identifiable {
    enum Value: Decodable, Hashable {
        case flag(Bool), number(Double), text(String), none

        init(from decoder: Decoder) throws {
            let value = try decoder.singleValueContainer()
            if let flag = try? value.decode(Bool.self) {
                self = .flag(flag)
            } else if let number = try? value.decode(Double.self) {
                self = .number(number)
            } else {
                self = (try? value.decode(String.self)).map(Self.text) ?? .none
            }
        }

        var json: Any {
            switch self {
            case .flag(let flag): return flag
            // Whole numbers have to stay whole.
            case .number(let number): return number == number.rounded() && abs(number) < 1e15 ? Int64(number) as Any : number
            case .text(let text): return text
            case .none: return NSNull()
            }
        }
    }

    struct Option: Decodable, Equatable {
        var value: Value
        var label: String
    }

    var key: String
    var label: String
    var help: String?
    var kind: String
    var unit: String?
    var unlimited: Double?
    var options: [Option]?
    var value: Value
    var locked: String?
    var id: String { key }
}

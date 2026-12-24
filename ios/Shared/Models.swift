import Foundation

// The daemon's JSON, as described in src/api.rs. Only what the app shows is
// decoded, and unknown enum values are tolerated so newer daemons still work.

struct Download: Codable, Equatable, Identifiable {
    enum Status: String, Codable {
        case active, waiting, paused, complete, error, removed, unknown

        init(from decoder: Decoder) throws {
            self = Self(rawValue: try decoder.singleValueContainer().decode(String.self)) ?? .unknown
        }
    }

    var gid: String
    var status: Status
    var name: String
    var path: String?
    var source: String?
    var infoHash: String?
    var seeders: Int?
    var total: Int64
    var completed: Int64
    var speed: Int64
    var realtimeSpeed: Int64
    var uploadSpeed: Int64
    var eta: Double?
    var connections: Int?
    var error: String?
    var batch: Int?
    /// Paused by the batch scheduler, not the user.
    var held: Bool

    enum CodingKeys: String, CodingKey {
        case gid, status, name, connections, batch
        case path = "primary_path"
        case source = "source_uri"
        case infoHash = "info_hash"
        case seeders = "num_seeders"
        case total = "total_bytes"
        case completed = "completed_bytes"
        case speed = "download_speed_bps"
        case realtimeSpeed = "realtime_download_speed_bps"
        case uploadSpeed = "upload_speed_bps"
        case eta = "eta_seconds"
        case error = "error_message"
        case held = "queue_held"
    }

    var id: String { gid }
    var isTorrent: Bool { infoHash != nil || gid.hasPrefix("torrent:") }
    var progress: Double { total > 0 ? min(1, Double(completed) / Double(total)) : 0 }
    var canResume: Bool { status == .paused }
    /// aria2 can only reorder what isn't running yet.
    var isMovable: Bool { status == .waiting || status == .paused }

    func matches(_ needle: String) -> Bool {
        [name, path, source, infoHash, error, gid].contains {
            $0?.range(of: needle, options: .caseInsensitive) != nil
        }
    }
}

struct Throughput: Codable, Equatable {
    var download: Int64 = 0
    var upload: Int64 = 0

    enum CodingKeys: String, CodingKey {
        case download = "download_speed_bps"
        case upload = "upload_speed_bps"
    }
}

/// A numbered batch, or the unassigned one, which runs last.
struct Batch: Codable, Equatable, Identifiable {
    var target: Int?
    var running: Int
    var waiting: Int
    var paused: Int
    var held: Int

    var id: Int { target ?? -1 }
    var count: Int { running + waiting + paused + held }
    var title: String { target.map { "Batch \($0)" } ?? "No batch" }
}

struct Queue: Codable, Equatable {
    var slots = 3
    var active: ActiveBatch?
    var batches: [Batch] = []

    enum ActiveBatch: Codable, Equatable {
        case number(Int), unassigned

        init(from decoder: Decoder) throws {
            let value = try decoder.singleValueContainer()
            self = (try? value.decode(Int.self)).map(Self.number) ?? .unassigned
        }

        func encode(to encoder: Encoder) throws {
            var value = encoder.singleValueContainer()
            switch self {
            case .number(let number): try value.encode(number)
            case .unassigned: try value.encode("unassigned")
            }
        }
    }

    enum CodingKeys: String, CodingKey {
        case slots, batches
        case active = "active_batch"
    }

    func isActive(_ batch: Batch) -> Bool {
        active == (batch.target.map(ActiveBatch.number) ?? .unassigned)
    }
}

/// Hourly limits in bytes per second; nil is unlimited.
typealias DayPlan = [Int64?]

struct Scheduler: Codable, Equatable {
    /// The machine whose schedule this one follows.
    struct Source: Codable, Equatable {
        var name: String
        var machine: String
        var error: String?

        enum CodingKeys: String, CodingKey {
            case name, error
            case machine = "device_id"
        }
    }

    enum Mode: String, Codable { case manual, scheduled }
    enum CancelBehavior: String, Codable, CaseIterable {
        case ask
        case keep = "keep_partials"
        case delete = "delete_partials"
    }

    var mode = Mode.manual
    var manualLimit: Int64?
    var usualSpeed: Int64?
    var effectiveLimit: Int64?
    var hour = 0
    var weekday = 0
    var nextChange = "none"
    var cancelBehavior = CancelBehavior.ask
    var perDay = false
    var daily: DayPlan = []
    var weekly: [DayPlan] = []
    var source: Source?

    enum CodingKeys: String, CodingKey {
        case mode, source
        case manualLimit = "manual_limit_bps"
        case usualSpeed = "usual_internet_speed_bps"
        case effectiveLimit = "effective_limit_bps"
        case hour = "current_hour"
        case weekday = "current_weekday"
        case nextChange = "next_change_at_local"
        case cancelBehavior = "remembered_cancel_behavior"
        case perDay = "per_day"
        case daily = "daily_limits_bps"
        case weekly = "weekly_limits_bps"
    }

    func plan(for day: Int) -> DayPlan {
        let plan = perDay && weekly.indices.contains(day) ? weekly[day] : daily
        return plan.count == 24 ? plan : DayPlan(repeating: nil, count: 24)
    }
}

struct Rule: Codable, Equatable {
    var pattern: String
    var directory: String
}

struct Routing: Codable, Equatable {
    var defaultFolder = ""
    var rules: [Rule] = []

    enum CodingKeys: String, CodingKey {
        case rules
        case defaultFolder = "default_download_dir"
    }
}

struct Torrents: Codable, Equatable {
    enum Mode: String, Codable, CaseIterable {
        case off
        case start = "start_first"
        case startAndEnd = "start_and_end_first"
    }

    struct File: Codable, Equatable {
        var name: String
        var length: Int64
        var completed: Int64
        var included: Bool

        enum CodingKeys: String, CodingKey {
            case name, length, included
            case completed = "completed_bytes"
        }
    }

    struct Item: Codable, Equatable {
        var gid: String
        var livePeers: Int
        var seenPeers: Int
        var sequential: Bool
        var files: [File]

        enum CodingKeys: String, CodingKey {
            case gid, files
            case livePeers = "live_peers"
            case seenPeers = "seen_peers"
            case sequential = "sequential_download"
        }
    }

    var mode = Mode.off
    var headMiB = 32
    var tailMiB = 4
    var downloads: [Item] = []

    enum CodingKeys: String, CodingKey {
        case mode, downloads
        case headMiB = "head_size_mib"
        case tailMiB = "tail_size_mib"
    }
}

struct Webhook: Codable, Equatable {
    enum Ping: String, Codable, CaseIterable {
        case none, everyone
        case specific = "specific_id"
    }

    var url = ""
    var ping = Ping.none
    var pingID: String?

    enum CodingKeys: String, CodingKey {
        case url = "discord_webhook_url"
        case ping = "ping_mode"
        case pingID = "ping_id"
    }
}

struct Access: Codable, Equatable {
    struct Tailscale: Codable, Equatable {
        var running = false
        var state = ""
        var name: String?

        enum CodingKeys: String, CodingKey {
            case running, state
            case name = "dns_name"
        }
    }

    var enabled = true
    var bindAddress = ""
    var port = 39123
    var error: String?
    var allowTailnet = true
    var trustedNetworks: [String] = []
    var allowedHosts: [String] = []
    var tailscale = Tailscale()
    var recentClients: [Client] = []
    /// Missing from daemons older than pairing.
    var deviceID: String?
    var hostName: String?

    enum CodingKeys: String, CodingKey {
        case enabled, port, tailscale
        case bindAddress = "bind_address"
        case error = "last_error"
        case allowTailnet = "allow_tailnet"
        case trustedNetworks = "trusted_networks"
        case allowedHosts = "allowed_hosts"
        case recentClients = "recent_clients"
        case deviceID = "device_id"
        case hostName = "host_name"
    }
}

/// A device using the daemon, as the daemon sees it.
struct Client: Codable, Equatable, Identifiable {
    var ip: String
    var kind: String
    var device: String?
    var user: String?
    var lastSeen: Double

    enum CodingKeys: String, CodingKey {
        case ip, kind, device, user
        case lastSeen = "last_seen_unix"
    }

    var id: String { ip }

    var via: String {
        switch kind {
        case "local": return "This machine"
        case "tailnet": return "Tailnet"
        case "trusted": return "Trusted network"
        default: return kind
        }
    }
}

struct Engine: Codable, Equatable {
    var lifecycle = "starting"
    var restarts = 0
    var error: String?

    enum CodingKeys: String, CodingKey {
        case lifecycle
        case restarts = "restart_count"
        case error = "last_error"
    }
}

struct Daemon: Codable, Equatable {
    var pid = 0
    var build = ""
    var config = ""
    var executable = ""

    enum CodingKeys: String, CodingKey {
        case pid
        case build = "build_id"
        case config = "config_path"
        case executable = "executable_path"
    }
}

/// One event from the state stream. The first carries everything; later ones
/// carry only what changed (see src/web/stream.rs). Older daemons send
/// everything every time, which reads the same way.
struct StateEvent: Codable {
    struct ListDelta: Codable {
        var order: [String]?
        var changed: [Download]

        func applied(to list: [Download]) -> [Download] {
            var items = Dictionary(list.map { ($0.gid, $0) }, uniquingKeysWith: { $1 })
            for item in changed { items[item.gid] = item }
            guard let order = order else { return list.map { items[$0.gid] ?? $0 } }
            return order.compactMap { items[$0] }
        }
    }

    var daemon: Daemon?
    var engine: Engine?
    var scheduler: Scheduler?
    var torrents: Torrents?
    var routing: Routing?
    var webhook: Webhook?
    var access: Access?
    var throughput: Throughput?
    var queue: Queue?
    var current: [Download]?
    var currentDelta: ListDelta?
    var history: [Download]?
    var historyDelta: ListDelta?
    var historyID: String?
    var eta: [String: Double]?
    var client: Client?
    var warnings: [String]?
    /// Missing from daemons older than qBittorrent support.
    var qbt: QbtStatus?
    var qbtTorrents: [Torrent]?
    var qbtDelta: TorrentDelta?
    /// Missing from daemons older than these.
    var starlink: Starlink?
    var forecasts: [String: Forecast]?

    enum CodingKeys: String, CodingKey {
        case daemon, scheduler, torrents, routing, queue, eta, client, warnings, starlink, forecasts
        case engine = "aria2"
        case webhook = "webhooks"
        case access = "web_ui"
        case throughput = "global"
        case current = "current_downloads"
        case currentDelta = "current_downloads_delta"
        case history = "history_downloads"
        case historyDelta = "history_downloads_delta"
        case historyID = "history_id"
        case qbt = "qbittorrent"
        case qbtTorrents = "qbt_torrents"
        case qbtDelta = "qbt_torrents_delta"
    }
}

// MARK: - Replies

struct ResolvedLink: Decodable, Equatable {
    struct Candidate: Decodable, Equatable {
        var name: String
        var source: String

        var label: String {
            switch source {
            case "server": return "From the server"
            case "redirect": return "After redirects"
            case "magnet": return "Torrent name"
            default: return "From the link"
            }
        }
    }

    var kind: String
    var total: Int64?
    var candidates: [Candidate]
    var warning: String?

    enum CodingKeys: String, CodingKey {
        case kind, candidates, warning
        case total = "total_bytes"
    }

    var isFile: Bool { kind == "file" }
}

struct Identity: Decodable {
    var name: String
    var machine: String

    enum CodingKeys: String, CodingKey {
        case name = "host_name"
        case machine = "device_id"
    }
}

struct Machine: Decodable, Equatable, Identifiable {
    var name: String
    var url: String
    var id: String
    var followsThis: Bool

    enum CodingKeys: String, CodingKey {
        case name, url
        case id = "device_id"
        case followsThis = "follows_this"
    }
}

struct AddedDownload: Decodable {
    var created: Bool?
    var gid: String
    var name: String
    var directory: String
}

struct LinkPreview: Decodable {
    var ok: Bool
    var resolved: ResolvedLink?
    var error: String?
}

struct DestinationPreview: Decodable, Equatable {
    var directory: String?
    var exists: Bool
    var rule: Int?
    var overridden: Bool
    var error: String?
    var nameError: String?

    enum CodingKeys: String, CodingKey {
        case directory, exists, rule, overridden, error
        case nameError = "name_error"
    }
}

struct FoldersPreview: Decodable {
    struct Folder: Decodable, Hashable {
        var path: String
        var source: String
    }

    /// What a torrent can be given before it goes to qBittorrent.
    struct Qbt: Decodable, Equatable {
        var link: QbtStatus.Link
        var error: String?
        var takesTorrents: Bool
        var vpn: String?
        var defaultFolder: String
        var categories: [TorrentCategory]
        var tags: [String]

        enum CodingKeys: String, CodingKey {
            case link, error, vpn, categories, tags
            case takesTorrents = "takes_torrents"
            case defaultFolder = "default_save_path"
        }
    }

    var directories: [Folder]
    var qbittorrent: Qbt?
}

struct RulesPreview: Decodable {
    struct Fallback: Decodable {
        var text: String?
        var error: String?
    }

    struct Sample: Decodable {
        var name: String
        var rule: Int?
        var destination: String?
    }

    var ruleErrors: [String?]
    var directories: [String?]
    var fallback: Fallback
    var samples: [Sample]

    enum CodingKeys: String, CodingKey {
        case directories, fallback, samples
        case ruleErrors = "rule_errors"
    }
}

struct ProjectionReply: Decodable {
    struct Projection: Decodable, Equatable {
        var eta: Double
        var phases: [Phase]
    }

    struct Phase: Decodable, Equatable {
        var start: Double
        var duration: Double
        var speed: Double
        var end: String
        var finishedPeer: String?

        enum CodingKeys: String, CodingKey {
            case start, duration, speed, end
            case finishedPeer = "finished_peer"
        }
    }

    var projection: Projection?
}

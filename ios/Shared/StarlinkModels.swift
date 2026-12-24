import Foundation

/// The Starlink a device is connected to (src/starlink/model.rs).
struct Starlink: Codable, Equatable {
    struct Settings: Codable, Equatable {
        var enabled = true
        var dish = ""
        var router = ""
        var alerts = false
    }

    struct Alignment: Codable, Equatable {
        var azimuth = 0.0
        var elevation = 0.0
        var desiredAzimuth = 0.0
        var desiredElevation = 0.0
        var offBy = 0.0
        var motorized = false

        enum CodingKeys: String, CodingKey {
            case azimuth, elevation, motorized
            case desiredAzimuth = "desired_azimuth"
            case desiredElevation = "desired_elevation"
            case offBy = "off_by"
        }

        /// Which way to turn a dish that can't do it itself.
        var advice: String {
            if offBy < 5 { return "It points where it should." }
            if motorized { return "It is \(Int(offBy.rounded()))° off and will turn itself." }
            let turn = (desiredAzimuth - azimuth + 540).truncatingRemainder(dividingBy: 360) - 180
            let tilt = elevation - desiredElevation
            var steps: [String] = []
            if abs(turn) >= 3 { steps.append("turn it \(Int(abs(turn).rounded()))° \(turn > 0 ? "clockwise" : "counterclockwise")") }
            if abs(tilt) >= 3 { steps.append("tilt it \(Int(abs(tilt).rounded()))° \(tilt > 0 ? "lower" : "higher")") }
            return steps.isEmpty ? "It is \(Int(offBy.rounded()))° off." : "For the best view, \(steps.joined(separator: " and "))."
        }
    }

    struct Alert: Codable, Equatable, Identifiable {
        var key: String
        var severity: String
        var text: String
        var id: String { key }
    }

    struct Router: Codable, Equatable {
        var model: String
        var software: String
        var uptime: Double
        var devices: Int
        var nodes: Int

        enum CodingKeys: String, CodingKey {
            case model, software, devices
            case uptime = "uptime_seconds"
            case nodes = "mesh_nodes"
        }
    }

    struct Outages: Codable, Equatable {
        var count = 0
        var seconds = 0.0
        var longest = 0.0

        enum CodingKeys: String, CodingKey {
            case count, seconds
            case longest = "longest_seconds"
        }
    }

    var present: Bool
    var settings = Settings()
    var reachable = false
    var state = "unknown"
    var summary = ""
    var download: Double = 0
    var upload: Double = 0
    var latency: Double?
    var loss = 0.0
    var power: Double?
    var obstructed = 0.0
    var obstructedNow = false
    var watched = 0.0
    var uptime = 0.0
    var model = ""
    var software = ""
    var update: String?
    var alignment = Alignment()
    var alerts: [Alert] = []
    var restricted: String?
    var router: Router?
    var outages = Outages()

    enum CodingKeys: String, CodingKey {
        case present, settings, reachable, state, summary, loss, obstructed, model, software, update, alignment, alerts, restricted, router, outages
        case download = "download_bps"
        case upload = "upload_bps"
        case latency = "latency_ms"
        case power = "power_watts"
        case obstructedNow = "obstructed_now"
        case watched = "obstruction_seconds"
        case uptime = "uptime_seconds"
    }

    enum Health { case fine, struggling, down }

    var health: Health {
        switch state {
        case "online": return .fine
        case "degraded", "booting", "searching", "sleeping", "stowed": return .struggling
        default: return .down
        }
    }

    /// Bits per second, the way connections are sold.
    static func bits(_ bps: Double?) -> String {
        guard let bps = bps else { return "–" }
        if bps >= 1e9 { return String(format: "%.2f Gbps", bps / 1e9) }
        if bps >= 1e8 { return String(format: "%.0f Mbps", bps / 1e6) }
        if bps >= 1e5 { return String(format: "%.1f Mbps", bps / 1e6) }
        return String(format: "%.0f kbps", bps / 1e3)
    }

    static func lasted(_ seconds: Double) -> String {
        if seconds < 10 { return String(format: "%.1f s", seconds) }
        return seconds < 60 ? String(format: "%.0f s", seconds) : Format.duration(seconds) ?? ""
    }

    static func percent(_ share: Double) -> String {
        share == 0 ? "0%" : String(format: share < 0.1 ? "%.2f%%" : "%.0f%%", share * 100)
    }
}

struct StarlinkHistory: Decodable, Equatable {
    enum Window: String, CaseIterable, Identifiable {
        case quarter = "15m", threeHours = "3h", day = "24h", week = "7d", month = "30d"
        var id: String { rawValue }
    }

    struct Totals: Decodable, Equatable {
        var downloaded: Int64
        var uploaded: Int64
        var latency: Double?
        var success: Double?
        var energy: Double?

        enum CodingKeys: String, CodingKey {
            case downloaded, uploaded, success
            case latency = "average_latency_ms"
            case energy = "energy_wh"
        }
    }

    var window: String
    var start: Double
    var step: Double
    var download: [Double?]
    var upload: [Double?]
    var latency: [Double?]
    var loss: [Double?]
    var power: [Double?]
    var totals: Totals

    enum CodingKeys: String, CodingKey {
        case window, start, step, loss, totals
        case download = "download_bps"
        case upload = "upload_bps"
        case latency = "latency_ms"
        case power = "power_watts"
    }
}

struct StarlinkEvent: Decodable, Equatable {
    var at: Double
    var seconds: Double?
    var severity: String
    var title: String
    var outage: Bool
    var count: Int

    var matters: Bool { outage || severity != "info" }
}

struct StarlinkNetwork: Decodable, Equatable {
    struct Node: Decodable, Equatable, Identifiable {
        var id: String
        var name: String
        var hardware: String
        var main: Bool
        var link: String
        var devices: Int
        var online: Bool
    }

    struct Item: Decodable, Equatable, Identifiable {
        var id: String
        var name: String
        var ip: String
        var link: String
        var signal: Double?
        var bars: Int?
        var download: Double?
        var upload: Double?
        var downloaded: Double?
        var uploaded: Double?
        var connected: Double
        var node: String

        enum CodingKeys: String, CodingKey {
            case id, name, ip, link, bars, downloaded, uploaded, node
            case signal = "signal_dbm"
            case download = "download_bps"
            case upload = "upload_bps"
            case connected = "connected_seconds"
        }
    }

    var nodes: [Node]
    var devices: [Item]
}

/// The sky as the dish has seen it: one character a cell, row by row.
struct SkyMap: Decodable, Equatable {
    var size: Int
    var reach: Double
    var northUp: Bool
    var cells: String

    enum CodingKeys: String, CodingKey {
        case size, reach, cells
        case northUp = "north_up"
    }
}

/// When something will be done, in seconds from now (src/eta/mod.rs).
struct Forecast: Codable, Equatable {
    var likely: Double
    var early: Double
    var late: Double
    var starts: Double?
    var holdsBack: String

    enum CodingKeys: String, CodingKey {
        case likely, early, late, starts
        case holdsBack = "holds_back"
    }

    var reason: String {
        switch holdsBack {
        case "limit": return "The speed limit sets the pace"
        case "source": return "Its server is no faster than this"
        case "others": return "It shares with other downloads"
        case "batch": return "Waits for an earlier batch"
        case "slot": return "Waits for a free slot"
        default: return "It uses the whole connection"
        }
    }

    /// The time of day that many seconds from now, with the day when that could be mistaken.
    static func clock(_ seconds: Double) -> String {
        let date = Date().addingTimeInterval(seconds)
        if seconds < 12 * 3600 || Calendar.current.isDateInToday(date) { return date.formatted(.dateTime.hour().minute()) }
        if seconds < 6 * 86400 { return date.formatted(.dateTime.weekday().hour().minute()) }
        return date.formatted(.dateTime.day().month())
    }
}

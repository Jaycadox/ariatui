import Foundation

enum Format {
    private static let units = ["B", "KB", "MB", "GB", "TB"]

    /// `5.8 GB`, in the powers of 1024 the daemon uses.
    static func bytes(_ count: Int64) -> String {
        var value = Double(max(0, count))
        var unit = 0
        while value >= 1024, unit < units.count - 1 {
            value /= 1024
            unit += 1
        }
        if unit == 0 { return "\(count) B" }
        return String(format: value >= 100 ? "%.0f %@" : "%.1f %@", value, units[unit])
    }

    static func speed(_ bps: Int64) -> String { bytes(bps) + "/s" }

    /// `5 MB/s`, dropping a pointless `.0`; nil is unlimited.
    static func limit(_ bps: Int64?) -> String {
        bps.map { speed($0).replacingOccurrences(of: ".0 ", with: " ") } ?? "Unlimited"
    }

    static func percent(_ progress: Double) -> String {
        // Rounding must not claim a download is done before it is.
        progress >= 1 ? "100%" : String(format: "%.0f%%", (progress * 100).rounded(.down))
    }

    static func duration(_ seconds: Double?) -> String? {
        guard let seconds = seconds, seconds.isFinite, seconds >= 0 else { return nil }
        let total = Int(seconds.rounded())
        let (days, hours, minutes) = (total / 86400, total / 3600 % 24, total / 60 % 60)
        if days > 0 { return hours > 0 ? "\(days)d \(hours)h" : "\(days)d" }
        if hours > 0 { return minutes > 0 ? "\(hours)h \(minutes)m" : "\(hours)h" }
        return minutes > 0 ? "\(minutes)m" : "\(total)s"
    }

    static func ago(_ unix: Double, now: Date = Date()) -> String {
        let seconds = now.timeIntervalSince1970 - unix
        guard seconds >= 60 else { return "Now" }
        return (duration(seconds)?.components(separatedBy: " ").first ?? "") + " ago"
    }

    static func hour(_ hour: Int) -> String { String(format: "%02d:00", hour % 24) }
}

enum Links {
    private static let schemes = ["http", "https", "ftp", "sftp", "magnet"]

    static func isDownloadable(_ url: URL) -> Bool {
        schemes.contains(url.scheme?.lowercased() ?? "")
    }

    /// Every downloadable link in a piece of text, in order, once each.
    static func find(in text: String) -> [String] {
        var seen = Set<String>()
        return text.components(separatedBy: .whitespacesAndNewlines).compactMap { word in
            let link = word.trimmingCharacters(in: CharacterSet(charactersIn: "<>\"'“”,"))
            guard let scheme = link.range(of: ":").map({ link[..<$0.lowerBound].lowercased() }),
                  schemes.contains(scheme), link.count > scheme.count + 3
            else { return nil }
            return seen.insert(link).inserted ? link : nil
        }
    }
}

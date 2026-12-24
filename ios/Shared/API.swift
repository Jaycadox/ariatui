import Foundation

struct APIError: LocalizedError, Equatable {
    enum Kind { case unreachable, forbidden, rejected }

    var kind: Kind
    var message: String

    var errorDescription: String? { message }

    static func unreachable(_ device: Device, _ error: Error) -> APIError {
        let reason: String
        switch (error as? URLError)?.code {
        case .notConnectedToInternet: reason = "This phone is offline."
        case .timedOut: reason = "\(device.name) didn't answer."
        case .cannotFindHost, .dnsLookupFailed: reason = "Can't find \(device.name). Is Tailscale on?"
        case .cannotConnectToHost: reason = "AriaTUI isn't running on \(device.name)."
        case .secureConnectionFailed, .serverCertificateUntrusted: reason = "\(device.name) has no valid certificate."
        default: reason = "Can't reach \(device.name)."
        }
        return APIError(kind: .unreachable, message: reason)
    }

    /// Reads the daemon's `{"error": {"message": …}}` body.
    static func response(status: Int, body: Data, from device: Device) -> APIError {
        // Tailscale answers for AriaTUI when it's stopped.
        if (502...504).contains(status), device.url.scheme == "https" {
            return APIError(kind: .unreachable, message: "AriaTUI isn't running on \(device.name).")
        }
        struct Body: Decodable {
            struct Detail: Decodable { var message: String }
            var error: Detail
        }
        let message = (try? JSONDecoder().decode(Body.self, from: body))?.error.message
        return APIError(
            kind: status == 403 ? .forbidden : .rejected,
            message: message ?? "\(device.name) answered \(status). Is this an AriaTUI address?"
        )
    }
}

/// Talks to one device. Access depends on where the phone connects from, so
/// there are no credentials to send.
struct API {
    let device: Device

    private static let session: URLSession = {
        let config = URLSessionConfiguration.ephemeral
        config.timeoutIntervalForRequest = 15
        config.urlCache = nil
        config.httpShouldSetCookies = false
        return URLSession(configuration: config)
    }()

    private struct Reply<Payload: Decodable>: Decodable {
        struct Tagged: Decodable { var data: Payload }
        var payload: Tagged?
    }

    private struct Ignored: Decodable {}

    func request(_ method: String, _ params: [String: Any]? = nil) async throws {
        _ = try await reply(to: method, params, as: Ignored.self)
    }

    func add(_ params: [String: Any]) async throws -> AddedDownload {
        guard let added = try await reply(to: "add_download", params, as: AddedDownload.self).payload else {
            throw APIError(kind: .rejected, message: "\(device.name) didn't confirm the download.")
        }
        return added.data
    }

    /// A request whose reply matters.
    func ask<T: Decodable>(_ method: String, _ params: [String: Any]? = nil) async throws -> T {
        guard let payload = try await reply(to: method, params, as: T.self).payload else {
            throw APIError(kind: .rejected, message: "\(device.name) sent an empty reply.")
        }
        return payload.data
    }

    func preview<T: Decodable>(_ type: String, _ fields: [String: Any] = [:]) async throws -> T {
        try await send("api/preview", body: fields.merging(["type": type]) { $1 })
    }

    /// The machine's own name. Fails on daemons from before schedule sync.
    func identity() async throws -> Identity {
        try await send("api/schedule")
    }

    /// Other machines running AriaTUI that this one can see.
    func machines() async throws -> [Machine] {
        try await reply(to: "find_machines", nil, as: [Machine].self).payload?.data ?? []
    }

    func whoami() async throws -> Client {
        try await send("api/whoami")
    }

    func projection(gid: String) async throws -> ProjectionReply {
        try await send("api/downloads/\(gid)/projection")
    }

    private func reply<P: Decodable>(to method: String, _ params: [String: Any]?, as: P.Type) async throws -> Reply<P> {
        var body: [String: Any] = ["method": method]
        body["params"] = params
        // The new state arrives over the stream, so the reply can skip it.
        return try await send("api/request?brief=true", body: body)
    }

    private func send<T: Decodable>(_ path: String, body: [String: Any]? = nil) async throws -> T {
        guard let url = URL(string: path, relativeTo: device.url) else {
            throw APIError(kind: .rejected, message: "That address doesn't work.")
        }
        var request = URLRequest(url: url)
        if let body = body {
            request.httpMethod = "POST"
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
            request.httpBody = try JSONSerialization.data(withJSONObject: body)
        }
        let data: Data, response: URLResponse
        do {
            (data, response) = try await Self.session.data(for: request)
        } catch let error as URLError where error.code == .cancelled {
            throw CancellationError()
        } catch {
            throw APIError.unreachable(device, error)
        }
        let status = (response as? HTTPURLResponse)?.statusCode ?? 0
        guard status == 200 else {
            throw APIError.response(status: status, body: data, from: device)
        }
        do {
            return try JSONDecoder().decode(T.self, from: data)
        } catch {
            throw APIError(kind: .rejected, message: "\(device.name) sent a reply this app doesn't understand.")
        }
    }
}

extension Optional where Wrapped == Int64 {
    /// A speed limit as the API takes it: a byte count, or null for unlimited.
    var json: Any { self.map { $0 as Any } ?? NSNull() }
}

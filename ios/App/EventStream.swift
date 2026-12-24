import Foundation

/// Follows a device's server-sent state events. Parsing and decoding happen on
/// a background queue; handlers run on the main queue, in order.
final class EventStream: NSObject, URLSessionDataDelegate {
    private let device: Device
    private let onEvent: (StateEvent) -> Void
    private let onEnd: (APIError) -> Void

    private var session: URLSession?
    private var parser = EventParser()
    private let decoder = JSONDecoder()
    private var status = 200
    private var errorBody = Data()

    init(device: Device, onEvent: @escaping (StateEvent) -> Void, onEnd: @escaping (APIError) -> Void) {
        self.device = device
        self.onEvent = onEvent
        self.onEnd = onEnd
    }

    /// `history` names the history already on hand, so it isn't sent again.
    func start(history: String?) {
        let config = URLSessionConfiguration.ephemeral
        // The daemon sends a keep-alive every 15 seconds.
        config.timeoutIntervalForRequest = 35
        config.urlCache = nil
        let queue = OperationQueue()
        queue.maxConcurrentOperationCount = 1
        queue.qualityOfService = .userInitiated
        let session = URLSession(configuration: config, delegate: self, delegateQueue: queue)
        self.session = session

        var url = URLComponents(url: device.url, resolvingAgainstBaseURL: false)!
        url.path = "/api/events"
        url.queryItems = [URLQueryItem(name: "delta", value: "true")]
        if let history = history { url.queryItems?.append(URLQueryItem(name: "history", value: history)) }
        var request = URLRequest(url: url.url!)
        request.setValue("text/event-stream", forHTTPHeaderField: "Accept")
        session.dataTask(with: request).resume()
    }

    /// Ends quietly: no handler runs once this returns on the main queue.
    func stop() {
        session?.invalidateAndCancel()
        session = nil
    }

    func urlSession(_: URLSession, dataTask _: URLSessionDataTask, didReceive response: URLResponse,
                    completionHandler: @escaping (URLSession.ResponseDisposition) -> Void) {
        status = (response as? HTTPURLResponse)?.statusCode ?? 0
        completionHandler(.allow)
    }

    func urlSession(_: URLSession, dataTask _: URLSessionDataTask, didReceive data: Data) {
        guard status == 200 else {
            if errorBody.count < 1 << 16 { errorBody.append(data) }
            return
        }
        for payload in parser.append(data) {
            guard let event = try? decoder.decode(StateEvent.self, from: payload) else { continue }
            DispatchQueue.main.async { [self] in
                if session != nil { onEvent(event) }
            }
        }
    }

    func urlSession(_ finished: URLSession, task _: URLSessionTask, didCompleteWithError error: Error?) {
        finished.finishTasksAndInvalidate()
        let failure = status == 200
            ? APIError.unreachable(device, error ?? URLError(.networkConnectionLost))
            : APIError.response(status: status, body: errorBody, from: device)
        DispatchQueue.main.async { [self] in
            guard session != nil else { return }
            session = nil
            onEnd(failure)
        }
    }
}

/// Splits an event stream into the `data` of each event. The daemon writes
/// each event's JSON on one line, and the event names add nothing a decoded
/// `StateEvent` doesn't show, so other lines are skipped.
struct EventParser {
    private var buffer = Data()
    private static let prefix = Data("data:".utf8)

    mutating func append(_ data: Data) -> [Data] {
        // Only new bytes can hold a line ending: large events arrive in many pieces.
        var searchFrom = buffer.count
        buffer.append(data)
        var lineStart = 0
        var payloads: [Data] = []
        while let newline = buffer[searchFrom...].firstIndex(of: 0x0A) {
            let line = buffer[lineStart..<newline]
            if line.starts(with: Self.prefix) { payloads.append(Data(line.dropFirst(Self.prefix.count))) }
            lineStart = newline + 1
            searchFrom = lineStart
        }
        if lineStart > 0 { buffer = Data(buffer[lineStart...]) }
        return payloads
    }
}

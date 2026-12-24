import SwiftUI

extension Starlink {
    var tint: Color {
        switch health {
        case .fine: return .flow
        case .struggling: return .orange
        case .down: return .red
        }
    }
}

/// Starlink at a glance, on the downloads screen.
struct StarlinkRow: View {
    @EnvironmentObject private var session: Session
    @EnvironmentObject private var model: StarlinkModel

    var body: some View {
        if let star = model.status, star.present {
            NavigationLink { StarlinkView() } label: {
                HStack(spacing: 10) {
                    Circle().fill(star.tint).frame(width: 8, height: 8)
                    VStack(alignment: .leading, spacing: 1) {
                        Text("Starlink").font(.subheadline.weight(.medium))
                        Text(star.alerts.first { $0.severity != "info" }?.text ?? star.summary)
                            .font(.footnote).foregroundColor(.secondary).lineLimit(1)
                    }
                    Spacer()
                    if session.link == .live {
                        VStack(alignment: .trailing, spacing: 1) {
                            Text("↓ \(Starlink.bits(star.download))")
                            Text("↑ \(Starlink.bits(star.upload))").foregroundColor(.secondary)
                        }
                        .font(.footnote.weight(.medium)).monospacedDigit()
                    }
                }
            }
        }
    }
}

/// The dish and router: connection, sky, network, and events.
struct StarlinkView: View {
    @EnvironmentObject private var session: Session
    @EnvironmentObject private var model: StarlinkModel
    @State private var window = StarlinkHistory.Window.quarter
    @State private var history: StarlinkHistory?
    @State private var network: StarlinkNetwork?
    @State private var networkError: String?
    @State private var events: [StarlinkEvent]?
    @State private var sky: SkyMap?
    @State private var showsSettings = false

    var body: some View {
        List {
            if let star = model.status, star.present {
                Section { headline(star) }
                notes(star)
                connection
                skySection(star)
                networkSection
                eventsSection
                hardware(star)
            }
        }
        .listStyle(.insetGrouped)
        .overlay {
            if model.status?.present != true {
                Placeholder(icon: "antenna.radiowaves.left.and.right.slash", title: "No Starlink here",
                            detail: "\(session.device?.name ?? "This device") isn't connected to a dish it can reach.") {}
            }
        }
        .navigationTitle("Starlink")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            Button { showsSettings = true } label: { Image(systemName: "slider.horizontal.3") }.accessibilityLabel("Starlink settings")
        }
        .sheet(isPresented: $showsSettings) { StarlinkSettingsSheet(settings: model.status?.settings ?? .init()).tint(.primary) }
        .task(id: window) {
            await poll(every: window == .quarter ? 2 : 30) { history = try await $0.ask("starlink_history", ["window": window.rawValue]) }
        }
        .task {
            await poll(every: 3) { api in
                do {
                    network = try await api.ask("starlink_network")
                    networkError = nil
                } catch let error as APIError { networkError = error.message }
            }
        }
        .task { await poll(every: 30) { events = try await $0.ask("starlink_events") } }
        .task { await poll(every: 60) { sky = try await $0.ask("starlink_sky") } }
    }

    private func poll(every seconds: Double, _ load: (API) async throws -> Void) async {
        while !Task.isCancelled {
            if session.link == .live, let api = session.api { try? await load(api) }
            try? await Task.sleep(nanoseconds: UInt64(seconds * 1e9))
        }
    }

    // MARK: Now

    private func headline(_ star: Starlink) -> some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 8) {
                Circle().fill(star.tint).frame(width: 10, height: 10)
                Text(star.summary).font(.headline)
                Spacer()
                Text(Format.duration(star.uptime).map { "up \($0)" } ?? "").font(.footnote).foregroundColor(.secondary)
            }
            HStack {
                speed("Download", star.download, .flow)
                speed("Upload", star.upload, .blue)
            }
            LazyVGrid(columns: Array(repeating: GridItem(.flexible(), alignment: .leading), count: 3), alignment: .leading, spacing: 12) {
                fact("Ping", star.latency.map { String(format: "%.0f ms", $0) } ?? "–")
                fact("Lost", Starlink.percent(star.loss), bad: star.loss > 0.05)
                fact("Power", star.power.map { String(format: "%.0f W", $0) } ?? "–")
                fact("Outages today", star.outages.count == 0 ? "None" : "\(star.outages.count) (\(Starlink.lasted(star.outages.seconds)))")
                fact("Sky blocked", Starlink.percent(star.obstructed), bad: star.obstructed > 0.04)
                fact("Devices", star.router.map { "\($0.devices)" } ?? "–")
            }
        }
        .monospacedDigit()
        .padding(.vertical, 8)
    }

    private func speed(_ title: String, _ bps: Double, _ tint: Color) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack(spacing: 5) {
                RoundedRectangle(cornerRadius: 2).fill(tint).frame(width: 9, height: 9)
                Text(title).font(.footnote).foregroundColor(.secondary)
            }
            Text(Starlink.bits(bps)).font(.system(.title2, design: .rounded).weight(.bold)).minimumScaleFactor(0.7).lineLimit(1)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .combine)
    }

    private func fact(_ title: String, _ value: String, bad: Bool = false) -> some View {
        VStack(alignment: .leading, spacing: 1) {
            Text(title).font(.caption).foregroundColor(.secondary)
            Text(value).font(.subheadline.weight(.medium)).foregroundColor(bad ? .orange : .primary)
        }
        .accessibilityElement(children: .combine)
    }

    @ViewBuilder private func notes(_ star: Starlink) -> some View {
        let texts = [star.restricted, star.update].compactMap { $0 }
        if !star.alerts.isEmpty || !texts.isEmpty {
            Section {
                ForEach(star.alerts) { alert in
                    Notice(text: alert.text, icon: alert.severity == "info" ? "info.circle.fill" : "exclamationmark.triangle.fill",
                           tint: alert.severity == "critical" ? .red : alert.severity == "warning" ? .orange : .secondary)
                }
                ForEach(texts, id: \.self) { Notice(text: $0, icon: "info.circle.fill", tint: .secondary) }
            }
        }
    }

    // MARK: Charts

    private var connection: some View {
        Section {
            Picker("Time range", selection: $window) {
                ForEach(StarlinkHistory.Window.allCases) { Text($0.rawValue).tag($0) }
            }
            .pickerStyle(.segmented)
            if let history = history {
                VStack(alignment: .leading, spacing: 18) {
                    LineChart(title: "Speed", detail: "\(Format.bytes(history.totals.downloaded)) down, \(Format.bytes(history.totals.uploaded)) up",
                              history: history, lines: [(.flow, history.download), (.blue, history.upload)], floor: 1e6) { Starlink.bits($0) }
                    LineChart(title: "Highest ping", detail: history.totals.latency.map { String(format: "%.0f ms on average", $0) } ?? "",
                              history: history, lines: [(.purple, history.latency)], floor: 50) { String(format: "%.0f ms", $0) }
                    LineChart(title: "Lost pings", detail: history.totals.success.map { String(format: "%.2f%% got through", $0 * 100) } ?? "",
                              history: history, lines: [(.orange, history.loss)], floor: 0.05) { Starlink.percent($0) }
                    if let energy = history.totals.energy {
                        LineChart(title: "Power", detail: energy >= 1000 ? String(format: "%.1f kWh", energy / 1000) : String(format: "%.0f Wh", energy),
                                  history: history, lines: [(.secondary, history.power)], floor: 50) { String(format: "%.0f W", $0) }
                    }
                }
                .padding(.vertical, 8)
                .opacity(history.window == window.rawValue ? 1 : 0.4)
            } else {
                ProgressView().frame(maxWidth: .infinity, minHeight: 160)
            }
        } header: { Text("Connection") }
    }

    // MARK: Sky

    private func skySection(_ star: Starlink) -> some View {
        Section {
            HStack(alignment: .center, spacing: 16) {
                SkyDome(sky: sky, aim: star.alignment).frame(width: 150, height: 150)
                VStack(alignment: .leading, spacing: 7) {
                    Text(star.obstructedNow ? "Something is in the way" : star.obstructed < 0.001 ? "Clear view" : "Blocked \(Starlink.percent(star.obstructed)) of the time")
                        .font(.subheadline.weight(.medium))
                    Text(star.alignment.advice).font(.footnote).foregroundColor(.secondary)
                    VStack(alignment: .leading, spacing: 3) {
                        key(.blue, "Clear")
                        key(.red, "Blocked")
                        HStack(spacing: 6) {
                            Circle().fill(Color.white).overlay(Circle().strokeBorder(Color.secondary)).frame(width: 9, height: 9)
                            Text("Points here")
                        }
                        HStack(spacing: 6) {
                            Circle().strokeBorder(Color.secondary, style: StrokeStyle(lineWidth: 1, dash: [2, 1.5])).frame(width: 9, height: 9)
                            Text("Best direction")
                        }
                    }
                    .font(.caption).foregroundColor(.secondary)
                }
                .fixedSize(horizontal: false, vertical: true)
            }
            .padding(.vertical, 6)
        } header: { Text("View of the sky") }
    }

    private func key(_ color: Color, _ text: String) -> some View {
        HStack(spacing: 6) {
            RoundedRectangle(cornerRadius: 2).fill(color).frame(width: 9, height: 9)
            Text(text)
        }
    }

    // MARK: Network

    @ViewBuilder private var networkSection: some View {
        if let network = network {
            ForEach(network.nodes) { node in
                Section {
                    ForEach(network.devices.filter { $0.node == node.name }) { DeviceRow(item: $0) }
                } header: {
                    HStack {
                        Text(node.name)
                        Spacer()
                        Text(node.online ? [node.hardware == node.name ? nil : node.hardware, node.main ? nil : node.link].compactMap { $0 }.joined(separator: ", ") : "not connected")
                            .textCase(nil)
                    }
                }
            }
        } else if let error = networkError {
            Section { Notice(text: error, tint: .orange) } header: { Text("Network") }
        }
    }

    // MARK: Events

    private var eventsSection: some View {
        Section {
            if let events = events {
                let shown = events.filter(\.matters)
                if shown.isEmpty { Text("Nothing to report").foregroundColor(.secondary) }
                ForEach(Array(shown.prefix(5).enumerated()), id: \.offset) { EventRow(event: $1) }
                if !events.isEmpty {
                    NavigationLink("All events") { StarlinkEventsView(events: events) }
                }
            } else {
                ProgressView().frame(maxWidth: .infinity)
            }
        } header: { Text("Events") }
    }

    private func hardware(_ star: Starlink) -> some View {
        Section {
            Detail("Dish", star.model)
            Detail("Dish software", star.software)
            if let router = star.router {
                Detail("Router", router.model)
                Detail("Router software", router.software)
                if let uptime = Format.duration(router.uptime) { Detail("Router up for", uptime) }
            }
        } header: { Text("Hardware") }
    }
}

private struct DeviceRow: View {
    let item: StarlinkNetwork.Item

    var body: some View {
        HStack(spacing: 12) {
            if let bars = item.bars {
                SignalBars(level: bars)
            } else {
                Image(systemName: "cable.connector").font(.footnote).foregroundColor(.secondary).frame(width: 18)
            }
            VStack(alignment: .leading, spacing: 1) {
                Text(item.name).font(.subheadline).lineLimit(1)
                Text([item.link == "wired" ? "Wired" : item.link, item.signal.map { String(format: "%.0f dBm", $0) }].compactMap { $0 }.joined(separator: ", "))
                    .font(.caption).foregroundColor(.secondary)
            }
            Spacer(minLength: 0)
            if item.download != nil {
                VStack(alignment: .trailing, spacing: 1) {
                    Text("↓ \(Starlink.bits(item.download))")
                    Text("↑ \(Starlink.bits(item.upload))")
                }
                .font(.caption.weight(.medium)).monospacedDigit()
                .foregroundColor((item.download ?? 0) + (item.upload ?? 0) > 100_000 ? .primary : .secondary)
            }
        }
    }
}

private struct SignalBars: View {
    let level: Int

    var body: some View {
        HStack(alignment: .bottom, spacing: 2) {
            ForEach(1..<5) { bar in
                RoundedRectangle(cornerRadius: 1)
                    .fill(bar <= level ? (level <= 1 ? Color.orange : .primary) : .track)
                    .frame(width: 3, height: 3 + CGFloat(bar) * 2.5)
            }
        }
        .frame(width: 18)
        .accessibilityLabel("Signal \(level) of 4")
    }
}

private struct EventRow: View {
    let event: StarlinkEvent

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: event.outage ? "wifi.slash" : event.severity == "info" ? "clock" : "exclamationmark.triangle")
                .foregroundColor(event.severity == "critical" ? .red : event.severity == "warning" ? .orange : .secondary)
                .font(.footnote).frame(width: 20)
            VStack(alignment: .leading, spacing: 1) {
                Text(event.count > 1 ? "\(event.title), \(event.count) times" : event.title).font(.subheadline)
                Text(Date(timeIntervalSince1970: event.at).formatted(.dateTime.weekday().day().month().hour().minute())).font(.caption).foregroundColor(.secondary)
            }
            Spacer(minLength: 0)
            if let seconds = event.seconds, event.outage || seconds > 1 {
                Text(Starlink.lasted(seconds)).font(.footnote).foregroundColor(.secondary).monospacedDigit()
            }
        }
    }
}

private struct StarlinkEventsView: View {
    enum Kind: String, CaseIterable { case important = "Important", outages = "Outages", all = "All" }

    let events: [StarlinkEvent]
    @State private var kind = Kind.important

    var body: some View {
        List {
            Picker("Kind", selection: $kind) { ForEach(Kind.allCases, id: \.self) { Text($0.rawValue).tag($0) } }
                .pickerStyle(.segmented).listRowInsets(EdgeInsets()).listRowBackground(Color.clear)
            ForEach(Array(events.filter { kind == .all || (kind == .outages ? $0.outage : $0.matters) }.enumerated()), id: \.offset) { EventRow(event: $1) }
        }
        .navigationTitle("Events")
        .navigationBarTitleDisplayMode(.inline)
    }
}

// MARK: - Drawings

/// Lines over time. Touching one reads off the values; a gap stays a gap.
private struct LineChart: View {
    let title: String
    let detail: String
    let history: StarlinkHistory
    let lines: [(color: Color, values: [Double?])]
    let floor: Double
    let format: (Double) -> String
    @State private var touched: Int?

    private var top: Double { max(floor, lines.flatMap(\.values).compactMap { $0 }.max() ?? 0) }
    private var count: Int { lines[0].values.count }

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            HStack(alignment: .firstTextBaseline) {
                Text(title).font(.footnote.weight(.semibold))
                Spacer()
                Text(readout ?? detail).font(.caption).foregroundColor(.secondary).monospacedDigit()
            }
            GeometryReader { proxy in
                ZStack(alignment: .topLeading) {
                    ForEach(0..<3) { line in
                        Rectangle().fill(Color.track).frame(height: 0.5).offset(y: proxy.size.height * CGFloat(line) / 2)
                    }
                    ForEach(Array(lines.enumerated()), id: \.offset) { _, line in
                        path(line.values, proxy.size).stroke(line.color, style: StrokeStyle(lineWidth: 1.5, lineCap: .round, lineJoin: .round))
                    }
                    if let touched = touched {
                        Rectangle().fill(Color.secondary).frame(width: 1).offset(x: x(touched, proxy.size.width))
                    }
                }
                .overlay(ScrubArea { place in
                    touched = place.map { min(count - 1, max(0, Int(($0 * CGFloat(count - 1)).rounded()))) }
                })
            }
            .frame(height: 76)
            HStack {
                Text(time(0))
                Spacer()
                Text("up to \(format(top))")
                Spacer()
                Text("now")
            }
            .font(.caption2).foregroundColor(.secondary).monospacedDigit()
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(title), \(detail), up to \(format(top))")
    }

    private var readout: String? {
        guard let touched = touched, touched < count else { return nil }
        let marks = lines.count > 1 ? ["↓ ", "↑ "] : [""]
        let values = zip(marks, lines).map { mark, line in mark + (line.values[touched].map(format) ?? "no data") }
        return ([time(touched)] + values).joined(separator: "  ")
    }

    private func time(_ index: Int) -> String {
        let date = Date(timeIntervalSince1970: history.start + Double(index) * history.step)
        return history.step * Double(count) > 2 * 86400
            ? date.formatted(.dateTime.day().month()) : date.formatted(.dateTime.hour().minute())
    }

    private func x(_ index: Int, _ width: CGFloat) -> CGFloat { CGFloat(index) / CGFloat(max(1, count - 1)) * width }

    private func path(_ values: [Double?], _ size: CGSize) -> Path {
        let top = self.top
        return Path { path in
            var drawing = false
            for (index, value) in values.enumerated() {
                guard let value = value else { drawing = false; continue }
                let point = CGPoint(x: x(index, size.width), y: size.height * (1 - CGFloat(min(1, value / top))))
                if drawing {
                    path.addLine(to: point)
                } else {
                    path.move(to: point)
                    // A lone point would be invisible.
                    path.addLine(to: CGPoint(x: point.x + 1, y: point.y))
                }
                drawing = true
            }
        }
    }
}

/// Reports how far across a sideways drag is, from 0 to 1, and nil at its end.
/// A SwiftUI drag gesture keeps the list around it from scrolling on iOS 15.
private struct ScrubArea: UIViewRepresentable {
    let onChange: (CGFloat?) -> Void

    final class Coordinator: NSObject, UIGestureRecognizerDelegate {
        var onChange: (CGFloat?) -> Void = { _ in }

        @objc func pan(_ pan: UIPanGestureRecognizer) {
            guard let view = pan.view, view.bounds.width > 0 else { return }
            let isOver = pan.state == .ended || pan.state == .cancelled || pan.state == .failed
            onChange(isOver ? nil : pan.location(in: view).x / view.bounds.width)
        }

        func gestureRecognizerShouldBegin(_ recognizer: UIGestureRecognizer) -> Bool {
            guard let pan = recognizer as? UIPanGestureRecognizer else { return true }
            let velocity = pan.velocity(in: pan.view)
            return abs(velocity.x) > abs(velocity.y)
        }
    }

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeUIView(context: Context) -> UIView {
        let view = UIView()
        let pan = UIPanGestureRecognizer(target: context.coordinator, action: #selector(Coordinator.pan))
        pan.delegate = context.coordinator
        view.addGestureRecognizer(pan)
        return view
    }

    func updateUIView(_: UIView, context: Context) { context.coordinator.onChange = onChange }
}

/// The dish's view from below: straight up in the middle, the horizon outside.
private struct SkyDome: View {
    let sky: SkyMap?
    let aim: Starlink.Alignment
    @State private var image: UIImage?

    var body: some View {
        GeometryReader { proxy in
            let radius = min(proxy.size.width, proxy.size.height) / 2 - 11
            ZStack {
                Circle().fill(Color(.tertiarySystemFill)).frame(width: radius * 2, height: radius * 2)
                if let image = image {
                    Image(uiImage: image).resizable().frame(width: radius * 2, height: radius * 2).clipShape(Circle())
                }
                Circle().strokeBorder(Color(.separator)).frame(width: radius * 2, height: radius * 2)
                ForEach(Array(["N", "E", "S", "W"].enumerated()), id: \.offset) { index, name in
                    Text(name).font(.system(size: 9, weight: .bold)).foregroundColor(.secondary)
                        .offset(offset(Double(index) * 90, 1, radius + 6))
                }
                if aim.desiredElevation > 0 {
                    Circle().strokeBorder(Color.white, style: StrokeStyle(lineWidth: 1.5, dash: [3, 2])).frame(width: 14, height: 14)
                        .offset(offset(aim.desiredAzimuth, share(aim.desiredElevation), radius))
                }
                if aim.elevation > 0 {
                    Circle().fill(Color.white).frame(width: 8, height: 8).shadow(radius: 1)
                        .offset(offset(aim.azimuth, share(aim.elevation), radius))
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .task(id: sky) { image = sky.flatMap(Self.draw) }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Map of the sky")
    }

    private func share(_ elevation: Double) -> Double { min(1, (90 - elevation) / (sky?.reach ?? 80)) }

    private func offset(_ azimuth: Double, _ share: Double, _ radius: CGFloat) -> CGSize {
        // Up is north, or where the dish points on maps that turn with it.
        let angle = (azimuth - (sky?.northUp == false ? aim.azimuth : 0)) * .pi / 180
        return CGSize(width: sin(angle) * share * radius, height: -cos(angle) * share * radius)
    }

    private static func draw(_ sky: SkyMap) -> UIImage? {
        let cells = Array(sky.cells.utf8)
        guard sky.size > 0, cells.count == sky.size * sky.size else { return nil }
        var pixels = [UInt8](repeating: 0, count: cells.count * 4)
        for (index, cell) in cells.enumerated() where cell != UInt8(ascii: ".") {
            let level = Int(cell) - 48
            let color: [Int] = level < 5 ? [240, 82, 82, 255] : [57, 135, 229, 120 + level * 14]
            // Colours are stored multiplied by their opacity.
            for part in 0..<3 { pixels[index * 4 + part] = UInt8(min(255, color[part] * color[3] / 255)) }
            pixels[index * 4 + 3] = UInt8(min(255, color[3]))
        }
        guard let data = CGDataProvider(data: Data(pixels) as CFData) else { return nil }
        let image = CGImage(width: sky.size, height: sky.size, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: sky.size * 4,
                            space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedLast.rawValue),
                            provider: data, decode: nil, shouldInterpolate: true, intent: .defaultIntent)
        return image.map(UIImage.init)
    }
}

// MARK: - Settings

struct StarlinkSettingsSheet: View {
    @EnvironmentObject private var session: Session
    @Environment(\.dismiss) private var dismiss
    @State private var draft: Starlink.Settings
    @State private var busy = false

    init(settings: Starlink.Settings) { _draft = State(initialValue: settings) }

    var body: some View {
        NavigationView {
            List {
                Section {
                    Toggle("Follow Starlink", isOn: $draft.enabled).tint(.flow)
                    Toggle("Outage alerts", isOn: $draft.alerts).tint(.flow)
                } footer: {
                    Text("\(session.device?.name ?? "The device") asks the dish over its own network. Alerts go to Discord once an outage of 30 seconds or more is over.")
                }
                Section {
                    TextField("192.168.100.1", text: $draft.dish).verbatimInput().keyboardType(.numbersAndPunctuation)
                } header: { Text("Dish address") }
                Section {
                    TextField("192.168.1.1", text: $draft.router).verbatimInput().keyboardType(.numbersAndPunctuation)
                } header: { Text("Router address") } footer: { Text("Leave these blank to find them.") }
            }
            .navigationTitle("Starlink settings")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Save") {
                        busy = true
                        Task {
                            if await session.update(["starlink": ["enabled": draft.enabled, "alerts": draft.alerts, "dish": draft.dish, "router": draft.router]]) { dismiss() }
                            busy = false
                        }
                    }
                    .disabled(busy)
                }
            }
        }
        .navigationViewStyle(.stack)
    }
}

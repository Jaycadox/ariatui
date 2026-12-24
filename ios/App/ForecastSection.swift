import SwiftUI

/// When a download or torrent will be done, how sure that is, and the steps
/// until then.
struct ForecastSection: View {
    let gid: String

    @EnvironmentObject private var session: Session
    @EnvironmentObject private var model: QueueModel
    @State private var phases: [ProjectionReply.Phase] = []

    var body: some View {
        if let forecast = model.forecasts[gid] {
            Section {
                VStack(alignment: .leading, spacing: 10) {
                    HStack(alignment: .firstTextBaseline) {
                        Text("Done around").foregroundColor(.secondary)
                        Spacer()
                        Text(Forecast.clock(forecast.likely)).font(.system(.title3, design: .rounded).weight(.bold))
                    }
                    if Forecast.clock(forecast.early) != Forecast.clock(forecast.late) { RangeBar(forecast: forecast) }
                    Text(forecast.reason + ((forecast.starts ?? 0) > 5 ? ". Starts around \(Forecast.clock(forecast.starts ?? 0))." : "."))
                        .font(.footnote).foregroundColor(.secondary)
                }
                .monospacedDigit()
                .padding(.vertical, 4)
                if phases.count > 1 {
                    ForEach(Array(phases.prefix(6).enumerated()), id: \.offset) { index, phase in
                        HStack {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(index == 0 ? "Now" : Forecast.clock(phase.start)).font(.subheadline.weight(.medium))
                                Text(reason(phase)).font(.footnote).foregroundColor(.secondary).lineLimit(1)
                            }
                            Spacer()
                            Text(phase.speed > 0 ? Format.speed(Int64(phase.speed)) : "Waiting").font(.subheadline).foregroundColor(.secondary)
                        }
                        .monospacedDigit()
                    }
                }
            } header: { Text("Forecast") }
            .task(id: gid) { await follow() }
        }
    }

    private func reason(_ phase: ProjectionReply.Phase) -> String {
        switch phase.end {
        case "done": return "Until it finishes"
        case "peer": return "Until \(phase.finishedPeer ?? "another download") finishes"
        case "schedule": return "Until the schedule changes"
        default: return "As the connection usually goes"
        }
    }

    private func follow() async {
        while !Task.isCancelled {
            if session.link == .live, let reply = try? await session.api?.projection(gid: gid) {
                phases = reply.projection?.phases ?? []
            }
            try? await Task.sleep(nanoseconds: 5_000_000_000)
        }
    }
}

/// Early and late with the likely time in between.
private struct RangeBar: View {
    let forecast: Forecast

    var body: some View {
        VStack(spacing: 5) {
            GeometryReader { proxy in
                let spread = max(1, forecast.late - forecast.early)
                let place = min(0.96, max(0.04, (forecast.likely - forecast.early) / spread))
                Capsule().fill(Color.track).frame(height: 5).frame(maxHeight: .infinity)
                Circle().fill(Color.flow).frame(width: 13, height: 13)
                    .position(x: proxy.size.width * place, y: proxy.size.height / 2)
            }
            .frame(height: 14)
            HStack {
                Text(Forecast.clock(forecast.early))
                Spacer()
                Text(Forecast.clock(forecast.late))
            }
            .font(.footnote).foregroundColor(.secondary)
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Between \(Forecast.clock(forecast.early)) and \(Forecast.clock(forecast.late))")
    }
}

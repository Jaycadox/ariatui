import SwiftUI

struct SpeedView: View {
    @EnvironmentObject private var session: Session
    @EnvironmentObject private var config: ConfigModel

    var body: some View {
        NavigationView {
            List {
                if session.hasState {
                    limits
                    if config.qbt.link == .connected, config.qbt.speed.sync, config.scheduler.effectiveLimit != nil {
                        Section { ShareBar().padding(.vertical, 6) } header: { Text("Shared with qBittorrent") }
                    }
                    ScheduleSection(scheduler: config.scheduler)
                }
            }
            .listStyle(.insetGrouped)
            .refreshable { await session.refresh() }
            .overlay { if !session.hasState { ConnectionPlaceholder() } }
            .deviceTitle("Speed")
        }
        .navigationViewStyle(.stack)
    }

    private var limits: some View {
        let scheduler = config.scheduler
        return Section {
            VStack(alignment: .leading, spacing: 12) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Limit now").font(.subheadline).foregroundColor(.secondary)
                    Text(Format.limit(scheduler.effectiveLimit))
                        .font(.system(.largeTitle, design: .rounded).weight(.bold)).monospacedDigit()
                    if scheduler.mode == .scheduled {
                        Text(scheduler.nextChange == "none" ? "No changes coming up" : "Changes at \(scheduler.nextChange)")
                            .font(.footnote).foregroundColor(.secondary)
                    }
                }
                Picker("Mode", selection: Binding(
                    get: { scheduler.mode },
                    set: { mode in Task { await session.update(["mode": mode.rawValue]) } }
                )) {
                    Text("Manual").tag(Scheduler.Mode.manual)
                    Text("Schedule").tag(Scheduler.Mode.scheduled)
                }
                .pickerStyle(.segmented)
            }
            .padding(.vertical, 6)
            LimitRow(title: "Manual limit", limit: setting("manual_limit", scheduler.manualLimit))
            LimitRow(title: "Usual connection speed", limit: setting("usual_internet_speed", scheduler.usualSpeed))
        } footer: {
            Text("Your usual speed makes time estimates realistic when the schedule has no limit.")
        }
    }

    private func setting(_ key: String, _ value: Int64?) -> Binding<Int64?> {
        Binding(get: { value }, set: { limit in Task { await session.update([key: limit.json]) } })
    }
}

/// The hourly plan: pick hours on the chart, then give them a limit.
private struct ScheduleSection: View {
    let scheduler: Scheduler
    @EnvironmentObject private var session: Session
    @State private var day: Int?
    @State private var from = 9
    @State private var to = 17
    @State private var copies = false
    @State private var syncs = false

    private static let days = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
    private static let longDays = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"]

    private var shownDay: Int { day ?? scheduler.weekday }
    private var plan: DayPlan { scheduler.plan(for: shownDay) }

    /// The chosen hours. An end at or before the start wraps past midnight.
    private var hours: Set<Int> {
        Set(to > from ? Array(from..<to) : Array(from..<24) + Array(0..<to))
    }

    var body: some View {
        Section {
            if let source = scheduler.source { SourceRow(source: source) }
            Button { syncs = true } label: { Label("Sync with another device…", systemImage: "arrow.triangle.2.circlepath") }
                .sheet(isPresented: $syncs) { SyncScheduleSheet().tint(.primary) }
            editor
                .disabled(scheduler.source != nil)
                .opacity(scheduler.source == nil ? 1 : 0.45)
        } header: {
            Text("Schedule")
        } footer: {
            if scheduler.mode == .manual { Text("Applies once the mode above is Schedule.") }
        }
        .sheet(isPresented: $copies) {
            CopyDaySheet(source: shownDay, names: Self.longDays) { targets in
                var week = (0..<7).map(scheduler.plan)
                for target in targets { week[target] = week[shownDay] }
                let limits = week.map { $0.map(\.json) }
                Task { await session.update(["weekly_schedule": limits], done: "Copied \(Self.longDays[shownDay])") }
            }
            .tint(.primary)
        }
    }

    private var editor: some View {
        Group {
            Toggle("Different plan each day", isOn: Binding(
                get: { scheduler.perDay },
                set: { on in Task { await session.update(["schedule_per_day": on]) } }
            ))
            .tint(.flow)
            VStack(spacing: 14) {
                if scheduler.perDay {
                    Picker("Day", selection: Binding(get: { shownDay }, set: { day = $0 })) {
                        ForEach(0..<7) { Text(Self.days[$0]).tag($0) }
                    }
                    .pickerStyle(.segmented)
                }
                HourChart(
                    plan: plan, selected: hours,
                    now: shownDay == scheduler.weekday || !scheduler.perDay ? scheduler.hour : nil
                ) { first, last in
                    from = first
                    to = (last + 1) % 24
                }
            }
            .padding(.vertical, 8)
            HStack {
                hourPicker("From", $from)
                Image(systemName: "arrow.right").font(.footnote).foregroundColor(.secondary)
                hourPicker("To", $to)
                Spacer()
                Text(selectionLimit).foregroundColor(.secondary).font(.subheadline).monospacedDigit()
            }
            LimitRow(title: "Limit these hours", limit: Binding(
                get: { hours.first.flatMap { plan[$0] } },
                set: { limit in save(plan.enumerated().map { hours.contains($0) ? limit : $1 }) }
            ))
            if scheduler.perDay {
                Button("Copy \(Self.longDays[shownDay]) to…") { copies = true }
            }
            Button("Remove all limits", role: .destructive) { save(DayPlan(repeating: nil, count: 24)) }
                .disabled(plan.allSatisfy { $0 == nil })
        }
    }

    private var selectionLimit: String {
        let limits = Set(hours.map { plan[$0] })
        return limits.count == 1 ? Format.limit(limits.first!) : "Mixed"
    }

    private func hourPicker(_ title: String, _ hour: Binding<Int>) -> some View {
        Picker(title, selection: hour) { ForEach(0..<24) { Text(Format.hour($0)).tag($0) } }
            .pickerStyle(.menu)
            .labelsHidden()
            .fixedSize()
            .accessibilityLabel(title)
    }

    private func save(_ plan: DayPlan) {
        let limits = plan.map(\.json)
        let patch: [String: Any] = scheduler.perDay
            ? ["weekday_schedule": ["weekday": shownDay, "limits": limits]]
            : ["daily_schedule": limits]
        Task { await session.update(patch) }
    }
}

/// One bar per hour on a log scale. Drag across to choose hours.
private struct HourChart: View {
    let plan: DayPlan
    let selected: Set<Int>
    let now: Int?
    let select: (Int, Int) -> Void
    @State private var anchor: Int?
    /// A drag that began vertically belongs to the page.
    @State private var scrolls = false

    var body: some View {
        VStack(spacing: 6) {
            GeometryReader { proxy in
                HStack(alignment: .bottom, spacing: 2) {
                    ForEach(0..<24, id: \.self) { hour in
                        RoundedRectangle(cornerRadius: 3, style: .continuous)
                            .fill(color(hour))
                            .frame(height: max(6, proxy.size.height * level(plan[hour])))
                            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom)
                            .background(alignment: .top) {
                                if hour == now {
                                    Circle().fill(Color.primary).frame(width: 5, height: 5).offset(y: -9)
                                }
                            }
                    }
                }
                .contentShape(Rectangle())
                .simultaneousGesture(drag(width: proxy.size.width))
            }
            .frame(height: 110)
            .padding(.top, 8)
            HStack {
                ForEach([0, 6, 12, 18], id: \.self) { hour in
                    Text(Format.hour(hour)).frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            .font(.caption2).foregroundColor(.secondary).monospacedDigit()
        }
        .animation(.easeOut(duration: 0.2), value: plan)
        .accessibilityElement()
        .accessibilityLabel("Hourly limits")
        .accessibilityValue(summary)
    }

    private func drag(width: CGFloat) -> some Gesture {
        DragGesture(minimumDistance: 8).onChanged { value in
            if anchor == nil, abs(value.translation.height) > abs(value.translation.width) { scrolls = true }
            guard !scrolls else { return }
            func hour(_ x: CGFloat) -> Int { min(23, max(0, Int(x / width * 24))) }
            let start = anchor ?? hour(value.startLocation.x)
            if anchor == nil { anchor = start }
            let end = hour(value.location.x)
            let range = (min(start, end), max(start, end))
            if selected != Set(range.0...range.1) {
                UISelectionFeedbackGenerator().selectionChanged()
                select(range.0, range.1)
            }
        }
        .onEnded { _ in
            anchor = nil
            scrolls = false
        }
    }

    private func color(_ hour: Int) -> Color {
        let base = plan[hour] == nil ? Color.flow : Color.orange
        return base.opacity(selected.contains(hour) ? 1 : 0.35)
    }

    /// 64 KB/s near the bottom, 64 MB/s and unlimited at the top.
    private func level(_ limit: Int64?) -> CGFloat {
        guard let limit = limit else { return 1 }
        return CGFloat(min(0.92, max(0.08, (log2(Double(max(limit, 1))) - 16) / 10 * 0.84 + 0.08)))
    }

    private var summary: String {
        var parts: [String] = []
        var start = 0
        for hour in 1...24 where hour == 24 || plan[hour] != plan[start] {
            parts.append("\(Format.hour(start)) to \(Format.hour(hour)): \(Format.limit(plan[start]))")
            start = hour
        }
        return parts.joined(separator: ", ")
    }
}

private struct CopyDaySheet: View {
    let source: Int
    let names: [String]
    let copy: (Set<Int>) -> Void
    @State private var targets = Set<Int>()
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationView {
            List(names.indices.filter { $0 != source }, id: \.self) { index in
                Button {
                    if targets.remove(index) == nil { targets.insert(index) }
                } label: {
                    HStack {
                        Text(names[index]).foregroundColor(.primary)
                        Spacer()
                        if targets.contains(index) { Image(systemName: "checkmark").font(.body.weight(.semibold)) }
                    }
                }
            }
            .navigationTitle("Copy \(names[source]) to")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Copy") {
                        copy(targets)
                        dismiss()
                    }
                    .disabled(targets.isEmpty)
                }
            }
        }
        .navigationViewStyle(.stack)
    }
}

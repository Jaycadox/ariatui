import SwiftUI

/// Says whose schedule this is, and lets go of it.
struct SourceRow: View {
    let source: Scheduler.Source
    @EnvironmentObject private var session: Session

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let error = source.error {
                Notice(text: "Can't sync with \(source.name): \(error). The last schedule stays in use.",
                       icon: "exclamationmark.triangle.fill", tint: .orange)
            } else {
                Notice(text: "In sync with \(source.name). Edit it there and it updates here.",
                       icon: "arrow.triangle.2.circlepath", tint: .flow)
            }
            Button("Stop syncing") {
                session.run("stop_schedule_sync", done: "\(session.device?.name ?? "This device") has its own schedule again")
            }
            .buttonStyle(.borderless)
            .font(.subheadline.weight(.semibold))
        }
        .padding(.vertical, 4)
    }
}

/// Copies the schedule from or to another machine, or keeps the two in sync.
/// The machines do the syncing themselves; the phone only sets it up.
struct SyncScheduleSheet: View {
    @EnvironmentObject private var store: DeviceStore
    @EnvironmentObject private var session: Session
    @EnvironmentObject private var config: ConfigModel
    @Environment(\.dismiss) private var dismiss
    @State private var pulls = true
    @State private var machines: [Machine]?
    @State private var problem: String?
    @State private var chosen: Machine?
    @State private var busy = false

    private var here: String { session.device?.name ?? "this device" }

    var body: some View {
        NavigationView {
            List {
                Section {
                    Picker("Direction", selection: $pulls) {
                        Text("Get from").tag(true)
                        Text("Send to").tag(false)
                    }
                    .pickerStyle(.segmented)
                    .listRowBackground(Color.clear)
                    .listRowInsets(EdgeInsets())
                } footer: {
                    Text(pulls ? "Replaces the schedule on \(here)." : "Replaces the other device's schedule with the one on \(here).")
                }
                Section {
                    if let problem = problem {
                        Notice(text: problem)
                    } else if let machines = machines {
                        if machines.isEmpty { Text("No other devices found.").foregroundColor(.secondary) }
                        ForEach(machines, content: row)
                    } else {
                        HStack(spacing: 10) {
                            ProgressView()
                            Text("Looking for your devices…").foregroundColor(.secondary)
                        }
                    }
                }
            }
            .disabled(busy)
            .navigationTitle("Sync schedule")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
            .confirmationDialog(
                chosen.map { pulls ? "Get the schedule from \($0.name)" : "Send the schedule to \($0.name)" } ?? "",
                isPresented: Binding(get: { chosen != nil }, set: { if !$0 { chosen = nil } }),
                titleVisibility: .visible,
                presenting: chosen
            ) { machine in
                Button("Keep in sync") { sync(machine, keep: true) }
                Button("Copy once") { sync(machine, keep: false) }
            } message: { machine in
                Text("Keeping in sync means \(pulls ? machine.name : here) decides, and \(pulls ? here : machine.name) follows every change.")
            }
        }
        .navigationViewStyle(.stack)
        .task { await load() }
    }

    private func row(_ machine: Machine) -> some View {
        Button { chosen = machine } label: {
            HStack {
                VStack(alignment: .leading, spacing: 2) {
                    Text(machine.name).foregroundColor(.primary)
                    if config.scheduler.source?.machine == machine.id {
                        Text("\(here) follows it").font(.footnote).foregroundColor(.secondary)
                    } else if machine.followsThis {
                        Text("Follows \(here)").font(.footnote).foregroundColor(.secondary)
                    }
                }
                Spacer()
                if busy, chosen == machine { ProgressView() }
                Image(systemName: "chevron.right").font(.footnote.weight(.semibold)).foregroundColor(Color(.tertiaryLabel))
            }
        }
    }

    private func load() async {
        guard let api = session.api else { return }
        guard config.access.deviceID != nil else {
            problem = "Update AriaTUI on \(here) to sync schedules."
            return
        }
        do {
            var found = try await api.machines()
            // The phone may know machines that aren't on the tailnet.
            let known = store.devices.filter { device in
                device.id != session.device?.id && device.machine != config.access.deviceID
                    && !found.contains { $0.id == device.machine }
            }
            found += known.map {
                Machine(name: $0.name, url: $0.url.absoluteString, id: $0.machine ?? $0.id.uuidString, followsThis: false)
            }
            machines = found
        } catch {
            problem = error.localizedDescription
        }
    }

    private func sync(_ machine: Machine, keep: Bool) {
        busy = true
        let done: String
        switch (pulls, keep) {
        case (true, true): done = "\(here) now follows \(machine.name)"
        case (true, false): done = "Copied the schedule from \(machine.name)"
        case (false, true): done = "\(machine.name) now follows \(here)"
        case (false, false): done = "Copied the schedule to \(machine.name)"
        }
        Task {
            let params: [String: Any] = ["machine": machine.url, "direction": pulls ? "pull" : "push", "keep": keep]
            // A failure shows as a toast, which this sheet would cover.
            if await session.perform("sync_schedule", params, done: done) {
                dismiss()
            } else {
                problem = session.toast?.text
            }
            busy = false
        }
    }
}

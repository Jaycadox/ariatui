import SwiftUI

/// A settings row showing a speed limit; opens the editor.
struct LimitRow: View {
    let title: String
    @Binding var limit: Int64?

    var body: some View {
        NavigationLink {
            LimitEditor(title: title, limit: $limit)
        } label: {
            HStack {
                Text(title)
                Spacer()
                Text(Format.limit(limit)).foregroundColor(.secondary).monospacedDigit()
            }
        }
    }
}

/// Picks a speed: a preset, or a number and a unit.
struct LimitEditor: View {
    let title: String
    @Binding var limit: Int64?

    static let presets: [Int64?] = [nil, 256 << 10, 1 << 20, 5 << 20, 10 << 20, 25 << 20, 50 << 20]

    @State private var number = ""
    @State private var megabytes = true
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        Form {
            Section {
                ForEach(Self.presets, id: \.self) { preset in
                    Button {
                        limit = preset
                        dismiss()
                    } label: {
                        HStack {
                            Text(Format.limit(preset)).foregroundColor(.primary)
                            Spacer()
                            if preset == limit { Image(systemName: "checkmark").font(.body.weight(.semibold)) }
                        }
                    }
                }
            }
            Section("Custom") {
                HStack {
                    TextField("Speed", text: $number).keyboardType(.decimalPad)
                    Picker("Unit", selection: $megabytes) {
                        Text("KB/s").tag(false)
                        Text("MB/s").tag(true)
                    }
                    .pickerStyle(.segmented)
                    .fixedSize()
                }
                Button("Use this speed") {
                    limit = custom
                    dismiss()
                }
                .disabled(custom == nil)
            }
        }
        .navigationTitle(title)
        .navigationBarTitleDisplayMode(.inline)
        .onAppear(perform: fill)
    }

    private var custom: Int64? { Self.parse(number, megabytes: megabytes) }

    static func parse(_ text: String, megabytes: Bool) -> Int64? {
        // Decimal pads type the region's separator.
        guard let value = Double(text.replacingOccurrences(of: ",", with: ".")), value > 0 else { return nil }
        let bytes = value * (megabytes ? 1_048_576 : 1024)
        return bytes < 1e15 ? Int64(bytes.rounded()) : nil
    }

    private func fill() {
        guard number.isEmpty, let limit = limit, !Self.presets.contains(limit) else { return }
        megabytes = limit >= 1 << 20
        let value = Double(limit) / (megabytes ? 1_048_576 : 1024)
        number = String(format: "%g", (value * 100).rounded() / 100)
    }
}

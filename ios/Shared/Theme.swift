import SwiftUI

extension Color {
    static let card = Color(.secondarySystemGroupedBackground)
    static let track = Color(.tertiarySystemFill)
    /// The colour of data moving: speeds, active downloads, healthy links.
    static let flow = Color("Flow")
}

extension Download {
    var tint: Color {
        if held { return .secondary }
        switch status {
        case .active, .complete: return .flow
        case .paused: return .orange
        case .error: return .red
        case .waiting, .removed, .unknown: return .secondary
        }
    }

    var statusText: String {
        if held { return "Waiting for its batch" }
        switch status {
        case .active: return speed > 0 ? "Downloading" : "Starting"
        case .waiting: return "Queued"
        case .paused: return "Paused"
        case .complete: return "Complete"
        case .error: return "Failed"
        case .removed: return "Removed"
        case .unknown: return "Unknown"
        }
    }
}

/// The one prominent button on a screen.
struct PrimaryButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.body.weight(.semibold))
            .frame(maxWidth: .infinity, minHeight: 50)
            .foregroundColor(Color(.systemBackground))
            // Not `.primary`, which turns translucent on top of a material.
            .background(Color(.label), in: RoundedRectangle(cornerRadius: 14, style: .continuous))
            .opacity(isEnabled ? (configuration.isPressed ? 0.7 : 1) : 0.25)
    }
}

/// A label with a long value that keeps both ends of a path visible.
struct Detail: View {
    let title: String
    let value: String

    init(_ title: String, _ value: String) {
        self.title = title
        self.value = value
    }

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 16) {
            Text(title)
            Spacer(minLength: 0)
            Text(value)
                .foregroundColor(.secondary)
                .lineLimit(3)
                .truncationMode(.middle)
                .multilineTextAlignment(.trailing)
                .monospacedDigit()
        }
        .contextMenu {
            Button { UIPasteboard.general.string = value } label: { Label("Copy", systemImage: "doc.on.doc") }
        }
    }
}

/// A footer under a section with text fields. It is always there, even when
/// blank: iOS 15 rebuilds a section whose footer comes or goes, and a field
/// being typed in loses the keyboard.
struct FieldFooter: View {
    let text: String?
    var error: String?

    var body: some View {
        Text(error ?? text ?? "")
            .foregroundColor(error == nil ? .secondary : .red)
            .fixedSize(horizontal: false, vertical: true)
    }
}

/// A row that picks from a menu. On iOS 15 a menu picker drops its own label.
struct MenuRow<Title: View, Value: Hashable, Options: View>: View {
    @Binding var selection: Value
    @ViewBuilder let options: Options
    @ViewBuilder let title: Title

    var body: some View {
        HStack {
            title
            Spacer()
            Picker(selection: $selection) { options } label: { title }
                .pickerStyle(.menu)
                .labelsHidden()
                .fixedSize()
        }
    }
}

struct Notice: View {
    let text: String
    var icon = "exclamationmark.circle.fill"
    var tint = Color.red

    var body: some View {
        Label {
            // The daemon's messages start in lower case.
            Text(text.prefix(1).uppercased() + text.dropFirst()).foregroundColor(.primary)
        } icon: {
            Image(systemName: icon).foregroundColor(tint)
        }
        .font(.subheadline)
    }
}

extension View {
    /// For anything typed that a keyboard would try to "fix": links, paths, patterns.
    func verbatimInput() -> some View {
        autocapitalization(.none).disableAutocorrection(true)
    }
}

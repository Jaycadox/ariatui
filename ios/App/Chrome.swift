import SwiftUI

/// The navigation title that names the device and switches between them.
private struct DeviceTitle: ViewModifier {
    let title: String
    @EnvironmentObject private var store: DeviceStore
    @EnvironmentObject private var session: Session

    func body(content: Content) -> some View {
        content
            .navigationTitle(title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .principal) {
                    Menu {
                        ForEach(store.devices) { device in
                            Button { session.select(device) } label: {
                                if device.id == session.device?.id {
                                    Label(device.name, systemImage: "checkmark")
                                } else {
                                    Text(device.name)
                                }
                            }
                        }
                    } label: {
                        HStack(spacing: 6) {
                            LinkDot(link: session.link)
                            Text(session.device?.name ?? title).font(.headline).lineLimit(1)
                            if store.devices.count > 1 {
                                Image(systemName: "chevron.down").font(.caption2.weight(.bold)).foregroundColor(.secondary)
                            }
                        }
                        .foregroundColor(.primary)
                    }
                    .disabled(store.devices.count < 2)
                    .accessibilityLabel("Device: \(session.device?.name ?? "none"), \(session.link.text)")
                }
            }
            .safeAreaInset(edge: .top, spacing: 0) { LostBanner() }
    }
}

extension View {
    func deviceTitle(_ title: String) -> some View { modifier(DeviceTitle(title: title)) }
}

extension Session.Link {
    var text: String {
        switch self {
        case .live: return "connected"
        case .connecting: return "connecting"
        case .lost: return "not connected"
        }
    }
}

private struct LinkDot: View {
    let link: Session.Link

    var body: some View {
        Circle().fill(color).frame(width: 8, height: 8).animation(.default, value: link)
    }

    private var color: Color {
        switch link {
        case .live: return .flow
        case .connecting: return Color(.tertiaryLabel)
        case .lost: return .red
        }
    }
}

/// Says that what's on screen is old, and why.
private struct LostBanner: View {
    @EnvironmentObject private var session: Session

    var body: some View {
        if case .lost(let error) = session.link, session.hasState {
            HStack(spacing: 12) {
                Notice(text: error.message, icon: "wifi.slash")
                Spacer(minLength: 0)
                Button("Retry") { session.reconnect() }.font(.subheadline.weight(.semibold))
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 10)
            .background(.bar)
        }
    }
}

struct Placeholder<Action: View>: View {
    let icon: String
    let title: String
    let detail: String
    @ViewBuilder let action: Action

    var body: some View {
        VStack(spacing: 8) {
            Image(systemName: icon).font(.system(size: 40, weight: .light)).foregroundColor(.secondary).padding(.bottom, 4)
            Text(title).font(.headline)
            if !detail.isEmpty { Text(detail).font(.subheadline).foregroundColor(.secondary) }
            action.padding(.top, 10)
        }
        .multilineTextAlignment(.center)
        .padding(32)
    }
}

/// Shown until a device has answered for the first time.
struct ConnectionPlaceholder: View {
    @EnvironmentObject private var session: Session

    var body: some View {
        if case .lost(let error) = session.link {
            Placeholder(
                icon: error.kind == .forbidden ? "lock" : "wifi.slash",
                title: error.kind == .forbidden ? "This phone isn't let in" : "Can't connect",
                detail: error.kind == .forbidden
                    ? "\(error.message).\n\nConnect over Tailscale, or trust this network under Access in AriaTUI's web UI."
                    : error.message
            ) {
                Button("Try again") { session.reconnect() }.buttonStyle(PrimaryButtonStyle()).frame(width: 160)
            }
        } else {
            ProgressView()
        }
    }
}

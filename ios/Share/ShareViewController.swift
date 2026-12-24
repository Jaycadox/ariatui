import SwiftUI
import UniformTypeIdentifiers

/// The share sheet: takes the shared links and adds them to a device.
@objc(ShareViewController)
final class ShareViewController: UIViewController {
    override func viewDidLoad() {
        super.viewDidLoad()
        let root = ShareView(
            load: { [weak self] in await self?.sharedText() ?? "" },
            close: { [weak self] in self?.extensionContext?.completeRequest(returningItems: nil) }
        )
        let host = UIHostingController(rootView: root)
        addChild(host)
        host.view.frame = view.bounds
        host.view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        view.addSubview(host.view)
        host.didMove(toParent: self)
    }

    /// Everything shared, as text to look for links in. Apps often attach the
    /// same page as both a URL and text; `Links.find` drops the repeats.
    private func sharedText() async -> String {
        let items = extensionContext?.inputItems as? [NSExtensionItem] ?? []
        var urls: [String] = []
        var texts: [String] = []
        for provider in items.flatMap({ $0.attachments ?? [] }) {
            if provider.hasItemConformingToTypeIdentifier(UTType.url.identifier) {
                let item = try? await provider.loadItem(forTypeIdentifier: UTType.url.identifier)
                if let url = item as? URL, Links.isDownloadable(url) { urls.append(url.absoluteString) }
            } else if provider.hasItemConformingToTypeIdentifier(UTType.plainText.identifier) {
                let item = try? await provider.loadItem(forTypeIdentifier: UTType.plainText.identifier)
                if let text = item as? String { texts.append(text) }
            }
        }
        // Text next to a URL is usually its title or a caption.
        return (urls.isEmpty ? texts : urls).joined(separator: " ")
    }
}

private struct ShareView: View {
    let load: () async -> String
    let close: () -> Void

    @StateObject private var store = DeviceStore()
    @State private var model: AddModel?

    var body: some View {
        NavigationView {
            Group {
                if let model = model {
                    ShareForm(model: model, store: store, close: close)
                } else {
                    ProgressView()
                }
            }
            .navigationTitle("AriaTUI")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel", action: close) }
            }
        }
        .navigationViewStyle(.stack)
        .tint(.primary)
        .task {
            guard model == nil else { return }
            model = AddModel(text: await load(), device: store.selected)
        }
    }
}

private struct ShareForm: View {
    @ObservedObject var model: AddModel
    let store: DeviceStore
    let close: () -> Void

    /// Quick send falls back to the form as soon as anything goes wrong.
    @State private var isQuick = false

    var body: some View {
        content
            .task {
                guard store.quickSend, model.canSend else { return }
                isQuick = true
                await model.send()
            }
            .onChange(of: model.sending) { sending in
                switch sending {
                case .sent:
                    UINotificationFeedbackGenerator().notificationOccurred(.success)
                    DispatchQueue.main.asyncAfter(deadline: .now() + 0.9, execute: close)
                case .failed:
                    UINotificationFeedbackGenerator().notificationOccurred(.error)
                    isQuick = false
                case .idle, .busy:
                    break
                }
            }
    }

    @ViewBuilder private var content: some View {
        if store.devices.isEmpty {
            message("No devices yet", "Open AriaTUI and add the machine you want to download to.", icon: "desktopcomputer")
        } else if model.links.isEmpty {
            message("No link to download", "AriaTUI takes web, FTP and magnet links.", icon: "link")
        } else if case .sent(let name) = model.sending {
            message("Added to \(model.device?.name ?? "")", name, icon: "checkmark.circle.fill", tint: .flow)
        } else if isQuick {
            VStack(spacing: 14) {
                ProgressView()
                Text("Adding to \(model.device?.name ?? "")…").foregroundColor(.secondary)
            }
        } else {
            AddForm(model: model, devices: store.devices, editsLink: false)
        }
    }

    private func message(_ title: String, _ detail: String, icon: String, tint: Color = .secondary) -> some View {
        VStack(spacing: 10) {
            Image(systemName: icon).font(.system(size: 44)).foregroundColor(tint).padding(.bottom, 4)
            Text(title).font(.headline)
            Text(detail).font(.subheadline).foregroundColor(.secondary).lineLimit(3)
        }
        .multilineTextAlignment(.center)
        .padding(32)
    }
}

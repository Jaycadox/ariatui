# AriaTUI for iPhone

A remote for machines running AriaTUI: queue, qBittorrent's torrents and settings, history, speed limits and schedule, Starlink, folder rules, alerts, and access. Links and `.torrent` files shared to it, and magnet links you tap, are downloaded by the machine you choose, never by the phone. It is SwiftUI with no dependencies, for iOS 15.2 and later.

## Install

```bash
./build-ipa.sh        # writes ../dist/AriaTUI.ipa
```

The IPA is signed ad hoc for **TrollStore**: open it there and install. To use Xcode instead, open `AriaTUI.xcodeproj` and choose your team for the AriaTUI and Share targets. Both need the same app group; if `group.dev.jayphen.ariatui` is taken, change it in `Config/AriaTUI.entitlements` and `Shared/Devices.swift`.

Then pair a machine, as described in the [main README](../README.md#iphone-app).

## Layout

- `App/`: the app. `Session` holds the connection and state; `EventStream` follows `/api/events?delta=true`.
- `Share/`: the share extension.
- `App/SyncSchedule.swift` sets up schedule sync; the machines do it themselves.
- `App/TorrentsTab.swift`, `TorrentDetailView.swift`, and `QbtSettings.swift` are the qBittorrent side.
- `Shared/`: compiled into both: API client, models, saved devices, and the add form.

The app works with daemons from before pairing and the delta stream existed. Add those by address; they use much more data, because they send their whole history every second.

## Tests

```bash
xcodebuild test -project AriaTUI.xcodeproj -scheme AriaTUI \
  -destination 'platform=iOS Simulator,name=iPhone 13'
```

The UI tests are skipped unless `TEST_RUNNER_ARIATUI_URL` names a daemon. They add and cancel downloads on it and expect particular files, so read `UITests/WalkthroughTests.swift` first and use a spare one.

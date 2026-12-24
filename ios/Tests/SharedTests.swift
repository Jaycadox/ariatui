import XCTest

final class SharedTests: XCTestCase {
    func testPairingLinks() throws {
        let link = try XCTUnwrap(PairingLink("ariatui://pair?id=ab12&name=my+desktop&url=https://box.t.ts.net:39124"))
        XCTAssertEqual(link.name, "my desktop")
        XCTAssertEqual(link.machine, "ab12")
        XCTAssertEqual(link.url.absoluteString, "https://box.t.ts.net:39124")
        XCTAssertNil(PairingLink("https://example.com"))
        XCTAssertNil(PairingLink("ariatui://pair?name=x"))
        XCTAssertNil(PairingLink("ariatui://pair?url=javascript:alert(1)"))
    }

    func testAddresses() {
        XCTAssertEqual(Address.parse("192.168.1.5")?.absoluteString, "http://192.168.1.5:39123")
        XCTAssertEqual(Address.parse(" nas.lan:8080 ")?.absoluteString, "http://nas.lan:8080")
        XCTAssertEqual(Address.parse("https://box.ts.net/current")?.absoluteString, "https://box.ts.net")
        XCTAssertEqual(Address.parse("[::1]")?.absoluteString, "http://[::1]:39123")
        XCTAssertNil(Address.parse(""))
        XCTAssertNil(Address.parse("ftp://x"))
    }

    func testAddressesAreShownAsRoutes() throws {
        func route(_ url: String) -> String { Address.route(URL(string: url)!) }
        XCTAssertEqual(route("http://100.64.0.9:39123"), "Tailscale")
        XCTAssertEqual(route("http://box.t.ts.net:39123"), "Tailscale")
        XCTAssertEqual(route("https://box.t.ts.net:39124"), "Tailscale HTTPS")
        XCTAssertEqual(route("http://192.168.1.5:39123"), "Local network")
        XCTAssertEqual(route("http://nas.lan:39123"), "nas.lan")
        XCTAssertEqual(try XCTUnwrap(PairingLink("ariatui://pair?name=100.64.0.1&url=http://100.64.0.1:1")).name, Device.unnamed)
    }

    func testDevicesTakeTheirRealNames() throws {
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "names"))
        defaults.removePersistentDomain(forName: "names")
        let old = [Device(name: "100.64.0.1", url: URL(string: "http://100.64.0.1:39123")!)]
        defaults.set(try JSONEncoder().encode(old), forKey: "devices")
        let store = DeviceStore(defaults: defaults)
        XCTAssertEqual(store.devices[0].name, Device.unnamed)
        store.learn(old[0].id, name: "computer", machine: "m1")
        XCTAssertEqual(store.devices[0].name, "computer")
        store.learn(old[0].id, name: "renamed", machine: "m2")
        XCTAssertEqual(store.devices[0].name, "computer")
        XCTAssertEqual(store.devices[0].machine, "m1")
    }

    func testPairingAgainUpdatesTheSameMachine() throws {
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "tests"))
        defaults.removePersistentDomain(forName: "tests")
        let store = DeviceStore(defaults: defaults)
        let first = store.pair(try XCTUnwrap(PairingLink("ariatui://pair?id=1&name=pc&url=http://192.168.1.5:1")))
        let second = store.pair(try XCTUnwrap(PairingLink("ariatui://pair?id=1&name=pc&url=https://pc.ts.net:2")))
        XCTAssertEqual(first.id, second.id)
        store.pair(try XCTUnwrap(PairingLink("ariatui://pair?id=2&name=nas&url=http://192.168.1.6:1")))
        XCTAssertEqual(DeviceStore(defaults: defaults).devices.map(\.url.absoluteString), ["https://pc.ts.net:2", "http://192.168.1.6:1"])
    }

    func testFindingLinks() {
        XCTAssertEqual(
            Links.find(in: "Look: https://a.com/x.iso, <magnet:?xt=urn:btih:abc>\nhttps://a.com/x.iso mailto:a@b.c http://"),
            ["https://a.com/x.iso", "magnet:?xt=urn:btih:abc"]
        )
    }

    func testFormatting() {
        XCTAssertEqual(Format.bytes(512), "512 B")
        XCTAssertEqual(Format.bytes(6_186_598_400), "5.8 GB")
        XCTAssertEqual(Format.limit(5 << 20), "5 MB/s")
        XCTAssertEqual(Format.limit(nil), "Unlimited")
        XCTAssertEqual(Format.percent(0.9999), "99%")
        XCTAssertEqual(Format.duration(3725), "1h 2m")
        XCTAssertEqual(Format.duration(59), "59s")
        XCTAssertNil(Format.duration(nil))
        XCTAssertEqual(LimitEditor.parse("2,5", megabytes: true), 2_621_440)
        XCTAssertNil(LimitEditor.parse("0", megabytes: true))
    }

    func testEventsArriveWholeHoweverTheyAreSplit() {
        let stream = Data("data: {\"a\":1}\n\n:\n\nevent: delta\ndata: {\"b\":2}\n\n".utf8)
        for size in 1...stream.count {
            var parser = EventParser()
            var payloads: [String] = []
            for start in stride(from: 0, to: stream.count, by: size) {
                let chunk = stream[start..<min(start + size, stream.count)]
                payloads += parser.append(Data(chunk)).map { String(decoding: $0, as: UTF8.self) }
            }
            XCTAssertEqual(payloads, [" {\"a\":1}", " {\"b\":2}"], "chunks of \(size)")
        }
    }

    func testDeltasMergeIntoTheLastState() throws {
        func item(_ gid: String, _ done: Int) -> String {
            """
            {"gid":"\(gid)","status":"active","name":"\(gid)","total_bytes":10,"completed_bytes":\(done),
             "download_speed_bps":0,"realtime_download_speed_bps":0,"upload_speed_bps":0,"queue_held":false}
            """
        }
        func event(_ json: String) throws -> StateEvent { try JSONDecoder().decode(StateEvent.self, from: Data(json.utf8)) }
        let full = try XCTUnwrap(event("{\"current_downloads\":[\(item("a", 1)),\(item("b", 1))]}").current)
        let changed = try event("{\"current_downloads_delta\":{\"changed\":[\(item("b", 5))]}}")
        XCTAssertNil(changed.scheduler)
        let next = try XCTUnwrap(changed.currentDelta).applied(to: full)
        XCTAssertEqual(next.map(\.completed), [1, 5])
        let moved = try XCTUnwrap(event("{\"current_downloads_delta\":{\"order\":[\"c\",\"b\"],\"changed\":[\(item("c", 0))]}}").currentDelta)
        XCTAssertEqual(moved.applied(to: next).map(\.gid), ["c", "b"])
    }

    @MainActor func testAdvancedOptionsMatchTheCLI() throws {
        let model = AddModel(device: nil)
        model.headers = "Accept: x\n\nCookie: a=b"
        model.connections = 4
        model.limit = 1 << 20
        model.otherOptions = "continue=true\nx=a=b"
        XCTAssertEqual(try model.options(), [
            "header": "Accept: x\nCookie: a=b", "max-connection-per-server": "4", "split": "4",
            "max-download-limit": "1048576", "continue": "true", "x": "a=b",
        ])
        model.headers = "nope"
        XCTAssertThrowsError(try model.options())
    }

    func testTorrentsOnlyBringWhatChanged() throws {
        let first = #"{"qbt_torrents":[{"hash":"a","name":"A","state":"downloading","seeds":1,"eta_seconds":9},{"hash":"b","name":"B","state":"new_state"}]}"#
        let torrents = try XCTUnwrap(JSONDecoder().decode(StateEvent.self, from: Data(first.utf8)).qbtTorrents)
        XCTAssertEqual(torrents[1].state, .unknown)
        let second = #"{"qbt_torrents_delta":{"changed":[{"hash":"a","seeds":4,"eta_seconds":null},{"hash":"c","name":"C","state":"idle"}],"order":["c","a"]}}"#
        let delta = try XCTUnwrap(JSONDecoder().decode(StateEvent.self, from: Data(second.utf8)).qbtDelta)
        let merged = delta.applied(to: torrents)
        XCTAssertEqual(merged.map(\.name), ["C", "A"])
        XCTAssertEqual(merged[1].seeds, 4)
        XCTAssertEqual(merged[1].state, .downloading)
        XCTAssertNil(merged[1].eta)
    }

    func testPreferenceValuesKeepTheirKind() throws {
        func value(_ json: String) throws -> Preference.Value { try JSONDecoder().decode([Preference.Value].self, from: Data("[\(json)]".utf8))[0] }
        XCTAssertEqual(try value("true"), .flag(true))
        XCTAssertEqual(try value("5").json as? Int64, 5)
        XCTAssertEqual(try value("1.5").json as? Double, 1.5)
        XCTAssertEqual(try value(#""x""#), .text("x"))
        XCTAssertEqual(try value("null"), .none)
    }

    /// Opens a real .torrent file and adds it to a real daemon, like the share
    /// sheet does. Needs `TEST_RUNNER_ARIATUI_URL` and `TEST_RUNNER_TORRENT_URL`.
    @MainActor
    func testOpeningATorrentFile() async throws {
        let environment = ProcessInfo.processInfo.environment
        guard let address = environment["ARIATUI_URL"].flatMap(URL.init), let link = environment["TORRENT_FILE"].flatMap(URL.init) else {
            throw XCTSkip("no daemon to test against")
        }
        let file = FileManager.default.temporaryDirectory.appendingPathComponent("lab.torrent")
        try await URLSession.shared.data(from: link).0.write(to: file)
        let model = AddModel(device: Device(name: "lab", url: address))
        await model.loadFolders()
        model.open([file])
        for _ in 0..<50 where model.files.isEmpty { try await Task.sleep(nanoseconds: 100_000_000) }
        XCTAssertEqual(model.files.count, 8)
        XCTAssert(model.toQbt)
        model.setPriority([0, 1], 0)
        model.paused = true
        XCTAssert(model.canSend)
        await model.send()
        XCTAssertEqual(model.sending, .sent("LibriVox - Sherlock Holmes"))
        // Now it's there, and offering it again says so.
        let again = AddModel(device: Device(name: "lab", url: address))
        await again.loadFolders()
        again.open([file])
        for _ in 0..<50 where again.opened.isEmpty { try await Task.sleep(nanoseconds: 100_000_000) }
        XCTAssertFalse(again.canSend)
    }

    func testStarlinkAndForecastsAreRead() throws {
        let json = """
        {"forecasts": {"all": {"likely": 60, "early": 50, "late": 90, "starts": null, "holds_back": "limit"}},
         "starlink": {"present": true, "settings": {"enabled": true, "dish": "", "router": "", "alerts": false}, "reachable": true, "state": "online",
          "summary": "Online", "download_bps": 82400000, "upload_bps": 9000, "latency_ms": null, "loss": 0.0, "power_watts": 40.5, "obstructed": 0.0019,
          "obstructed_now": false, "obstruction_seconds": 1, "uptime_seconds": 2, "model": "Standard", "software": "1", "update": null,
          "alignment": {"azimuth": 355, "elevation": 70, "desired_azimuth": 5, "desired_elevation": 61, "off_by": 12, "motorized": false, "tilt": 0, "uncertainty": 0},
          "alerts": [], "restricted": null, "router": null, "outages": {"count": 0, "seconds": 0, "longest_seconds": 0}, "something_new": 1}}
        """
        let event = try JSONDecoder().decode(StateEvent.self, from: Data(json.utf8))
        let star = try XCTUnwrap(event.starlink)
        XCTAssertEqual(star.health, .fine)
        XCTAssertEqual(star.alignment.advice, "For the best view, turn it 10° clockwise and tilt it 9° lower.")
        XCTAssertEqual(Starlink.bits(star.download), "82.4 Mbps")
        XCTAssertEqual(Starlink.bits(star.upload), "9 kbps")
        XCTAssertEqual(event.forecasts?["all"]?.reason, "The speed limit sets the pace")
    }
}

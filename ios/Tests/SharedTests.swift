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
}

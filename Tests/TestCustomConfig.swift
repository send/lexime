import Foundation

func testCustomConfig() {
    let dir = NSTemporaryDirectory() + "lexime-custom-config-\(UUID().uuidString)"
    try! FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(atPath: dir) }
    func write(_ name: String, _ content: String) {
        try! content.write(toFile: dir + "/" + name, atomically: true, encoding: .utf8)
    }
    func titles(_ failures: [EngineInitFailure]) -> [String] {
        DegradedStatus.rows(initFailures: failures, runtimeIssues: []).map { $0.title }
    }
    let settingsRow = DegradedStatus.title(for: .customSettings(detail: "x"))
    let romajiRow = DegradedStatus.title(for: .customRomaji(detail: "x"))
    assertTrue(settingsRow != romajiRow, "the two files need distinguishable rows")

    // The real loaders. Only files they refuse: one they accept would stay in
    // effect for the rest of this process.
    assertEqual(titles(CustomConfig.loadAll(from: dir)), [], "no file, nothing to report")
    write("romaji.toml", "a = \"あ\"\n")  // no [mappings]
    assertEqual(titles(CustomConfig.loadAll(from: dir)), [romajiRow], "romaji.toml alone (#446)")
    write("settings.toml", "broken {{{")
    let both = CustomConfig.loadAll(from: dir)
    assertEqual(titles(both), [settingsRow, romajiRow], "both failures show, not just the last")
    if case .customRomaji(let detail)? = both.last {
        assertTrue(detail.contains("mappings"), "the detail names the cause: \(detail)")
    }

    // Warnings are asked for once after a successful load, and never after a
    // failed one (asking would fix the config to the defaults).
    struct Refused: Error {}
    var asked: [String] = []
    func config(_ name: String, fails: Bool) -> CustomConfig {
        CustomConfig(
            fileName: name,
            load: { _ in if fails { throw Refused() } },
            warnings: {
                asked.append(name)
                return ["stray is not a key this version reads"]
            },
            failure: { .customRomaji(detail: $0) })
    }
    write("good.toml", "")
    write("bad.toml", "")
    let failures = CustomConfig.loadAll(
        [
            config("bad.toml", fails: true), config("good.toml", fails: false),
            config("absent.toml", fails: true),
        ], from: dir)
    assertEqual(failures.count, 1, "a failure does not stop the next file, an absent one is none")
    assertEqual(asked, ["good.toml"], "warnings only after a successful load")
}

import Foundation

/// One of the user's config files the engine reads at startup, each replacing
/// an embedded default whole.
///
/// Both files go through the one `load(from:)`, so neither can fail, or load
/// with something in it ignored, without being reported.
struct CustomConfig {
    let fileName: String
    /// Hands the file at the path to the engine; throws when it is unusable.
    let load: (String) throws -> Void
    /// What the loaded file has that the engine will not act on as written.
    /// Asked only after `load` succeeded: asking makes the engine read the
    /// config, and with none loaded that fixes it to the defaults.
    let warnings: () -> [String]
    let failure: (String) -> EngineInitFailure

    static let all = [
        CustomConfig(
            fileName: "settings.toml",
            load: { try settingsLoadConfig(path: $0) },
            warnings: { settingsLoadWarnings() },
            failure: { .customSettings(detail: $0) }),
        CustomConfig(
            fileName: "romaji.toml",
            load: { try romajiLoadConfig(path: $0) },
            warnings: { romajiLoadWarnings() },
            failure: { .customRomaji(detail: $0) }),
    ]

    /// Load every file present in `directory`; one failure per file that could
    /// not be used (the engine goes on with that file's defaults).
    static func loadAll(_ configs: [CustomConfig] = all, from directory: String)
        -> [EngineInitFailure]
    {
        configs.compactMap { $0.load(from: directory) }
    }

    /// The failure to record, or `nil` when the file is in effect or absent.
    private func load(from directory: String) -> EngineInitFailure? {
        let path = (directory as NSString).appendingPathComponent(fileName)
        guard FileManager.default.fileExists(atPath: path) else { return nil }
        do {
            try load(path)
        } catch {
            NSLog("Lexime: %@ could not be loaded: %@", path, "\(error)")
            return failure("\(error)")
        }
        NSLog("Lexime: Custom config loaded from %@", path)
        // The load succeeded, so without this the entry quietly does nothing,
        // or not what the file says, with no explanation anywhere (the kinds
        // are on the engine's `Settings::load_warnings`). Same treatment
        // `ConfigStore.reloadSnippets` gives an unusable snippet body.
        for warning in warnings() {
            NSLog("Lexime: %@: %@", path, warning)
        }
        return nil
    }
}

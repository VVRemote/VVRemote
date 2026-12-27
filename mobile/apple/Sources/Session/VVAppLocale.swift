import Foundation

enum VVAppLocale {
    static let languageStorageKey = "language"
    static let appearanceStorageKey = "appearance"

    static func resolveLanguageTag(preference: String,
                                   preferredLanguages: [String] = Locale.preferredLanguages) -> String {
        let normalized = preference.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if normalized.hasPrefix("zh") { return "zh-Hans" }
        if normalized.hasPrefix("en") { return "en" }
        let systemFirst = (preferredLanguages.first ?? "en").lowercased()
        return systemFirst.hasPrefix("zh") ? "zh-Hans" : "en"
    }

    static func locale(for preference: String,
                       preferredLanguages: [String] = Locale.preferredLanguages) -> Locale {
        Locale(identifier: resolveLanguageTag(preference: preference, preferredLanguages: preferredLanguages))
    }

    static func bundle(for languageTag: String, main: Bundle = .main) -> Bundle {
        if let path = main.path(forResource: languageTag, ofType: "lproj"),
           let localized = Bundle(path: path) {
            return localized
        }
        return main
    }

    static func string(_ key: String,
                       table: String? = nil,
                       preference: String? = nil,
                       defaults: UserDefaults = .standard) -> String {
        let pref = preference ?? (defaults.string(forKey: languageStorageKey) ?? "system")
        let tag = resolveLanguageTag(preference: pref)
        return bundle(for: tag).localizedString(forKey: key, value: nil, table: table)
    }

    static func format(_ key: String,
                       table: String? = nil,
                       preference: String? = nil,
                       defaults: UserDefaults = .standard,
                       _ args: [CVarArg]) -> String {
        let pref = preference ?? (defaults.string(forKey: languageStorageKey) ?? "system")
        let tag = resolveLanguageTag(preference: pref)
        let pattern = bundle(for: tag).localizedString(forKey: key, value: nil, table: table)
        return String(format: pattern, locale: Locale(identifier: tag), arguments: args)
    }
}

import SwiftUI

enum StreamProfile {
    // Values are persisted identifiers, independent of translated labels.
    static let sizes = ["1280×720", "1920×1080", "2048×1536", "2560×1440", "2732×2048", "3840×2160"]

    static func read(from defaults: UserDefaults = .standard, maxFPS: Int, hevc: Bool) -> VVStreamSettings {
        var stream = VVStreamSettings()
        if let size = defaults.string(forKey: "video.size"), sizes.contains(size) {
            let dimensions = size.split(separator: "×").compactMap { Int($0) }
            stream.width = dimensions[0]
            stream.height = dimensions[1]
        }
        let rate = defaults.integer(forKey: "video.rate")
        stream.fps = min([30, 60, 120].contains(rate) ? rate : 60, max(30, maxFPS))
        let mbps = defaults.integer(forKey: "video.mbps")
        stream.bitrateKbps = ((5...150).contains(mbps) ? mbps : 30) * 1_000
        switch defaults.string(forKey: "video.codec") {
        case "h264": stream.codec = .h264
        case "hevc" where hevc: stream.codec = .hevc
        default: stream.codec = nil
        }
        stream.virtualDisplay = defaults.bool(forKey: "video.virtual")
        stream.audio = defaults.object(forKey: "audio.enabled") as? Bool ?? true
        return stream
    }
}

struct StreamSettingsView: View {
    @Environment(\.dismiss) private var dismiss
    @AppStorage("appearance") private var appearance = "system"
    @AppStorage("video.size") private var resolution = "1920×1080"
    @AppStorage("video.rate") private var rate = 60
    @AppStorage("video.mbps") private var bitrate = 30
    @AppStorage("video.codec") private var codec = "auto"
    @AppStorage("video.virtual") private var virtual = false
    @AppStorage("audio.enabled") private var audio = true

    var body: some View {
        NavigationStack {
            Form {
                Section("settings.video") {
                    Picker("settings.resolution", selection: $resolution) {
                        ForEach(StreamProfile.sizes, id: \.self) { size in Text(verbatim: size).tag(size) }
                    }
                    Picker("settings.rate", selection: $rate) {
                        Text(verbatim: "30 FPS").tag(30)
                        Text(verbatim: "60 FPS").tag(60)
                        if UIScreen.main.maximumFramesPerSecond >= 120 {
                            Text(verbatim: "120 FPS").tag(120)
                        }
                    }
                    Picker("settings.codec", selection: $codec) {
                        Text("settings.negotiate").tag("auto")
                        Text(verbatim: "H.264").tag("h264")
                        if VVMediaPlayer.supportsHEVC {
                            Text(verbatim: "HEVC").tag("hevc")
                        }
                    }
                    VStack(spacing: 10) {
                        LabeledContent("settings.bitrate") {
                            Text(verbatim: "\(bitrate) Mbps").monospacedDigit().foregroundStyle(.secondary)
                        }
                        Slider(value: .init(get: { Double(bitrate) }, set: { bitrate = Int($0) }),
                               in: 5...150, step: 5)
                            .accessibilityLabel("settings.bitrate")
                            .accessibilityValue(Text(verbatim: "\(bitrate) Mbps"))
                    }
                    Toggle("settings.audio", isOn: $audio)
                }
                Section {
                    Toggle("settings.virtual", isOn: $virtual)
                } footer: {
                    Text("settings.virtualHelp")
                }
                Section("settings.appearance") {
                    Picker("settings.appearance", selection: $appearance) {
                        Text("appearance.system").tag("system")
                        Text("appearance.light").tag("light")
                        Text("appearance.dark").tag("dark")
                    }
                    .pickerStyle(.segmented)
                }
            }
            .navigationTitle("settings.title")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("action.done") { dismiss() }
                }
            }
        }
    }
}

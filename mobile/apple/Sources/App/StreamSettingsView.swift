import SwiftUI
import UIKit

enum StreamProfile {
    // Values are persisted identifiers, independent of translated labels.
    static let sizes = ["1280×720", "1920×1080", "2048×1536", "2560×1440", "2732×2048", "3840×2160"]
    static let supportedRates = [30, 60, 90, 120, 144]

    static func evenDimension(_ value: CGFloat, fallback: Int) -> Int {
        guard value.isFinite, value >= 320 else { return fallback }
        let rounded = Int(min(value, 8192).rounded())
        return min(8192, max(320, rounded - (rounded % 2)))
    }

    static func read(from defaults: UserDefaults = .standard, maxFPS: Int, hevc: Bool,
                     av1: Bool = false, edr: Bool = false, nativePixels: CGSize = .zero) -> VVStreamSettings {
        var stream = VVStreamSettings()
        let rawSize = defaults.string(forKey: "video.size")
        if rawSize == "native", nativePixels.width >= 320, nativePixels.height >= 240 {
            let longSide = max(nativePixels.width, nativePixels.height)
            let shortSide = min(nativePixels.width, nativePixels.height)
            stream.width = evenDimension(longSide, fallback: 2732)
            stream.height = evenDimension(shortSide, fallback: 2048)
        } else if let size = rawSize, sizes.contains(size) {
            let dimensions = size.split(separator: "×").compactMap { Int($0) }
            stream.width = dimensions[0]
            stream.height = dimensions[1]
        }

        let rate = defaults.integer(forKey: "video.rate")
        let desiredFPS = supportedRates.contains(rate) ? rate : 60
        stream.fps = min(desiredFPS, max(30, maxFPS))

        let mbps = defaults.integer(forKey: "video.mbps")
        stream.bitrateKbps = ((5...200).contains(mbps) ? mbps : 30) * 1_000

        let remoteMbps = defaults.integer(forKey: "video.remoteMbps")
        stream.remoteBitrateKbps = ((5...150).contains(remoteMbps) ? remoteMbps : 15) * 1_000
        switch defaults.string(forKey: "video.codec") {
        case "h264": stream.codec = .h264
        case "hevc" where hevc: stream.codec = .hevc
        case "av1" where av1: stream.codec = .av1
        default: stream.codec = nil
        }

        stream.virtualDisplay = defaults.bool(forKey: "video.virtual")
        if let rawMode = defaults.object(forKey: "video.displayMode") as? Int,
           let mode = VVVirtualDisplayMode(rawValue: rawMode) {
            stream.displayMode = mode
            stream.virtualDisplay = mode == .exclusive || mode == .extended
        } else if stream.virtualDisplay {
            stream.displayMode = .exclusive
        }

        stream.stretchToFit = defaults.bool(forKey: "video.stretch")
        stream.hdr10 = edr && defaults.bool(forKey: "video.hdr10")
        stream.localCursor = defaults.object(forKey: "video.localCursor") as? Bool ?? true
        stream.audio = defaults.object(forKey: "audio.enabled") as? Bool ?? true
        if let rawAudio = defaults.object(forKey: "audio.mode") as? Int,
           let mode = VVAudioOutputMode(rawValue: rawAudio) {
            stream.audioMode = mode
            stream.audio = mode != .host
        }
        stream.micUplink = defaults.bool(forKey: "audio.mic")
        stream.experimentsMask = defaults.integer(forKey: "video.experiments") & Int(VVStreamSettings.clientExperiments)
        return stream
    }
}

struct StreamSettingsView: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.openURL) private var openURL
    @EnvironmentObject private var store: VVAppStore
    @ObservedObject private var updater = VVAppUpdater.shared
    @AppStorage("video.size") private var resolution = "1920×1080"
    @AppStorage("video.rate") private var rate = 60
    @AppStorage("video.mbps") private var bitrate = 30
    @AppStorage("video.remoteMbps") private var remoteBitrate = 15
    @AppStorage("video.codec") private var codec = "auto"
    @AppStorage("video.hdr10") private var hdr10 = false
    @AppStorage("video.localCursor") private var localCursor = true
    @AppStorage("video.displayMode") private var displayMode = UserDefaults.standard.bool(forKey: "video.virtual") ? 2 : 0
    @AppStorage("video.stretch") private var stretch = false
    @AppStorage("audio.mode") private var audioMode = (UserDefaults.standard.object(forKey: "audio.enabled") as? Bool) == false ? 1 : 0
    @AppStorage("audio.mic") private var micUplink = false
    @AppStorage("input.sensitivity") private var sensitivity = 1.35
    @AppStorage("input.accelerate") private var accelerate = true
    @AppStorage("input.capsEsc") private var capsEsc = false
    @AppStorage("clipboard.sync") private var clipboardSync = true

    @AppStorage(VVAppUpdater.autoCheckKey) private var autoCheckUpdates = true
    @AppStorage(VVAppUpdater.previewsKey) private var previewUpdates = false
    @State private var checkedManually = false

    private var nativeLabel: String {
        let px = UIScreen.main.nativeBounds.size
        let w = StreamProfile.evenDimension(max(px.width, px.height), fallback: 2732)
        let h = StreamProfile.evenDimension(min(px.width, px.height), fallback: 2048)
        return "\(w)×\(h)"
    }

    var body: some View {
        NavigationStack {
            Form {
                videoSection
                Section {
                    Picker("settings.displayMode", selection: $displayMode) {
                        Text("display.mirror").tag(0)
                        Text("display.extended").tag(1)
                        Text("display.exclusive").tag(2)
                        Text("display.physicalResize").tag(3)
                    }
                    Toggle("settings.stretch", isOn: $stretch)
                } header: {
                    Text("settings.displaySection")
                } footer: {
                    Text("settings.virtualHelp")
                }

                Section("settings.audioSection") {
                    Picker("settings.audioRoute", selection: $audioMode) {
                        Text("audio.ipad").tag(0)
                        Text("audio.host").tag(1)
                        Text("audio.both").tag(2)
                    }
                    Toggle("settings.micUplink", isOn: $micUplink)
                }

                Section("settings.inputSection") {
                    VStack(spacing: 8) {
                        LabeledContent("settings.trackpadSensitivity") {
                            Text(verbatim: String(format: "%.2f×", sensitivity))
                                .monospacedDigit().foregroundStyle(.secondary)
                        }
                        Slider(value: $sensitivity, in: 0.5...3.0, step: 0.05)
                    }
                    Toggle("settings.trackpadAccel", isOn: $accelerate)
                    Toggle("settings.capsEsc", isOn: $capsEsc)
                    Toggle("settings.clipboardSync", isOn: $clipboardSync)
                }

                Section("settings.appearance") {
                    Picker("settings.appearance", selection: $store.appearance) {
                        Text("appearance.system").tag("system")
                        Text("appearance.light").tag("light")
                        Text("appearance.dark").tag("dark")
                    }
                    .pickerStyle(.segmented)
                    Picker("settings.language", selection: $store.language) {
                        Text("language.system").tag("system")
                        Text(verbatim: "简体中文").tag("zh-Hans")
                        Text(verbatim: "English").tag("en")
                    }
                }
                updatesSection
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

    private var videoSection: some View {
        Section("settings.video") {
            Picker("settings.resolution", selection: $resolution) {
                HStack {
                    Text("settings.nativeRetina")
                    Text(verbatim: "(\(nativeLabel))")
                }.tag("native")
                ForEach(StreamProfile.sizes, id: \.self) { size in
                    Text(verbatim: size).tag(size)
                }
            }
            Picker("settings.rate", selection: $rate) {
                let maxHz = max(60, UIScreen.main.maximumFramesPerSecond)
                ForEach(StreamProfile.supportedRates.filter { $0 <= maxHz }, id: \.self) { hz in
                    Text(verbatim: "\(hz) FPS").tag(hz)
                }
            }
            Picker("settings.codec", selection: $codec) {
                Text("settings.negotiate").tag("auto")
                Text(verbatim: "H.264").tag("h264")
                if VVMediaPlayer.supportsHEVC {
                    Text(verbatim: "HEVC").tag("hevc")
                }
                if VVMediaPlayer.supportsAV1 {
                    Text(verbatim: "AV1").tag("av1")
                }
            }
            if VVMediaPlayer.displaySupportsEDR {
                Toggle("settings.hdr10", isOn: $hdr10)
            }
            Toggle("settings.localCursor", isOn: $localCursor)
            VStack(spacing: 10) {
                LabeledContent("settings.bitrate") {
                    Text(verbatim: "\(bitrate) Mbps").monospacedDigit().foregroundStyle(.secondary)
                }
                Slider(value: .init(get: { Double(bitrate) }, set: { bitrate = Int($0) }),
                       in: 5...200, step: 5)
                    .accessibilityLabel("settings.bitrate")
                    .accessibilityValue(Text(verbatim: "\(bitrate) Mbps"))
            }
            VStack(spacing: 10) {
                LabeledContent("settings.remoteBitrate") {
                    Text(verbatim: "\(remoteBitrate) Mbps").monospacedDigit().foregroundStyle(.secondary)
                }
                Slider(value: .init(get: { Double(remoteBitrate) }, set: { remoteBitrate = Int($0) }),
                       in: 5...150, step: 5)
                    .accessibilityLabel("settings.remoteBitrate")
                    .accessibilityValue(Text(verbatim: "\(remoteBitrate) Mbps"))
            }
        }
    }

    private var updatesSection: some View {
        Section("settings.updates") {
            LabeledContent("update.currentVersion") {
                Text(verbatim: updater.currentDisplayVersion)
                    .monospacedDigit()
                    .foregroundStyle(.secondary)
            }
            Toggle("update.autoCheck", isOn: $autoCheckUpdates)
                .onChange(of: autoCheckUpdates) {
                    updater.setAutoCheckEnabled(autoCheckUpdates)
                }
            Toggle("update.previews", isOn: $previewUpdates)
                .onChange(of: previewUpdates) {
                    updater.setIncludePreviews(previewUpdates)
                }
            if let report = updater.report, report.hasUpdate {
                let available = store.format("update.availableTitle", report.displayVersion)
                LabeledContent {
                    Button("update.openRelease") { openURL(report.releaseURL) }
                } label: {
                    Text(verbatim: available).font(.subheadline.weight(.medium))
                }
            } else if updater.lastManualError {
                Text("update.offline").font(.footnote).foregroundStyle(.red)
            } else if checkedManually, !updater.checking, updater.report?.hasUpdate == false {
                Text("update.upToDate").font(.footnote).foregroundStyle(.secondary)
            }
            Button {
                checkedManually = true
                Task { await updater.checkNow() }
            } label: {
                if updater.checking {
                    HStack(spacing: 8) {
                        ProgressView().controlSize(.small)
                        Text("update.checking")
                    }
                } else {
                    Text("update.checkNow")
                }
            }
            .disabled(updater.checking)
        }
    }
}

import SwiftUI
import UIKit

enum StreamProfile {
    // Values are persisted identifiers, independent of translated labels.
    private static let presets = [(1280, 720), (1920, 1080), (2048, 1536), (2560, 1440), (2732, 2048), (3840, 2160)]
    static let sizes = presets.map { "\($0.0)×\($0.1)" }
    static let supportedRates = [30, 60, 90, 120, 144]

    static func evenDimension(_ value: CGFloat, fallback: Int) -> Int {
        guard value.isFinite, value >= 320 else { return fallback }
        let rounded = Int(min(value, 8192).rounded())
        return min(8192, max(320, rounded - (rounded % 2)))
    }

    static func read(from defaults: UserDefaults = .standard, maxFPS: Int, hevc: Bool,
                     av1: Bool = false, edr: Bool = false, nativePixels: CGSize = .zero,
                     deviceID: String? = nil) -> VVStreamSettings {
        let config = VVDeviceOptions(deviceID, defaults: defaults)
        var stream = VVStreamSettings()
        let native = nativePixels.width >= 320 && nativePixels.height >= 240
        let matching = native ? min(144, max(30, maxFPS)) : 60
        // The host checks live resize requests against the initial offer. A
        // deliberately small launch preset must not disable the other choices.
        let w = evenDimension(max(nativePixels.width, nativePixels.height), fallback: 2732)
        let h = evenDimension(min(nativePixels.width, nativePixels.height), fallback: 2048)
        stream.editorLimits = VVVideoDimensions(width: max(w, presets.map { $0.0 }.max() ?? w),
                                                height: max(h, presets.map { $0.1 }.max() ?? h),
                                                fpsX100: min(144, max(30, maxFPS)) * 100)
        for tier in [VVRouteTier.lan, .meshP2P, .meshRelay] {
            stream.setRouteVideo(tier, size: config.value(tier.sizeKey, tier.defaultSize),
                                 rate: config.value(tier.rateKey, tier.defaultRate),
                                 native: nativePixels, maxFPS: maxFPS, automaticFPS: matching)
        }
        stream.bitrateKbps = bitrate(config.value(.localMbps, 30), fallback: 30)
        stream.remoteBitrateKbps = bitrate(config.value(.remoteMbps, 15), fallback: 15)
        stream.relayLimitKbps = min(12, max(2, config.value(.relayMbps, 12))) * 1_000
        switch config.value(.codec, "auto") {
        case "h264": stream.codec = .h264
        case "hevc" where hevc: stream.codec = .hevc
        case "av1" where av1: stream.codec = .av1
        default: stream.codec = nil
        }
        stream.displayMode = VVVirtualDisplayMode(rawValue: config.value(.display, 0)) ?? .mirror
        stream.virtualDisplay = stream.displayMode == .exclusive || stream.displayMode == .extended
        stream.stretchToFit = config.value(.stretch, false)
        stream.hdr10 = edr && config.value(.hdr, false)
        stream.localCursor = config.value(.cursor, true)
        stream.audioMode = VVAudioOutputMode(rawValue: config.value(.audio, 0)) ?? .controller
        stream.audio = stream.audioMode != .host
        stream.micUplink = config.value(.mic, false)
        stream.privacyScreen = config.value(.privacyScreen, false)
        stream.privacyCurtain = config.value(.privacyCurtain, false)
        stream.experimentsMask = config.value(.experiments, 0) & Int(VVStreamSettings.clientExperiments)
        return stream
    }

    static func bitrate(_ value: Int, fallback: Int) -> Int {
        ((2...250).contains(value) ? value : fallback) * 1_000
    }

    static func resolveVideo(_ stream: inout VVStreamSettings, size: String, rate: Int, pixels: CGSize,
                             maxFPS: Int, automaticFPS: Int) {
        stream.followHostResolution = size == "host"
        stream.followHostFrameRate = rate == -1
        if let index = sizes.firstIndex(of: size) {
            (stream.width, stream.height) = presets[index]
        } else if pixels.width >= 320 && pixels.height >= 240 {
            stream.width = evenDimension(max(pixels.width, pixels.height), fallback: 2732)
            stream.height = evenDimension(min(pixels.width, pixels.height), fallback: 2048)
        }
        let requested = supportedRates.contains(rate) ? rate : automaticFPS
        stream.fps = min(144, max(30, min(requested, maxFPS)))
    }
}

struct StreamSettingsView: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.openURL) private var openURL
    @EnvironmentObject private var store: VVAppStore
    @ObservedObject private var updater = VVAppUpdater.shared
    @StateObject private var options: VVDeviceOptions
    private let device: VVDevice?
    @State private var restoreAll = false
    @State private var restoreDefaults = false
    private var privacy: Bool { options.value(.privacyScreen, false) }

    init(device: VVDevice? = nil) {
        self.device = device
        _options = StateObject(wrappedValue: VVDeviceOptions(device?.id))
    }

    @AppStorage(VVAppUpdater.autoCheckKey) private var autoCheckUpdates = true
    @AppStorage(VVAppUpdater.previewsKey) private var previewUpdates = false
    @State private var checkedManually = false

    var body: some View {
        NavigationStack {
            Form {
                if let device {
                    Section {
                        LabeledContent("devices.streamSettings", value: device.name)
                        if options.overrides.isEmpty {
                            Label("profiles.following", systemImage: "link")
                        } else {
                            DisclosureGroup("profiles.custom") {
                                ForEach(options.overrides) { item in
                                    LabeledContent {
                                        Button("profiles.follow") { options.follow([item]) }.buttonStyle(.borderless)
                                    } label: { Text(item.label) }
                                }
                                Button("profiles.all", role: .destructive) { restoreAll = true }
                            }
                        }
                    } footer: { Text("profiles.help") }
                }
                VVRouteFields(options: options)
                Section("settings.video") {
                    Picker("settings.codec", selection: options.binding(.codec, "auto")) {
                        Text("settings.negotiate").tag("auto")
                        Text(verbatim: "H.264").tag("h264")
                        if VVMediaPlayer.supportsHEVC { Text(verbatim: "HEVC").tag("hevc") }
                        if VVMediaPlayer.supportsAV1 { Text(verbatim: "AV1").tag("av1") }
                    }
                    if VVMediaPlayer.displaySupportsEDR {
                        Toggle("settings.hdr10", isOn: options.binding(.hdr, false))
                    }
                }
                Section {
                    Picker("settings.displayMode", selection: privacy ? .constant(2) : options.binding(.display, 0)) {
                        Text("display.mirror").tag(0)
                        Text("display.extended").tag(1)
                        Text("display.exclusive").tag(2)
                        Text("display.physicalResize").tag(3)
                    }.disabled(privacy)
                    Toggle("settings.stretch", isOn: options.binding(.stretch, false))
                } header: { Text("settings.displaySection") }
                footer: { Text("settings.virtualHelp") }
                Section {
                    Toggle("stream.privacyScreen", isOn: options.binding(.privacyScreen, false))
                    Toggle("live.curtain", isOn: privacy ? .constant(true) : options.binding(.privacyCurtain, false))
                        .disabled(privacy)
                } header: { Text("live.privacy") }
                footer: { Text("live.privacyHelp") }
                Section("settings.audioSection") {
                    Picker("settings.audioRoute", selection: privacy ? .constant(0) : options.binding(.audio, 0)) {
                        Text("audio.ipad").tag(0)
                        Text("audio.host").tag(1)
                        Text("audio.both").tag(2)
                    }.disabled(privacy)
                    Toggle("settings.micUplink", isOn: options.binding(.mic, false))
                }
                Section("settings.inputSection") {
                    Toggle("settings.localCursor", isOn: options.binding(.cursor, true))
                    Toggle("stream.trackpad", isOn: options.binding(.trackpad, false))
                    Toggle("mouse.virtual", isOn: options.binding(.virtualMouse, false))
                    Toggle("stream.relativeMouse", isOn: options.binding(.relative, false))
                    VStack(spacing: 8) {
                        LabeledContent("settings.trackpadSensitivity") {
                            Text(verbatim: String(format: "%.2f×", options.value(.gain, 1.35)))
                                .monospacedDigit().foregroundStyle(.secondary)
                        }
                        Slider(value: options.binding(.gain, 1.35), in: 0.5...3.0, step: 0.05)
                            .accessibilityLabel("settings.trackpadSensitivity")
                    }
                    Toggle("settings.trackpadAccel", isOn: options.binding(.accelerate, true))
                    Toggle("settings.capsEsc", isOn: options.binding(.caps, false))
                    VVClipboardOptions(options: options)
                }
                Section {
                    Toggle("stream.hud", isOn: options.binding(.hud, false))
                    if VVPictureInPicture.supported {
                        Toggle("settings.pictureInPicture", isOn: options.binding(.pip, false))
                    }
                } header: { Text("settings.playback") }
                footer: { if VVPictureInPicture.supported { Text("settings.pictureHelp") } }
                Section("exp.title") {
                    let mask = UInt32(truncatingIfNeeded: options.value(.experiments, 0))
                    ForEach(InputMapping.experimentKeys.indices, id: \.self) { index in
                        let item = InputMapping.experimentKeys[index]
                        let supported = (VVStreamSettings.clientExperiments & item.bit) != 0
                        Toggle(isOn: Binding(
                            get: { supported && (mask & item.bit) != 0 },
                            set: { on in
                                var next = UInt32(truncatingIfNeeded: options.value(.experiments, 0))
                                if on { next |= item.bit } else { next &= ~item.bit }
                                options.set(.experiments, Int(next & VVStreamSettings.clientExperiments))
                            }
                        )) {
                            VStack(alignment: .leading) {
                                Text(LocalizedStringKey(item.titleKey))
                                if !supported { Text("exp.unsupported").font(.caption).foregroundStyle(.secondary) }
                            }
                        }
                        .disabled(!supported)
                    }
                }
                if device == nil {
                    Section {
                        Button("live.reset", role: .destructive) { restoreDefaults = true }
                    } footer: { Text("live.resetHelp") }
                    Section("settings.appearance") {
                        Picker("settings.language", selection: $store.language) {
                            Text("language.system").tag("system")
                            Text(verbatim: "简体中文").tag("zh-Hans")
                            Text(verbatim: "English").tag("en")
                        }
                        Picker("settings.appearance", selection: $store.appearance) {
                            Text("appearance.system").tag("system")
                            Text("appearance.light").tag("light")
                            Text("appearance.dark").tag("dark")
                        }
                        .pickerStyle(.segmented)
                    }
                    updatesSection
                }
            }
            .navigationTitle(device == nil ? Text("settings.title") : Text("devices.streamSettings"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("action.done") { dismiss() }
                }
            }
            .confirmationDialog("profiles.confirm", isPresented: $restoreAll, titleVisibility: .visible) {
                Button("profiles.all", role: .destructive) { options.follow(options.overrides) }
                Button("action.cancel", role: .cancel) {}
            }
            .confirmationDialog("live.resetConfirm", isPresented: $restoreDefaults, titleVisibility: .visible) {
                Button("live.reset", role: .destructive) { options.resetStreamDefaults() }
                Button("action.cancel", role: .cancel) {}
            } message: { Text("live.resetHelp") }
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
            Link("update.releases", destination: VVAppUpdater.officialReleasesPage)
        }
    }
}

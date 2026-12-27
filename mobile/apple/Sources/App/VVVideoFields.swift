import SwiftUI
import UIKit

struct VVVideoFields: View {
    @Binding var size: String
    @Binding var rate: Int

    var body: some View {
        let screen = VVMediaPlayer.activeScreen
        let px = screen?.nativeBounds.size ?? .zero
        let w = StreamProfile.evenDimension(max(px.width, px.height), fallback: 2732)
        let h = StreamProfile.evenDimension(min(px.width, px.height), fallback: 2048)
        let maximum = min(144, max(30, screen?.maximumFramesPerSecond ?? 60))
        Picker("settings.resolution", selection: $size) {
            (Text("settings.nativeRetina") + Text(verbatim: " (\(w)×\(h))")).tag("native")
            Text("settings.followHost").tag("host")
            ForEach(StreamProfile.sizes, id: \.self) { item in Text(verbatim: item).tag(item) }
        }
        Picker("settings.rate", selection: $rate) {
            (Text("settings.nativeRate") + Text(verbatim: " (\(maximum) Hz)")).tag(0)
            Text("settings.followHost").tag(-1)
            ForEach(StreamProfile.supportedRates.filter { $0 <= maximum || $0 == rate }, id: \.self) { fps in
                Text(verbatim: "\(fps) FPS").tag(fps)
            }
        }
    }
}

struct VVBitrateField: View {
    let title: LocalizedStringKey
    @Binding var value: Int
    var maximum = 250

    var body: some View {
        VStack(spacing: 6) {
            Stepper(value: $value, in: 2...maximum) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(title)
                    Text(verbatim: "\(value) Mbps").monospacedDigit().foregroundStyle(.secondary)
                }
            }
            Slider(value: Binding(get: { Double(value) }, set: { value = Int($0.rounded()) }),
                   in: 2...Double(maximum), step: 1)
                .accessibilityLabel(Text(title))
                .accessibilityValue(Text(verbatim: "\(value) Mbps"))
        }
    }
}

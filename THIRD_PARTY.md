# Sources and acknowledgements

VV Remote integrates modified upstream projects. This distribution was assembled for the 1.0.0 release in December 2026. The changes cover the desktop application, display and input paths, streaming and routing code, Android client, packaging, tests and documentation. Each upstream copyright notice and license remains applicable to the files it covers. The root [GPLv3](LICENSE) applies to the combined application and VV Remote additions unless a component specifies a different license.

## Source trees included in this repository

| Project | How VV Remote uses it | Terms |
| --- | --- | --- |
| [Artemis / Moonlight Android](https://github.com/ClassicOldSong/moonlight-android) and [Moonlight Android](https://github.com/moonlight-stream/moonlight-android) | The Android client, decoder, input handling and device UI build on these projects. | [GPLv3](mobile/moonlight-android/LICENSE.txt) |
| [Moonlight Common C](https://github.com/ClassicOldSong/moonlight-common-c) and [ENet](https://github.com/lsalzman/enet) | Native Android streaming and transport components | [GPLv3](mobile/moonlight-android/app/src/main/jni/moonlight-core/moonlight-common-c/LICENSE.txt) and [ENet license](mobile/moonlight-android/app/src/main/jni/moonlight-core/moonlight-common-c/enet/LICENSE) |
| [Vibepollo](https://github.com/Nonary/Vibepollo), [Apollo](https://github.com/ClassicOldSong/Apollo) and [Sunshine](https://github.com/LizardByte/Sunshine) | Host code and the shared desktop session and IPC implementation | [GPLv3](server/Vibepollo/LICENSE) and [upstream notices](server/Vibepollo/NOTICE) |
| [Moonlight Qt](https://github.com/moonlight-stream/moonlight-qt) | Selected native streaming and rendering sources under the desktop worker | [GPLv3](desktop/stage-worker/vendor/moonlight-qt/LICENSE) |
| [EasyTier](https://github.com/EasyTier/EasyTier) | Embedded mesh connectivity, route selection and NAT traversal. The [2.7.2](https://github.com/EasyTier/EasyTier/releases/tag/v2.7.2) fork incorporates five subsequent fixes from [EasyTier Nightly 08f0c3f](https://github.com/EasyTier/EasyTier/commit/08f0c3f81a31706f2afe64b1896b9ce25e5a66d4). | [LGPLv3](core/easytier-v2.7.2/LICENSE) |
| [VSP transport crate](core/easytier-v2.7.2/easytier-contrib/vibe-quic-core/Cargo.toml) | QUIC transport shared by desktop and Android | LGPLv3 as declared in the crate |
| [Opus 1.5.2](https://github.com/xiph/opus/tree/v1.5.2) | Android audio codec, built for each supported ABI | [BSD terms](mobile/moonlight-android/app/src/main/assets/licenses/Opus-1.5.2.txt) |
| [MiDaS](https://github.com/isl-org/MiDaS) | The optional Android stereo renderer uses a MiDaS v2 depth model | [MIT](mobile/moonlight-android/app/src/main/assets/licenses/MiDaS.txt) |

## Runtime and build dependencies

- [FFmpeg](https://ffmpeg.org/) provides video and audio processing. Windows uses GPL-enabled shared libraries pinned to [GyanD/codexffmpeg 8.1.2](https://github.com/GyanD/codexffmpeg/releases/tag/8.1.2) with SHA-256 verification and provenance recording in [desktop_windows.ps1](.github/ci/desktop_windows.ps1). Linux x86-64 statically links FFmpeg n9.1 and its media libraries from [LizardByte/build-deps](https://github.com/LizardByte/build-deps/releases/tag/v2026.1207.15500), the SDK used by Sunshine. The [source revisions](https://github.com/LizardByte/build-deps/blob/v2026.1207.15500/package-lock.cmake), [build scripts and patches](https://github.com/LizardByte/build-deps/tree/v2026.1207.15500) and [archive verification](.github/ci/desktop_linux_ffmpeg.sh) identify the build. Linux packages include FFmpeg, x264, x265, dav1d, SVT-AV1 and Opus notices in `licenses/FFmpeg-licenses.txt`.
- [SDL](https://github.com/libsdl-org/SDL), [Dear ImGui](https://github.com/ocornut/imgui) and [JSON for Modern C++](https://github.com/nlohmann/json) provide windowing, on-screen controls and data interchange. See [SDL2](desktop/stage-worker/licenses/SDL2.txt), [Dear ImGui](desktop/stage-worker/licenses/Dear-ImGui.txt) and [nlohmann/json](desktop/stage-worker/licenses/nlohmann-json.txt).
- [SudoVDA](https://github.com/SudoMaker/SudoVDA) and [Nefcon](https://github.com/nefarius/nefcon) support virtual displays on Windows. [ViGEmClient](https://github.com/nefarius/ViGEmClient) supports compatible virtual gamepad drivers. See the [display driver notices](desktop/stage-worker/licenses/SudoVDA.txt) and [ViGEmClient license](desktop/stage-worker/licenses/ViGEmClient.txt).
- [QR Code Generator for JavaScript](https://github.com/kazuhikoarase/qrcode-generator) 2.0.4 generates desktop pairing codes. Its MIT license is reproduced below.
- [Tauri](https://github.com/tauri-apps/tauri), [React](https://github.com/facebook/react), [Vite](https://github.com/vitejs/vite), [Tailwind CSS](https://github.com/tailwindlabs/tailwindcss), [Zustand](https://github.com/pmndrs/zustand) and [Lucide](https://github.com/lucide-icons/lucide) power the desktop workbench.
- [Quinn](https://github.com/quinn-rs/quinn), [Tokio](https://github.com/tokio-rs/tokio) and [rustls](https://github.com/rustls/rustls) support the transport. Android also uses [Opus](https://opus-codec.org/), [Mbed TLS 3.6.8](https://github.com/Mbed-TLS/mbedtls/releases/tag/mbedtls-3.6.8) ([Apache 2.0 option](mobile/moonlight-android/app/src/main/jni/moonlight-core/mbedtls/LICENSE)), [OpenCV](https://opencv.org/), [LiteRT](https://github.com/google-ai-edge/LiteRT) and [ZXing](https://github.com/zxing/zxing).

For dependency versions and build inputs, see the [desktop Cargo lockfile](desktop/src-tauri/Cargo.lock), [core Cargo lockfile](core/easytier-v2.7.2/Cargo.lock), [UI lockfile](desktop/ui-workspace/package-lock.json), [native build](desktop/stage-worker/CMakeLists.txt) and [Android build](mobile/moonlight-android/app/build.gradle). Third-party licenses remain in their source trees. Other projects' product names and marks belong to their respective owners.

## Desktop menu font

[Noto Sans SC](https://github.com/google/fonts/tree/a85815a42757630ce188fdad368c2dfc444d4773/ofl/notosanssc) is distributed under the [SIL Open Font License 1.1](desktop/stage-worker/licenses/NotoSansSC.txt). The desktop player embeds a static subset named VV Remote UI for its English and Simplified Chinese controls. The [subset generator](desktop/stage-worker/tools/subset_ui_font.py) records the source revision and changes.

## Apple builds

The macOS player uses Moonlight Qt's [Metal shader](desktop/stage-worker/vendor/moonlight-qt/shaders/vt_renderer.metal). The macOS build links SDL 2.32.10 and the [Darwin arm64 FFmpeg SDK](https://github.com/LizardByte/build-deps/releases/tag/v2026.1207.15500). The [build script](.github/ci/apple_desktop.sh) checks the archive digest and includes the SDK notices in the app's `Contents/Resources/licenses` directory. The [Dear ImGui Metal backend adjustment](desktop/stage-worker/cmake/AppleStage.cmake) keeps the existing Metal context alive through asynchronous buffer recycling.

[XcodeGen](https://github.com/yonaskolb/XcodeGen) generates the iPad Xcode project from its [project specification](mobile/apple/project.yml). The iPad client uses the shared VSP core and Apple's system media frameworks.

## Design references

[KuKu Remote](https://github.com/KUkuvm/kuku-remote) was consulted for design ideas. This project is independent of KuKu Remote.

## QR Code Generator for JavaScript

Copyright (c) 2009 Kazuhiko Arase

Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the “Software”), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED “AS IS”, WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.

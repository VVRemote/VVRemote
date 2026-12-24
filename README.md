<p align="center">
  <img src="desktop/ui-workspace/public/vv-remote.svg" alt="VV Remote" width="96">
</p>

# VV Remote

**English** · [简体中文](README.zh-CN.md) · [Download](https://github.com/VVRemote/VVRemote/releases/latest)

Control a Windows or Linux computer from your phone, tablet or another computer. Stream the full desktop, open a shared app or browse files without starting a video stream.

[![VV Remote showing three computers connected over LAN, P2P and a relay](docs/images/en/light-devices.png)](docs/images/en/light-devices.png)

## Downloads

| Platform | Package | Use it to |
| --- | --- | --- |
| Windows x64 | [Setup (.exe)](https://github.com/VVRemote/VVRemote/releases/download/v1.0.1/VVRemote-v1.0.1-windows-x64-setup.exe) | Control other devices or host a desktop |
| Linux x86-64 | [Debian (.deb)](https://github.com/VVRemote/VVRemote/releases/download/v1.0.1/VVRemote-v1.0.1-linux-amd64.deb) · [RPM](https://github.com/VVRemote/VVRemote/releases/download/v1.0.1/VVRemote-v1.0.1-linux-x86_64.rpm) | Control other devices or host an X11 desktop. The package manager resolves desktop libraries. FFmpeg is included. |
| Android ARM64 | [Signed APK](https://github.com/VVRemote/VVRemote/releases/download/v1.0.1/VVRemote-v1.0.1-android-arm64-v8a.apk) | Control a computer from a phone or tablet |

[Release notes and SHA-256 checksums](https://github.com/VVRemote/VVRemote/releases/latest)

**Upgrading from 1.0.0.** Install the matching package over your current copy to keep pairings and preferences. From 1.0.1 onward, the app can check for updates. Downloads and installation require your confirmation.

### Using a relay

Set resolution, frame rate and bitrate separately for LAN, P2P and relay connections. If only an allowed relay is available, choose **Wait for P2P** or **Use relay once**. With automatic routing, streaming switches to a direct connection when available. The relay grant ends with the session.

### Diagnose a stream

On the host, open **Network diagnostics** and choose **Record this session** or **Record next connection**. On a controller, enable the performance overlay and then **Network debug** in the streaming menu. Both devices can copy the paired network log. Recording is off by default and stops on disconnect. [Reading the counters](docs/INPUT_DISPLAY_NETWORK.md#network-debug).

## How it compares with Apollo

[Apollo](https://github.com/ClassicOldSong/Apollo) is a self-hosted streaming host for Artemis and Moonlight clients. Both projects support virtual displays on Windows, client permissions and clipboard synchronization. VV Remote is particularly useful when your computers take turns hosting, or you often switch between streaming and file transfers.

| Task | Apollo | VV Remote |
| --- | --- | --- |
| Switch which computer you control | Run Apollo on the host and a compatible client on the other device. | Install the same desktop app on each computer. Choose a device to control or enable incoming connections. |
| Connect across networks | A [maintainer recommendation](https://github.com/ClassicOldSong/Apollo/discussions/993) is to use a separate VPN such as Tailscale or ZeroTier. | Join the same EasyTier network inside the app. The device list shows whether the connection uses LAN, P2P or a relay. |
| Use a tablet as a display | Apollo can match a virtual display to the client and retain a display identity per client. | Select a second screen or an exclusive virtual display, change Windows scaling during a session and restore the previous layout on disconnect. |
| Move content between devices | Apollo provides clipboard synchronization. | Sync text or transfer files and whole folders from the device list, with the directory structure intact. |

## Connect for the first time

1. Open **Host settings** on the computer you want to control. Turn on **Allow remote connections**.
2. On the controller, choose the computer from the device list. On a LAN, enter the controller's six-digit PIN on the host. Across networks, scan the host's QR code or use its pairing key.
3. Choose **Connect** or open a shared app. On Android, tap the floating button to access the controls. In the desktop player, press **Ctrl + Alt + M**.

If a computer was reinstalled or access was revoked, verify its identity before pairing again.

| Host settings | Stream settings |
| --- | --- |
| [![Pair a controller and manage displays](docs/images/en/dark-host.png)](docs/images/en/dark-host.png) | [![Set the frame rate, codec, sound and cursor per computer](docs/images/en/dark-settings.png)](docs/images/en/dark-settings.png) |
| Choose who can control input, use the clipboard or transfer files. | Adjust resolution, frame rate, bitrate, audio and cursor rendering for each computer. |

## Files and folders

Open **Files & clipboard** on a paired device. Choose files to send, or select **Get files** to browse the host's Desktop, Downloads and Documents folders.

[![Browsing a remote computer's common folders](docs/images/en/light-files.png)](docs/images/en/light-files.png)

## Language and theme

Both apps follow the system by default. Change the language in **Settings → Language** on desktop or **Settings → Appearance and app settings → Language** on Android. The theme menu offers **Follow system**, **Light** and **Dark**.

## Community links

- **[LINUX DO](https://linux.do/)**

## Credits and license

We thank the authors, maintainers and contributors of the following projects for their work and for making it available to the community.

| Project | Contribution |
| --- | --- |
| [Moonlight Android](https://github.com/moonlight-stream/moonlight-android) | The foundation of the Android streaming client. |
| [Artemis](https://github.com/ClassicOldSong/moonlight-android) | Android input, display and streaming features on which our client builds. |
| [Moonlight Common C](https://github.com/moonlight-stream/moonlight-common-c) | Shared native streaming code for Android. |
| [Moonlight Qt](https://github.com/moonlight-stream/moonlight-qt) | Desktop streaming and rendering sources. |
| [Sunshine](https://github.com/LizardByte/Sunshine) | The foundation of the self-hosted streaming software used in this project. |
| [Apollo](https://github.com/ClassicOldSong/Apollo) | Virtual display and client session management. |
| [Vibepollo](https://github.com/Nonary/Vibepollo) | Host-side code and local service integration. |
| [EasyTier](https://github.com/EasyTier/EasyTier) | Peer discovery, mesh networking and NAT traversal. |
| [SudoVDA](https://github.com/SudoMaker/SudoVDA) | The Windows virtual display driver. |
| [ViGEmClient](https://github.com/nefarius/ViGEmClient) | Virtual gamepad integration on Windows. |
| [FFmpeg](https://ffmpeg.org/) | Video and audio processing. |
| [Opus](https://opus-codec.org/) | Low-latency audio coding. |
| [SDL](https://github.com/libsdl-org/SDL) | Window management and input for the desktop player. |
| [Dear ImGui](https://github.com/ocornut/imgui) | In-session controls and the desktop performance overlay. |
| [Quinn](https://github.com/quinn-rs/quinn) | The QUIC implementation used by the transport. |
| [Tauri](https://github.com/tauri-apps/tauri) | The native desktop application framework. |
| [React](https://github.com/facebook/react) | The desktop workbench interface. |
| [KuKu Remote](https://github.com/KUkuvm/kuku-remote) | Design reference for remote desktop workflows. |

VV Remote is distributed under the [GNU General Public License, version 3](LICENSE). Third-party components retain their respective licenses and copyright notices.

[Third-party notices](THIRD_PARTY.md) · [Copyright and source](NOTICE) · [Brand guidelines](TRADEMARKS.md)

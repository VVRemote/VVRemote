<p align="center">
  <img src="desktop/ui-workspace/public/vv-remote.svg" alt="VV Remote" width="96">
</p>

# VV Remote

**English** · [简体中文](README.zh-CN.md) · [Download](https://github.com/VVRemote/VVRemote/releases/latest)

Control a Windows PC, a Linux desktop or a Mac from your phone, tablet or another computer. Stream the full desktop, open a shared app or browse files without starting a video stream.

[![VV Remote showing three computers connected over LAN, P2P and a relay](docs/images/en/light-devices.png)](docs/images/en/light-devices.png)

## Downloads

| Platform | Package | Use it to |
| --- | --- | --- |
| Windows x64 | [Setup (.exe)](https://github.com/VVRemote/VVRemote/releases/download/v1.1.0/VVRemote-v1.1.0-windows-x64-setup.exe) | Control other devices or host a desktop |
| Linux x86-64 | [Debian (.deb)](https://github.com/VVRemote/VVRemote/releases/download/v1.1.0/VVRemote-v1.1.0-linux-amd64.deb) · [RPM](https://github.com/VVRemote/VVRemote/releases/download/v1.1.0/VVRemote-v1.1.0-linux-x86_64.rpm) | Control other devices or share an X11 desktop. FFmpeg is included. WebKitGTK 4.1 is required. |
| Android ARM64 | [Signed APK](https://github.com/VVRemote/VVRemote/releases/download/v1.1.0/VVRemote-v1.1.0-android-arm64-v8a.apk) | Control a computer from a phone or tablet |
| macOS 15+ · Apple silicon · Preview | [Disk image (.dmg)](https://github.com/VVRemote/VVRemote/releases/download/v1.1.0/VVRemote-v1.1.0-macos-arm64.dmg) | Control another computer or share your Mac’s main display. |
| iPadOS 17+ · Preview | [iPad app (.ipa)](https://github.com/VVRemote/VVRemote/releases/download/v1.1.0/VVRemote-v1.1.0-ipados-resign-required.ipa) | Find computers on your local network or connect over EasyTier, then stream a desktop or transfer files. |

Both Apple previews are ad hoc signed. The Mac app is not notarized. You’ll need to re-sign the iPad app before installing it.

VV Remote checks for updates using the build number for your platform. To try preview builds, turn on **Include preview updates** in Settings.

[Release notes and SHA-256 checksums](https://github.com/VVRemote/VVRemote/releases/latest)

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
2. On the controller, choose the computer from the device list. On a LAN, enter the controller's six-digit PIN on the host. To pair across networks, enable **Include network settings** on the host. Scan the code on Android or paste the link on the controller. The link contains the network password. Share it only with people you trust.
3. Choose **Connect** or open a shared app. On Android, tap the floating button to access the controls. In the desktop player, press **Ctrl + Alt + M**.

If a computer was reinstalled or access was revoked, verify its identity before pairing again.

| Host settings | Stream settings |
| --- | --- |
| [![Pair a controller and manage displays](docs/images/en/dark-host.png)](docs/images/en/dark-host.png) | [![Set the frame rate, codec, sound and cursor per computer](docs/images/en/dark-settings.png)](docs/images/en/dark-settings.png) |
| Choose who can control input, use the clipboard or transfer files. | Adjust resolution, frame rate, bitrate, audio and cursor rendering for each computer. |

## Connect across networks

VV Remote includes [EasyTier](https://github.com/EasyTier/EasyTier) on Windows, Linux and Android. Open **Network → Join or create mesh** on desktop or **Mesh → Add Mesh** on Android. Use the same network name, password and EasyTier server addresses on both devices.

The **Default (no relay)** server has a verification badge. It helps devices find each other and connect directly. You can switch it off. Upgrading keeps your custom servers and your mesh network’s on/off setting.

Select **Edit** to name a custom server, change its address or allow relaying. The list shows the measured latency of each enabled server. Disabled servers remain in the editor and are left out of pairing links. On desktop, select the remote node count to see which nodes are online. Joining a mesh does not pair a device.

You can also use another public node or [host your own EasyTier node](https://doc.easytier.cn/en/guide/network/host-public-server.html). When changing servers, enter the node’s connection address, such as `udp://node.example.com:11010`. The web dashboard URL won’t work here.

## Files and folders

Open **Files & clipboard** on a paired device. Choose files to send, or select **Get files** to browse the host's Desktop, Downloads and Documents folders.

[![Browsing a remote computer's common folders](docs/images/en/light-files.png)](docs/images/en/light-files.png)

## Language and theme

The desktop and Android apps follow the system by default. Change the language in **Settings → Language** on desktop or **Settings → Appearance and app settings → Language** on Android. The theme menu offers **Follow system**, **Light** and **Dark**.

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

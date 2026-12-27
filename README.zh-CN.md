<p align="center">
  <img src="desktop/ui-workspace/public/vv-remote.svg" alt="VV远程" width="96">
</p>

# VV远程

[English](README.md) · **简体中文** · [下载正式版](https://github.com/VVRemote/VVRemote/releases/latest)

用手机、平板或另一台电脑远程操作 Windows、Linux 或 Mac 电脑。可以进入完整桌面、打开共享应用，也可以直接浏览和传输文件，无需先进入串流。

[![我的设备显示局域网、P2P 和中转线路](docs/images/light-devices.png)](docs/images/light-devices.png)

## 下载安装

| 系统 | 安装包 | 用途 |
| --- | --- | --- |
| Windows x64 | [安装程序（EXE）](https://github.com/VVRemote/VVRemote/releases/download/v1.1.0/VVRemote-v1.1.0-windows-x64-setup.exe) | 控制其他电脑，或允许其他设备连接本机 |
| Linux x86-64 | [Debian（DEB）](https://github.com/VVRemote/VVRemote/releases/download/v1.1.0/VVRemote-v1.1.0-linux-amd64.deb) · [RPM](https://github.com/VVRemote/VVRemote/releases/download/v1.1.0/VVRemote-v1.1.0-linux-x86_64.rpm) | 控制其他电脑或共享本机的 X11 桌面。安装包已包含 FFmpeg，系统需支持 WebKitGTK 4.1。 |
| Android ARM64 | [已签名 APK](https://github.com/VVRemote/VVRemote/releases/download/v1.1.0/VVRemote-v1.1.0-android-arm64-v8a.apk) | 在手机或平板上控制电脑 |
| macOS 15 及以上 · Apple 芯片 · 预览版 | [磁盘映像（DMG）](https://github.com/VVRemote/VVRemote/releases/download/v1.1.0/VVRemote-v1.1.0-macos-arm64.dmg) | 控制其他电脑，或共享 Mac 的主屏幕。 |
| iPadOS 17 及以上 · 预览版 | [iPad 应用（IPA）](https://github.com/VVRemote/VVRemote/releases/download/v1.1.0/VVRemote-v1.1.0-ipados-resign-required.ipa) | 通过局域网或 EasyTier 组网发现电脑，远程操作桌面或收发文件。 |

两款 Apple 预览包均采用本地临时签名。Mac 版尚未公证，iPad 版安装前需自行重新签名。

VV远程按当前平台的构建号检查更新。如需体验预览版，在设置中开启 **接收预览版更新**。

[更新说明与 SHA-256 校验值](https://github.com/VVRemote/VVRemote/releases/latest)

## 与 Apollo 的对比

[Apollo](https://github.com/ClassicOldSong/Apollo) 是面向 Artemis 和 Moonlight 客户端的自托管串流服务。两个项目都支持 Windows 虚拟显示、设备权限管理和剪贴板同步。如果你经常在两台电脑之间切换控制方向，或者需要在串流之外收发文件，VV远程可以省去一些切换应用和配置网络的步骤。

| 使用场景 | Apollo | VV远程 |
| --- | --- | --- |
| 两台电脑相互控制 | 在被控端运行 Apollo，在控制端使用兼容客户端。 | 两台电脑安装同一个桌面应用。在设备列表选择要控制的电脑，也可以在被控设置中允许别人连接本机。 |
| 跨网络连接 | [维护者建议](https://github.com/ClassicOldSong/Apollo/discussions/993)搭配 Tailscale 或 ZeroTier 等独立组网工具。 | 在应用内加入同一个 EasyTier 网络，设备列表直接显示局域网、P2P 或中转线路。 |
| 用平板作显示器 | 虚拟屏可匹配客户端分辨率和刷新率，并为每台客户端保留独立显示器身份。 | 可选副屏或独占虚拟屏，串流中可调整 Windows 显示倍率，断开时恢复原有布局。 |
| 在设备间传递内容 | 提供剪贴板同步。 | 支持文本同步，还可从设备列表直接收发文件和整个文件夹，保留目录结构。 |

## 第一次连接

1. 在需要被控制的电脑上打开 **被控设置**，开启 **允许远程连接本机**。
2. 在控制端选择电脑。同一局域网内，可将控制端显示的六位 PIN 输入被控电脑。跨网时，可在被控电脑的配对区开启 **同时分享组网信息**，用安卓扫码或在控制端粘贴链接。链接包含组网密码，请只分享给信任的人。
3. 选择 **桌面直连** 或打开共享应用。安卓端点悬浮按钮展开控制侧栏，桌面播放器按 **Ctrl + Alt + M** 打开控制菜单。

如果电脑重装过或授权已撤销，请先核实设备身份，再重新配对。

| 被控设置 | 串流设置 |
| --- | --- |
| [![设备配对和显示管理](docs/images/dark-host.png)](docs/images/dark-host.png) | [![按设备设置分辨率、帧率、音频和光标](docs/images/dark-settings.png)](docs/images/dark-settings.png) |
| 为每个控制端分别设置输入、剪贴板和文件传输权限。 | 为不同电脑单独设置分辨率、帧率、码率、音频和光标显示方式。 |

## 异地组网

Windows、Linux 和安卓端内置 [EasyTier](https://github.com/EasyTier/EasyTier)，无需另装组网软件。在电脑上打开 **网络与诊断 → 加入/新建组网**，在安卓端打开 **组网 → 添加组网**。两端填写相同的组网名称和密码，并使用同一组 EasyTier 服务器地址。

带认证徽标的官方服务器标为 **默认（不支持中转）**，用于发现设备和建立直连，可以手动关闭。升级会保留自建服务器和组网总开关的原有设置。

在「编辑」里可以给自建服务器命名、修改地址或允许中转。列表显示每台已启用服务器的实测延迟。停用的服务器只保留在编辑窗口，配对链接也会排除这些服务器。桌面端点击远端节点数即可查看在线节点。加入组网不会自动配对。

也可以选择其他公共节点或[自建 EasyTier 共享节点](https://easytier.cn/guide/network/host-public-server.html)。更换服务器时，请填写节点的连接地址，例如 `udp://node.example.com:11010`，不要填写管理网页地址。

## 文件与文件夹

打开已配对设备的 **文件与剪贴板**，选择本地文件发送，或点 **获取文件** 浏览被控电脑的桌面、下载和文档目录。

[![从远端电脑的常用位置获取文件](docs/images/light-files.png)](docs/images/light-files.png)

## 语言与主题

桌面端和安卓端默认跟随系统。桌面端进入 **系统设置 → 界面语言**，安卓端进入 **设置 → 界面与应用设置 → 语言**。点击主题图标可选择 **跟随系统、浅色、深色**。

## 社区友链

- **[LINUX DO](https://linux.do/)**

## 致谢与许可证

谨向以下开源项目的作者、维护者和贡献者致谢。感谢各位长期投入研发与维护，并向社区开放相关成果。

| 项目 | 相关贡献 |
| --- | --- |
| [Moonlight Android](https://github.com/moonlight-stream/moonlight-android) | 安卓串流客户端的基础实现。 |
| [Artemis](https://github.com/ClassicOldSong/moonlight-android) | 安卓输入、显示与串流功能。 |
| [Moonlight Common C](https://github.com/moonlight-stream/moonlight-common-c) | 安卓端的原生串流组件。 |
| [Moonlight Qt](https://github.com/moonlight-stream/moonlight-qt) | 桌面串流及渲染相关实现。 |
| [Sunshine](https://github.com/LizardByte/Sunshine) | 自托管串流服务的基础实现。 |
| [Apollo](https://github.com/ClassicOldSong/Apollo) | 虚拟显示与客户端会话管理。 |
| [Vibepollo](https://github.com/Nonary/Vibepollo) | 被控端实现及本地服务集成。 |
| [EasyTier](https://github.com/EasyTier/EasyTier) | 设备发现、组网和 NAT 穿透。 |
| [SudoVDA](https://github.com/SudoMaker/SudoVDA) | Windows 虚拟显示驱动。 |
| [ViGEmClient](https://github.com/nefarius/ViGEmClient) | Windows 虚拟手柄接入。 |
| [FFmpeg](https://ffmpeg.org/) | 音视频编解码与处理。 |
| [Opus](https://opus-codec.org/) | 低延迟音频编码。 |
| [SDL](https://github.com/libsdl-org/SDL) | 桌面播放器窗口和输入设备支持。 |
| [Dear ImGui](https://github.com/ocornut/imgui) | 桌面串流控制菜单与性能面板。 |
| [Quinn](https://github.com/quinn-rs/quinn) | QUIC 传输实现。 |
| [Tauri](https://github.com/tauri-apps/tauri) | 桌面应用框架。 |
| [React](https://github.com/facebook/react) | 桌面工作台界面。 |
| [KuKu Remote](https://github.com/KUkuvm/kuku-remote) | 远程控制流程的设计参考。 |

VV远程整体采用 [GNU 通用公共许可证第 3 版](LICENSE) 发布。各第三方组件保留原有的许可证和版权声明。

[第三方项目与许可](THIRD_PARTY.md) · [版权与源码说明](NOTICE) · [品牌声明](TRADEMARKS.md)

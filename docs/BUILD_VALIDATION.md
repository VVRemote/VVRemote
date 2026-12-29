# VV远程 云端构建与验证

## 选择产物

| 用途 | 工作流 | 最终产物 |
|---|---|---|
| Windows 被控端、控制端和工作台 | [Desktop CI](../.github/workflows/ci.yml) | `vv-remote-windows-latest-r…` 中的 NSIS 安装包和 SHA-256 清单 |
| Linux 桌面端 | [Desktop CI](../.github/workflows/ci.yml) | `vv-remote-ubuntu-latest-r…` 中的 deb、rpm 及 SHA-256 清单 |
| macOS 15 及以上的 Apple 芯片 Mac | [Apple platforms](../.github/workflows/apple.yml) | `VVRemote-macOS-arm64.zip`，内含使用本地签名的测试应用 |
| iPadOS 17 及以上的控制端 | [Apple platforms](../.github/workflows/apple.yml) | `VVRemote-iPadOS-unsigned.zip`，真机需要用 Xcode 签名 |
| Android 正式安装 | [Android APK](../.github/workflows/android-apk.yml) | `vv-remote-signed-v…` 中对应 ABI 的签名 APK |
| 前端构建检查 | Desktop CI | `vvremote-web-r…`，单独的前端资源 |

正式安装包见 [Releases](https://github.com/VVRemote/VVRemote/releases)。Android 主线构建和正式版使用 `com.github.vvremote.app` 和同一签名，按递增的 versionCode 覆盖更新。只有本地调试版使用独立的 `com.github.vvremote.app.debug`。Java 类命名空间保留上游约定。核对版本、ABI、签名证书和安装包的 SHA-256 后再安装。

以 `internal-` 开头的文件在同次运行的不同任务间传递，保留一天。应等整个平台发布检查通过，再选择上表中的最终产物。主分支保留每个发布系列最近三批，单个手动平台构建只清理其所属系列。

## Apple 平台构建与验证

在 Apple 芯片 Mac 上安装 Xcode、Rust stable、Node.js 24、CMake、Ninja、Protobuf 和 XcodeGen。选中带 iOS SDK 的 Xcode，并在 Xcode 中安装 iOS 模拟器运行时。以下命令在仓库根目录执行。

```sh
export RUSTUP_TOOLCHAIN=stable
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
bash .github/ci/apple_core.sh macos
bash .github/ci/apple_desktop.sh
bash .github/ci/apple_core.sh ipad
bash .github/ci/apple_tablet.sh
```

- Mac 的工作台、播放器和被控进程一起打包到 `build/apple/VVRemote-macOS-arm64.zip`。推送版本标签时，工作流还会将同一个应用封装为 DMG 并校验镜像。预览版采用本地 Ad-hoc 签名，未使用 Developer ID 签名，也未经过公证。被控端在当前登录用户下运行。首次使用在被控设置中允许屏幕录制与辅助功能，按系统提示重新打开应用。先用预览确认授权，再连接主显示器。
- iPad 工程由 [project.yml](../mobile/apple/project.yml) 生成。仅构建真机版时，运行 `apple_core.sh ipad` 后在 `mobile/apple` 下执行 `xcodegen generate`，打开 `VVRemote.xcodeproj`，选择 VVRemote 目标、自己的开发团队与可用的 Bundle ID，选中 iPad 运行。设备版和模拟器链接同一源码的不同静态库。变更 Rust 传输层后重新生成对应平台的库。
- 常规构建生成未签名的 iPad 应用压缩包。推送版本标签时，工作流会校验版本号和设备类型，生成带本地 Ad-hoc 签名的 IPA。该包不包含设备描述文件，安装到真机前需使用自己的签名证书和匹配的描述文件重新签名。
- iPad 使用电脑地址加 PIN 或扫描工作台生成的二维码，支持直接可达的 VSP 主机。已配对主机按公钥识别。测试配对取消、重试、重启后读取钥匙串、被控端手动断开和后台释放按键。跨网时分别测试手动组网和扫码加入，确认官方节点仅协助直连，自建节点按授权中继。对比切换网络前后的线路提示、恢复后的首帧和主动断开后的状态。
- 验证 iPad 局域网发现时，分别使用有、无 [Apple 多播授权](https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.developer.networking.multicast) 的签名。广播发现和局域网唤醒需要这项授权。未获授权时，用同一子网内已配对电脑的地址验证单播刷新，初次配对可输入地址或扫码。发现结果只提供连接地址，连接时仍需核验身份。
- 实机互测至少覆盖 Mac 控制 Windows、Windows 或 Android 控制 Mac、iPad 控制 Mac 三组。检查 Retina 黑边与四角、音频和静音恢复、键盘、滚轮、拖放及 macOS 菜单栏停止共享。Mac 被控端仅共享主实体屏。模拟器和无图形设备的构建机不能代替真机检查硬件编解码、权限、色彩和持续帧率。按[性能验收](STREAMING_PERFORMANCE.md)记录数据。

## Windows 虚拟屏与驱动检查

- 在 Windows PowerShell 5.1 和 PowerShell 7 运行 `server/Vibepollo/packaging/windows/test_sudovda_nsis.ps1`，覆盖安装器输出重定向、驱动清单、接口可用性、超时与重启状态。该测试不安装驱动。
- 使用测试电脑分别验证全新安装和保留配置的覆盖安装。确认安装目录含空格和中文时，安装日志能正确显示中文与英文。检查设备管理器中的 **SudoMaker Virtual Display Adapter**，并确认能创建虚拟屏。发生安装警告时，按提示重启或修复驱动。
- 在连接外接屏的笔记本上，分别用与主屏相同和不同的分辨率连接。独占时只允许虚拟屏输出，副屏时只采集扩展屏。切换驱动支持的显示模式后核实目标身份、桌面尺寸、显示倍率和输入坐标，断开后核对原有布局。
- 安卓从 720p 60 FPS 启动，分别测试提高分辨率、提高帧率及恢复初始档位。侧栏中的串流目标与 Windows 实际返回的尺寸分别核对。对不可解码的组合和无法创建的虚拟屏分别验证错误提示，确认没有自动改采实体屏。

## Windows 更新验证

在仓库根目录运行 `pwsh -File .github/ci/desktop_windows.ps1 -PrepareSdkOnly` 可单独准备 SDL2 和 FFmpeg，无需编译器或 Rust 静态库。脚本对缓存和下载的压缩包核对 SHA-256，解压到新目录后检查头文件、导入库和运行库。输出的 `PROVENANCE` 指向 `windows-sdk-provenance.txt`，其中记录两个归档的下载地址与摘要。Windows CI 会将这份清单和原生程序一起交给打包任务。

打包 NSIS 时，将 Windows 原生构建生成的 `vv-update-guard.exe` 放入 `desktop/src-tauri/binaries/`。安装器从自身解包并启动它。先运行 `test_host_privacy_curtain` 和 [更新中断测试](../desktop/stage-worker/tests/test_update_guard.ps1)，再分别验证全新安装、原位更新和隐私保护接管失败时取消安装。静默安装遇到交接失败必须退出。中断测试使用临时目录，检查程序、运行库和无关文件。它没有覆盖系统断电、驱动或注册表回滚。

## 关闭组网数据中转的直连验证

在 `core/easytier-v2.7.2` 下执行。测试创建本机 EasyTier 共享节点和两个终端，使用内存隧道与 UDP 回环，不依赖公网服务器。

```sh
cargo test --locked -p easytier-ffi --lib pipe_peer_rpc_tests -- --test-threads=1
cargo test --locked -p vibe-quic-core --lib peer_rendezvous
```

先确认允许中转时双向测试负载可达，再切到仅转发 Peer RPC 的共享节点，确认负载两向都被拦截且 RPC 仍可用。两端打开仅直连后，分别验证原生 UDP 先成功、EasyTier UDP 先成功和两路均失败。检查未授权及撤销授权后的拒绝、配对身份、串流会话、帧号、帧内容和实际收帧路径。

部署后的公网测试需指定有权测试的共享节点。设置环境变量 `VV_TEST_MESH_SEED` 为该节点的连接地址，执行下列命令。依次把 `VV_TEST_MESH_MODE` 设为 `deny`（两端允许转发，检查服务器是否拦截）、`native`（仅允许 VV远程原生 UDP 直连）和 `auto`（两种直连并行）。在 `native` 模式下还可以设置 `VV_TEST_MESH_HOLD=1` 进行 40 秒长驻复核。测试自动生成临时房间和身份，普通单元测试不会连接公网节点。

```sh
cargo test --locked -p easytier-ffi --lib pipe_peer_rpc_tests::deployed::deployed_peer_rpc -- --exact --ignored --nocapture --test-threads=1
```

异地验收需另用不同出口的两台设备，关闭共享节点的数据转发并开启两端仅直连。分别记录获取路由、候选交换、直连验证、会话建立和首帧耗时。核实共享节点只转发控制消息，传输视频时业务转发字节数不增加。阻断直连时应明确失败，不应建立中转会话。回环测试无法衡量运营商 NAT 的打洞成功率。

跨网对照使用同一对设备和随机临时房间。交替运行原生 UDP 与双路并行，每种分别检查冷启动和预热。官方节点从共享入口配置读取域名，STUN 使用同一域名的 UDP 3478。检查 `controller.p2p_startup`、双端路由和实际收帧。保持协调节点相同，关闭官方 STUN 的对照应单独统计。第三方共享节点无法返回路由时，记作发现失败，不能当作打洞失败。预热提前量与用户触发后的等待分开计算，注入路由刷新与真实换网分开记录。

## 验证顺序

1. [桌面入口](../.github/workflows/ci.yml)并行检查代码约束和构建前端。跨语言常量、HID 位序、显示倍率与实验位映射由 [verify_contracts.py](../.github/ci/verify_contracts.py) 读取源码比对。前端安装锁定依赖，构建本身包含类型检查，随后跑完整 Vitest。
2. [平台工作流](../.github/workflows/desktop-platform.yml)在 Windows 和 Linux 各自并行运行协议测试、编译并测试原生媒体程序、预编译 Tauri 依赖。即使静态库命中缓存，原生程序仍会重新链接并执行 CTest。保留 FFmpeg、SDL、IPC、端到端、帧时限和平台相关测试。没有兼容设备时，按各测试原有约定报告跳过。
3. 安装包任务取得同一次运行测试过的前端、主机和播放器，验证文件哈希并强制使用真实的配套程序。运行完整 Release 工作台测试，检查生成常量未漂移，分别核对 NSIS、deb 和 rpm 文件。独立协议测试与打包可以重叠。只有两者成功后，发布任务才会下载该平台安装包、再次核对 SHA-256 并上传正式产物。
4. Android 根据手动 ABI 列表或默认的 `arm64-v8a` 创建矩阵。宿主运行完整 JNI 测试。若 Cargo 同时生成正常 Release 动态库，直接取其明确报告的非测试文件，否则补一次正式构建。每个 ABI 均逐项比对 Java 的原生声明和 ELF 导出。手动指定其他架构时依然保留 ARM64 ELF 校验。发布前执行完整 Release 单元测试、资源检查和签名、包名、版本、架构及 16 KiB 对齐校验。

## 构建输入与检查

所有外部 GitHub Actions 使用审核过的完整提交 SHA。[Dependabot](../.github/dependabot.yml) 每周分组提出更新。先独立核对上游版本与实际提交，再同步 [pin_actions.py](../.github/ci/pin_actions.py) 中的 `PINS` 及引用该版本的工作流和组合动作，保留版本注释。运行 `python3 -B .github/ci/pin_actions.py --check` 验证。若引用仍写成标签，`--write` 可将已审核的标签换成提交 SHA。共享检查会拒绝清单外的提交，Dependabot 提交的更新也须经过核对。

桌面打包从 `desktop/ui-workspace` 执行 `npm ci`，按锁文件安装 Tauri CLI 和平台二进制。在 `desktop/src-tauri` 下以 `node ../ui-workspace/node_modules/@tauri-apps/cli/tauri.js` 调用。Windows 的 SDL2、FFmpeg 和 CMake 外部归档均按固定版本和 SHA-256 验证，缓存仅保留下载归档。其他本地检查及可选提交钩子见[源码检查](QUALITY.md)。

三个平台只自动取消同一拉取请求中过时的构建。主线连续推送分别执行，多提交推送会补取变更前的提交。无法取得基线时保留完整构建。

## 缓存与异常

- 静态库按操作系统、架构、Rust 工具链、优化档和完整 Rust 源码树标识精确匹配。Android 额外区分目标 ABI、NDK 与对齐方式。编译依赖可复用，测试结果不缓存为通过。
- 最终库未命中时，Windows、Linux、各 Android ABI、macOS 和 iPadOS 分开复用 EasyTier 编译依赖。缓存键覆盖 EasyTier 源文件、依赖清单、目标平台、构建配置与工具链。只恢复匹配过的上游文件时间，排除 VV 自身的协议、FFI 和 JNI 产物。查看 Cargo 日志，确认上游是否真正跳过编译，不能只按归档下载成功判断。
- Linux 还单独保存两份通过验证的上游测试程序，匹配前述完整依赖指纹和测试脚本。命中后核对摘要并重新运行原有测试，至少应通过 39 项核心、7 项 UDP 和 1 项三节点回归。VV 侧的 FFI 测试仍从本次检出源码编译。
- 构建号只写入 Windows 的版本资源。CI 汇总 C++ 编译请求数、对象复用数和直接命中数。Android 按 NDK 版本和 ABI 查找本地代码缓存。只修改 Rust 时，Gradle 仍执行测试与打包，避免重复保存没变化的项目缓存。
- 苹果端普通主线按改动范围运行。桥接、公共依赖、版本、许可证、标签、手动触发或无法确认差异时运行两个平台。macOS 复用 npm 下载、Clang 编译对象、CMake 和 FFmpeg 归档，解压前重新核对归档的 SHA-256。仅主线写入缓存。
- 两个平台共用一次前端输出。Tauri 的依赖缓存排除本项目的协议库，当前工作台和协议代码从检出源码编译。原生构建缓存依赖下载、工具包和可复用对象。缓存失效时由正常构建重新生成文件。
- 不同平台出错互不取消，便于同时收集诊断。正常发布保留完整的测试门槛。
- 如出现 `google/protobuf/duration.proto` 或 `timestamp.proto` 缺失，检查编译器和标准定义包是否同时安装。Android 资源检查报告旧翻译时，先核对对应默认资源是否已删除，避免屏蔽其他翻译错误。

## 正式签名

Android 的 `sign-release` 作业通过受保护的 `android-signing` 环境读取签名机密。该环境只允许 `main` 分支和 `v*` 版本标签。正式发布的人工审批单独使用 `stable-release`。只有 VVRemote/VVRemote 的主线推送、主线手动构建和发布标签推送能触发 Android 正式签名。拉取请求、其他分支和其他仓库只做构建与临时验签，不分发临时证书签名的 APK。签名作业在新的运行器上获取未签名、已对齐的 APK，核对包名、版本号、目标架构和签名证书，并再次检查 16 KiB 对齐。正式包的签名证书 SHA-256 指纹为 `A52B9E32D2A28239D39302E179B945E27E417CC513777F3539CA84A09965F5F3`。该指纹标识证书，安装包本身的文件校验值随版本变化。

具体构建目标、缓存键、工具链版本及平台测试记录见 [GitHub Actions](https://github.com/VVRemote/VVRemote/actions)。查看单次构建时，需区分通过、跳过和仅复用编译依赖的任务。

## Linux 媒体与运行时

Linux x86-64 默认静态链接 FFmpeg。构建时运行 [SDK 校验脚本](../.github/ci/desktop_linux_ffmpeg.sh)，也可通过 CMake 的 `FFMPEG_ROOT` 指定同一 SDK 的解压目录。编译机通过 [依赖脚本](../.github/ci/desktop_packages.sh) 准备系统开发包。显卡驱动与系统显示服务由本机提供。CTest 验证 H.264、HEVC、AV1 和 Opus 组件，打包时检查 ELF 未直接依赖系统 FFmpeg。DEB 和 RPM 自动声明运行库。在 Linux CI 的 Xvfb 会话中实际安装 DEB，检查三个程序均可运行且工作台能够显示窗口。开发者可显式选择 `-DVV_STATIC_FFMPEG=OFF` 做系统库对照，正式构建禁止回退。

## 构建号

产品版本由发布标签与项目清单共同确认。安卓、桌面和 Apple 三条工作流分别取 `10000 + GITHUB_RUN_NUMBER`，重跑同一工作流保留编号。安卓写入 `versionCode`，Windows 写入三个程序的文件版本第四段，DEB 和 RPM 分别写入修订号和发行号。跨工作流按提交 SHA 和产品版本核对源码。若重建工作流，需要在首次运行前调整基数，保证内部编号递增。

Windows、Linux、macOS 和 Android 的更新器读取官方仓库最近 30 个 GitHub Releases，排除草稿，默认也排除预览版。每个安装包的 GitHub 资源标签（`label`）须为 `<完整文件名> (build <十进制构建号>)`，例如 `VVRemote-v1.0.3-windows-x64-setup.exe (build 10027)`。编号取自该包的构建工作流，发布前核对实际二进制。缺失、不匹配或无效的标签不触发更新。产品版本用于展示，匹配平台和架构后只比较构建号。安装包仍需通过完整性校验，安卓还要核对包名、签名和 APK 内的 versionCode。

## 预览与正式发布

各平台只在版本标签构建成功后[通知主线](../.github/workflows/notify-publish.yml)。通知附带构建运行编号和尝试序号。[发布工作流](../.github/workflows/publish.yml)使用已经合入主线的提交。三条平台构建都成功后，它核对已签名标签、提交、各自的构建号、归档摘要以及每个安装包的校验清单。

| 标签格式 | 发布方式 |
| --- | --- |
| `vX.Y.Z-preview.N` | 自动发布预览版，不改变最新正式版。核对上传完成后，旧预览转回草稿，保留原有标签和文件。 |
| `vX.Y.Z` | 重新构建。管理员在 GitHub Actions 的 **Publish signed release → Review deployments** 中确认版本、提交和更新说明，选择 **stable-release** 并批准后才会发布。 |

预览版默认等所有平台就绪。若 Apple 仍在排队，可在 **Publish signed release** 手动选择同一预览标签，启用 `defer_apple` 并关闭 `dry_run`，先发布 Windows、Linux 和安卓安装包。Apple 构建成功后自动补齐同一发布页，保留原四个下载链接，重新验证六个包并更新校验清单和来源证明。补齐中断时，重跑同一标签的发布流程，保持 `defer_apple` 关闭。正式版不允许分批发布。

主线和普通测试分支的构建不会发布。正式发布还会核对 GitHub 的人工批准记录。审批前后若标签或构建产物变化，将停止发布。确认需要的标签后，在 **Publish signed release → Run workflow** 输入原标签，默认仅校验。只有取消 `dry_run` 才会重新发起发布流程，正式版仍需人工批准。

发布前，工作流为六个安装文件及 `SHA256SUMS.txt` 签发 GitHub 来源证明，并复验签发身份和每个文件的摘要。证明标识主线的发布工作流。发布脚本另外核对版本标签和三条平台构建的源码提交。此流程启用之前的版本没有追补证明。验证新版本的下载文件时，把下面的文件名替换为实际文件名。

```sh
gh attestation verify ./VVRemote-setup.exe --repo VVRemote/VVRemote --signer-workflow VVRemote/VVRemote/.github/workflows/publish.yml --source-ref refs/heads/main --deny-self-hosted-runners
```

在 `release-notes/` 下按 `vX.Y.Z-简短英文主题.json` 维护中英文更新条目，文件名主题使用小写英文字母、数字和连字符。每项依次填写中文、英文、类别和平台，例如 `["修复安卓连接提示。", "Fixed connection messages on Android.", "fixes", "android"]`。类别可选 `improvements`、`fixes`、`updates`，平台可选 `general`、`desktop`、`windows`、`linux`、`macos`、`android`、`ipad`。原有双语条目仍可使用。同版本的预览日志按语言合并，分为优化、修复、更新三组，每组按平台归类，新内容排在同类条目前面，相同条目只显示一次。文案只描述用户可见的变化。

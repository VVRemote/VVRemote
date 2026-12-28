# AI 更新与注意事项

修改 VV远程前先阅读本文件。用户文档面向准备安装和使用软件的人。开发流程、设计取舍、维护约束和 AI 协作说明放在这里，详细协议与测试方法保留在对应技术文档中。

## 从哪里开始

| 任务 | 入口 |
| --- | --- |
| 桌面工作台 | [React 与 TypeScript](desktop/ui-workspace/src)，[Tauri 命令与本地存储](desktop/src-tauri/src) |
| 桌面串流 | [播放器和被控服务](desktop/stage-worker/src)，[会话和本地 IPC](server/Vibepollo/src) |
| 安卓 | [Java 客户端](mobile/moonlight-android/app/src/main/java/com/limelight)，[JNI 桥接](core/easytier-v2.7.2/easytier-contrib/easytier-android-jni) |
| 组网与媒体 | [VSP 传输](core/easytier-v2.7.2/easytier-contrib/vibe-quic-core)，[EasyTier](core/easytier-v2.7.2) |
| 验证与打包 | [构建说明](docs/BUILD_VALIDATION.md)，[桌面 CI](.github/workflows/ci.yml)，[平台构建](.github/workflows/desktop-platform.yml)，[安卓 CI](.github/workflows/android-apk.yml)，[苹果 CI](.github/workflows/apple.yml) |

## 架构与运行行为

- 桌面程序管理设备、配对、托盘和设置。播放器负责串流、输入、解码与呈现。被控服务负责显示、采集与编码。在播放器就绪后，工作台可能销毁网页窗口。需要跨会话保存的状态交给原生层，重建窗口时读取。详见[桌面架构](docs/unified-desktop-ui-fusion-architecture.md)。
- 用户设备身份按已验证的公钥区分。发现地址、主机名和线路会变化，不能单独代表信任关系。授权被明确拒绝时停用旧记录，回到未配对卡片并提示重新配对。网络超时、主机更新、主动断开和自连接各自处理。切勿在后台自动信任新身份。
- 全局偏好和设备偏好属于控制端。被控端提供能力，会话按双方能力协商。设备发现、状态查询和预热不应抢占串流。修改显示策略、光标、触控、文件或组网时，核对[输入、显示与网络](docs/INPUT_DISPLAY_NETWORK.md)。
- 改动线格式时交叉检查 Rust、C ABI、C++、JNI 和 Java 声明、字段位序、长度与单位。版本号与协议号分开维护。查阅[VSP 规范](docs/VSP1_NEXTGEN_STREAMING_STANDARD.md)，执行 [verify_contracts.py](.github/ci/verify_contracts.py) 和 JNI 导出比对。
- 保留帧工作预算的 20% 余量。效率看每个有效画面的资源消耗，性能看持续吞吐、延迟与停顿。数据报缺口、视频帧号缺口与呈现丢弃分别统计。参考[性能验收](docs/STREAMING_PERFORMANCE.md)与[实验记录](docs/STREAMING_EXPERIMENTS_BATE.md)。记录硬件、网络、分辨率、目标和实际帧率、码率、采样时长及测量边界。

## 官方组网入口

- [vv_mesh_seed.inc](core/easytier-v2.7.2/easytier-contrib/vv_mesh_seed.inc) 只存放一个带引号的公开 UDP 连接地址。Rust、C++ 和 Android 共用该文件。修改后运行 Tauri 构建以刷新 TypeScript 常量，检查两端组网表单、扫码导入和旧配置升级。
- 官方入口只转发 EasyTier Peer RPC，禁止业务中转。客户端只显示一个官方节点，地址只读，只允许切换该节点的启用状态。官方节点不显示中转开关，不接受旧会话的中转授权。原生连接器同时尝试同端口的 UDP 和 TCP。从 1.0.2 更新时，为未手动关闭官方入口的旧房间补上默认节点，保留自建地址、每台服务器的中转设置和房间信息。停用的节点只在编辑窗口显示。不要把服务器地址写成房间名，不在仓库保存房间密钥或测试设备身份。验证见[关闭组网数据中转的直连验证](docs/BUILD_VALIDATION.md#关闭组网数据中转的直连验证)。

- 官方 STUN 从相同入口读取域名，使用 UDP 3478。关闭官方节点时禁止继续向其发起探测。每次切换网络或增删入口都要使旧映射失效，禁止将预热记录当成配对授权。
- 自建服务器名称和停用记录仅留在本机。二维码、连接参数和可中转地址只取启用节点。新增网关的授权默认关闭，按连接双向执行，不能只检查组网总开关。自建网关联系状态使用对应地址的 `server_rtt_us`。
- 焦点回调、触摸派发不能在 Android 主线程等待 QUIC 控制流。修改前后验证 `tests_round2_ffi` 中的控制流占用用例，同时核对被控端收到取消和松键。

## 文案、主题和图标

- 文案使用稳定的语义 ID。例如 `devices.appsFor` 在两种语言中复用，只改中文措辞时保留原 ID 和参数。不要按翻译结果判断状态、选择路由或识别设备。动态名称和地址按参数插入。
- 工作台的 [en.json](desktop/ui-workspace/src/i18n/en.json) 和 [zh-CN.json](desktop/ui-workspace/src/i18n/zh-CN.json) 必须有相同的键与占位符。整句翻译支持参数换序。[Rust](desktop/src-tauri/src/ui_language.rs) 用函数和命名参数，[原生播放器](desktop/stage-worker/src/ui_messages.h) 使用相同标识和格式参数。
- 安卓在 [values](mobile/moonlight-android/app/src/main/res/values) 和 [values-zh-rCN](mobile/moonlight-android/app/src/main/res/values-zh-rCN) 中维护相同资源名，参数使用 `%1$s` 等形式。资源数值由构建工具生成。持久化设置使用独立键。正式包名为 `com.github.vvremote.app`，保留 Java 命名空间 `com.limelight` 以匹配 JNI 导出。
- 界面语言与主题分别保存。主题选择为 `system`、`light`、`dark`，安卓使用相应的 AppCompat 模式。跟随系统时仅更新实际配色，保留用户选择。检查托盘重开、切换系统配色、播放器返回和串流侧栏。安卓侧栏换色时保留解码器与视频表面。
- 图标只维护[一份透明 SVG](desktop/ui-workspace/public/vv-remote.svg)。安装器、快捷方式和安卓启动器使用白底，桌面窗口、工作台和托盘使用透明底。安装工作台依赖后，在仓库根目录用 Windows PowerShell 7 运行 [build-ico.ps1](desktop/src-tauri/icons/build-ico.ps1)。检查小尺寸、不同 DPI、安卓自适应遮罩与电视横幅。

## 构建与交付检查

- 版本标签沿用已验证的签名。新增功能在 `release-notes/vX.Y.Z-主题.json` 中追加面向用户的中英文条目，保留已发布的更新内容。检查 `.github/ci/test_release.py` 和 `.github/ci/preview_retention.test.cjs`。预览自动发布，正式版由 `stable-release` 的指定人员在 GitHub 手动批准。审计和试跑用 `dry_run`，不创建测试发布。

- 保留已有工作树中的用户改动。提交前排查本机路径、配对材料、访问令牌、账户信息、测试网络参数、签名密钥和私有配置。安卓主线和正式版本使用同一包名与签名。仅允许 VVRemote/VVRemote 的 `main` 分支和 `v*` 发布标签通过隔离的 `sign-release` 任务读取 `android-signing` 环境中的签名机密。
- [Dependabot](.github/dependabot.yml) 每周汇总 GitHub Actions 更新。核对上游提交后同步 [pin_actions.py](.github/ci/pin_actions.py) 的 `PINS` 并运行 `--check`。工作流和组合动作均使用审核过的完整提交 SHA。Windows SDK 可用 `pwsh -File .github/ci/desktop_windows.ps1 -PrepareSdkOnly` 单独校验。CMake 下载外部归档时指定 `URL_HASH SHA256`。
- 工作台使用 Node.js 24。在 `desktop/ui-workspace` 执行 `npm ci`、`npm run lint`、`npm run format:check`、`npm test`、`npm run build`。打包时从 `desktop/src-tauri` 调用工作台锁文件安装的 `node ../ui-workspace/node_modules/@tauri-apps/cli/tauri.js`。在系统中英文、手动切换与深浅配色下检查主要页面。README 使用与语言匹配的截图及演示设备，避免暴露真实设备。
- 代码风格、静态检查与密钥扫描与 `.github/workflows/lint.yml` 保持一致。首次配置本地钩子执行 `pre-commit install`，全量校验执行 `pre-commit run --all-files`。也可按子目录单独执行与 CI 等价的命令：
  - 合约与密钥扫描：`python3 .github/ci/verify_contracts.py`、`python3 .github/ci/verify_localization.py`
  - Shell 脚本：`shellcheck .github/ci/*.sh`
  - Rust（`core/easytier-v2.7.2`）：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo clippy -p easytier --all-targets -- -D warnings`
  - Rust（`desktop/src-tauri`）：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`
  - TypeScript（`desktop/ui-workspace`）：`npm run lint`、`npm run format:check`
  - C++（`clang-format==20.*`）：`find server/Vibepollo/src desktop/stage-worker/src -type f \( -name '*.cpp' -o -name '*.cc' -o -name '*.c' -o -name '*.h' -o -name '*.hpp' \) -print0 | xargs -0 clang-format --style=file:server/Vibepollo/.clang-format --sort-includes=false --dry-run --Werror`
  - Python（`flake8==7.3.0`）：`flake8 --config server/Vibepollo/.flake8 .github/ci`、`flake8 --config server/Vibepollo/.flake8 --extend-ignore=E203,E501 server/Vibepollo`
  - Android（`mobile/moonlight-android`）：`./gradlew :app:lintNonRoot_gameRelease`
  - Apple（macOS）：`swiftlint lint --strict --config mobile/apple/.swiftlint.yml mobile/apple/Sources mobile/apple/Tests`（保留 `.github/ci/apple_tablet.sh` 中的 `plutil -lint`）
- 验证原生程序和协议时，使用实际构建的库与配套程序。Windows 和 Linux 分别执行 CTest、Rust 测试与安装包核验。Linux 用 [desktop_linux_deps.py](.github/ci/desktop_linux_deps.py) 从实际二进制生成依赖清单，检查 DEB、RPM 与安装模拟结果。安卓执行 Debug、Release 单元测试、资源检查、ABI 和签名校验。首次安装要与保留数据的升级分开验证。
- 重要改动同步更新对应测试。按仓库检查约束拆分过长文件。失败、跳过、未实测和通过应分别说明。发布前确认安装包来自目标源码、版本与签名一致、校验值可复算。[第三方许可](THIRD_PARTY.md)与[品牌声明](TRADEMARKS.md)和代码一起维护。

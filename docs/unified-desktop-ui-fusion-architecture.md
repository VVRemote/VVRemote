# 主控与被控二合一桌面端 UI 融合技术架构规范（基于 Moonlight-Qt 渲染核 + Vibepollo + Tauri v2）

本方案把主控与被控管理放在一个工作台，将实时图像、音频与输入处理放在原生进程。下文区分既有代码、迁移目标和验证方法。当前启用的平台能力、20% 帧时间余量、编码负载和画质测试见[串流性能与验收](STREAMING_PERFORMANCE.md)，线上格式见 [VSP/1](VSP1_NEXTGEN_STREAMING_STANDARD.md)。

## 1. 为什么不直接在 `moonlight-qt` 的 QML 上硬改融合？

对 `moonlight-stream/moonlight-qt` 源码核查后，其代码资产呈现鲜明的 **“底座极强、外壳受限”** 特征：

| 代码域（`moonlight-qt` 真实路径） | 资产评估结论 | 原因与融合影响 |
| :--- | :--- | :--- |
| **硬件解码与 20+ 原生渲染器**（`app/streaming/video/ffmpeg-renderers/*`、`pacer/*`、`app/shaders/*`） | **保留源码作为平台移植参考** | 已历经多年打磨跑通 Win `d3d11va`（含 10-bit `P010` / `Y410` 4:4:4 HDR 着色器与独立翻转）、macOS `vt_metal` / `vt_avsamplelayer`（含刘海屏与 EDR）、Linux `plvk`（`libplacebo` Vulkan HDR）/ `vaapi` / `drm` 直扫，重写极易踩驱动坑 |
| **跨平台输入、防钩子与多声道音频**（`app/streaming/input/*`、`audio/*`、`AntiHooking/`、`wm.cpp`） | **成熟稳健，保留并扩展 VSP/1** | 已解决三端裸鼠相对锁定、多手柄映射、系统快捷键拦截与 5.1/7.1 Opus 回放，仅需在传输层接入 `vibe-quic-core` C-ABI 与双工麦克风 |
| **Qt Quick / QML 界面与主线程模型**（`app/gui/*.qml`、`Session::exec()`、`moonlight-qt.pro`） | **严重阻碍双端融合，建议整层剥离** | ① `Session::exec()`（`session.cpp:1811`）在启动串流后**同步抢占并阻塞 GUI 主线程跑 `SDL_WaitEvent`**，若同一进程承载被控端交互，主控串流期间本机被控状态弹窗、配对审批与托盘响应会全部卡死；② QML 为电视大屏网格设计，开发被控端复杂表单（EasyTier 组网、虚拟屏、编码微调）成本远高于现代 Web 组件，且需额外携带 `70..100 MB` Qt6 GUI/QML 动态库 |
| **串流内纯文本叠加层**（`app/streaming/video/overlaymanager.h`） | **能力不足，原位升级为 `Dear ImGui`** | 原版仅用 `SDL_ttf` 在 CPU 侧把 `char text[1024]` 刷成静态文字贴图，无任何点击交互能力，无法承载防窥幕布一键开关与动态码率重配面板 |

**架构决策**　用独立的 `vv-stage-worker` 运行原生事件循环。仓库保留 Moonlight 参考源码。当前 CMake 实际编译的路径以 `stage_ffmpeg_decoder.cpp`、`stage_video_output.cpp`、`stage_live_window.cpp` 及各平台后端为准。

## 2. 技术栈选型总表

| 子系统角色 | 核心技术栈 | 运行期生命周期与内存特征 |
| :--- | :--- | :--- |
| **二合一桌面工作台** | Tauri v2、React 19、TypeScript、Vite、Tailwind CSS、Zustand | 按需构建窗口。跟踪关闭、销毁事件与子进程内存三个独立指标。 |
| **桌面常驻守护与 IPC 枢纽** | **Rust 2024（Tauri Core 主进程 + 原生系统托盘 `tray-icon`）** | **托盘常驻，内存目标待分平台验证**：负责局域网/EasyTier 在线状态订阅、拉起主控舞台进程、转发本机 `Vibepollo` 被控端控制指令及被控连接实时通知 |
| **主控媒体进程** | C++23、SDL2、FFmpeg、Dear ImGui、Windows D3D11 | Windows 首选 D3D11VA 表面直接绘制。兼容路径使用 SDL 纹理。无新帧、无交互时暂停重绘。 |
| **本机被控引擎** | C++23、Vibepollo、DDA、WGC、D3D11、硬件编码 | 独立服务与会话进程。主体切换时清空捕获缓存。受保护桌面必须同时具备本机授权、会话权限和系统访问能力。 |
| **跨端协议与穿透内核（SSOT）** | **Rust `vibe-quic-core` + EasyTier v2.6.4 Route A+** | 由主控端与被控端共享同一套 C-ABI / Rust crate（单端口 `47999/udp` `VP01` 零放大打洞、双轨视频、VDP1、拥塞反馈） |

## 3. 四层融合架构与三进程协作拓扑

### 3.1 分层架构与进程边界图

通过 **“同安装包、三进程司职、单工作台呈现”** 的分层方式，既让用户获得类似 TeamViewer / Parsec / `kuku-remote` 的“打开一个软件既能控别人、也能管本机被控”的极简一体感，又在操作系统内核层面实现了故障隔离、主线程互不阻塞与最小权限加固：

```mermaid
flowchart TB
    subgraph UI_Layer["L1 瞬态统一工作台层 (Tauri WebView · 首帧呈现后关闭)"]
        TabCtrl["远端设备舰队页 (主控选机 / 应用墙 / 快速直连)"]
        TabHost["本机被控中心页 (本机识别码 / CPace 配对审批 / 防窥与虚拟屏设置)"]
        TabNet["组网与诊断页 (EasyTier Route A+ 节点 / NAT 类型 / 编码器体检)"]
    end

    subgraph Bridge_Layer["L2 桌面协同守护层 (vv-remote 主进程 · Rust 常驻托盘)"]
        TrayMgr["原生系统托盘 (快速断开被控 / 防窥幕布开关 / 呼出工作台)"]
        WinGate["WebView 生命周期门控 (按需 build / 串流启动即 close + prevent_exit)"]
        HostRPC["被控端本地安全 IPC 客户端 (Named Pipe / Unix Socket + 0600 Token)"]
        StageSup["主控舞台进程监管器 (匿名管道下发会话密钥与状态回传)"]
    end

    subgraph Media_Layer["L3 主控原生舞台层 (vv-stage-worker · 演进自 moonlight-qt/app/streaming)"]
        Render["FFmpeg 硬解 + D3D11VA 纹理 / SDL 输出"]
        ImGuiHUD["Dear ImGui 同帧 GPU 悬浮抽屉 (替代原 SDL_ttf OverlayManager)"]
        InputAud["SDL2 键鼠 / 手柄输入 / 双声道 Opus 播放"]
        TransMux["VSP/1 C-ABI · 双轨视频与可选 VDP1"]
    end

    subgraph Host_Layer["L4 本机被控服务层 (vibepollo · C++23 服务 + Session-0 代理)"]
        HostCore["DDA / WGC 采集 + GPU 转换 + 硬件编码"]
        HostSec["OWNER_RIGHTS 进程加固 + Build>=19041 防窥幕布 + SudoVDA 虚拟屏"]
    end

    TabCtrl <-->|"Tauri Commands"| StageSup
    TabHost <-->|"Tauri Commands"| HostRPC
    TabNet <-->|"Tauri Commands"| WinGate
    WinGate --- TrayMgr
    StageSup <-->|"标准句柄管道 + 退出码"| TransMux
    TransMux --> Render
    ImGuiHUD --> Render
    InputAud --> TransMux
    HostRPC <-->|"本机回环鉴权 IPC (禁公网暴露)"| HostCore
    HostCore --- HostSec
```

### 3.2 当前模块与平台边界

- `host_screen_capture.cpp` 负责选择来源，`wgc_capture.cpp` 负责 Windows 采集会话，`d3d11_sdr.cpp` 处理 HDR 显示器到 SDR 输出的映射。DDA 使用系统报告的变化矩形。虚拟输出整屏重绘时，`d3d11_damage.cpp` 可以比较变化的 8×8 区块。
- `d3d11_encoder_input.cpp` 通过硬件表面池供应 NV12。驱动无法直接编码时可切回 CPU 输入。主控端 `d3d11_presenter.cpp` 和 ImGui 共用一个交换链。
- `desktop_cadence.h` 区分局部编辑、静止和大面积运动。`frame_budget.h` 在每帧开始时固定期限。过载时只调整后续时间片。`frame_pacer.h` 按单调时钟调度。
- `vsp_stream_transport.cpp` 调用 Rust C 接口。`desktop_patch.cpp` 仅提取需要的矩形，`desktop_patch.rs` 负责 VDP1 编解码，`server_patch.rs` 检查网络准入。
- Windows 的直接表面路径和测试结果不能外推到其他平台。Metal、Vulkan、完整 10 位输出及不同平台的硬件独立翻转应按实际构建和测量单独标注。

## 4. 核心业务交互流程

### 4.1 统一工作台的双角色界面组织（单窗口零割裂）

打开桌面端主窗口后，采用左侧窄导航栏切换三大核心视图（无需用户在两个软件或浏览器后台之间来回跳转）：

1. **「远程控制（主控端）」视图**：
   * 自动聚合局域网 mDNS 与 EasyTier Route A+ 虚拟网格内的在线主机卡片（区分 `LAN 直连`、`P2P 已打洞`、`中继待授权` 状态徽章）；
   * 单击主机可直接进入「桌面直连」或展开应用墙（Steam / 生产力软件快捷图标），支持一键生成免 WebView 桌面直连快捷方式（`--connect`）。
2. **「本机被控（Vibepollo）」视图**：
   * 顶部常驻**本机被控总开关**与当前连接状态条（当前若有远端手机/电脑连入本机，实时展示对方设备名、传输路径、码率，并提供 **「一键踢出断开」** 与 **「暂停输入」** 按钮）；
   * 内置 **CPace 配对卡片**（点击生成一次性短 PIN 或含本机 Ed25519 指纹的配对二维码供手机 `VV远程` 扫码，配对成功后直接在列表勾选细粒度权限位 `0xBF` 与高危 `PERM_ADMIN 0x40`）；
   * 直接集成虚拟屏（`SudoVDA` 策略）、开机登录前服务自启、防窥幕布默认策略与 GPU 编码器选择，彻底替代传统 Sunshine 必须打开浏览器输 `https://localhost:47990` 忽略证书警告的繁琐体验。
3. **「组网与诊断」视图**：
   * 可视化配置 EasyTier Route A+ 引导节点（自动过三仓同构 URI 规范化器校验）、查看本机 `6` 档 NAT 步幅分类测试结果与 `UPnP/PCP` 网关映射状态。

### 4.2 工作台到首帧的切换

1. 守护进程通过匿名管道投递启动参数。编解码、视频数据和输入不经过 WebView。
2. 媒体进程建立会话、创建窗口和渲染后端。仅在第一张有效视频帧通过呈现准入且 Present 成功后发出 `STAGE_READY`。连接提示与 HUD 绘制不算首帧。建窗失败或等待首帧超过 10 秒时报告 `STAGE_ABORT`。
3. 工作台收到就绪事件后请求关窗，托盘继续驻留。媒体进程退出后恢复工作台。WebView 销毁事件、渲染子进程退出时间、进程树内存和首个可交互画面须分别采样。
4. 同机双向串流共用显卡和内存带宽。测试时应分别统计本机编码进程和解码进程，以及并发时的帧耗时分布。

## 5. 五项关键技术要点与安全红线

### 5.1 本机被控服务（`Vibepollo`）与桌面壳（`L2`）的本地 IPC 安全隔离

传统串流服务端在 `localhost` 开 HTTP/HTTPS 端口极易遭受浏览器恶意网页的 **CSRF / DNS Rebinding 跨站本地提权攻击**（诱导用户点开网页即可静默配对控制本机）。融合架构强制采用**非 TCP 公网绝缘 IPC**：

* **Windows**：使用绑定当前交互会话的命名管道 `\\.\pipe\vibepollo_local_ctrl_s<sid>`，管道 DACL 仅授权 `LocalSystem (SY)`、`Administrators (BA)` 与当前登录用户（`IU`），并校验连接端进程签名/同目录镜像路径为 `vv-remote.exe`；
* **macOS / Linux**：使用 `0600` 权限目录受控的 Unix Domain Socket（`$XDG_RUNTIME_DIR/vibepollo/ctrl.sock`），通过 `SO_PEERCRED / LOCAL_PEERCRED` 内核凭据校验调用者 `UID` 一致性，从根源上消灭浏览器跨站调用风险。

### 5.2 显示与画质

Windows 原生路径中视频转换与 ImGui 在同一后备缓冲区内完成。GPU 完成事件与 Present 准入都须在本地帧期限内。没有新图像、区域更新或 HUD 交互时等待媒体事件。独立翻转需要实际呈现模式证据。

Windows HDR 桌面优先读取线性 scRGB，根据显示器 SDR 白点映射到 BGRA8，再转换为 BT.709 限幅 NV12。该路径交付 SDR。原生 HDR10 和动态元数据呈现仍需单独的端到端验证。

### 5.3 编解码缓冲区生命周期

- Rust 重组并拆出侧带。桌面客户端将完整压缩码流复制一次到可复用的 FFmpeg 缓冲区，末尾留出 `AV_INPUT_BUFFER_PADDING_SIZE` 个零字节。解码器通过引用计数持有输入，在独占前不允许覆写。
- 硬件解码表面由 AVFrame 保持到消费完成。D3D11VA 与呈现器共享设备，GPU 兼容路径无需将原始图像搬回 CPU。硬件不支持时使用显式回读和 SDL 纹理。
- 自动编码的 SDR 会话在双方协商后可使用 VDP1。局域网和 P2P 按各自的质量及预算限制准入，代理和中继不发送。多矩形、移动和静止细化均依附于最近一张完整视频基准。新基准替代全部旧叠加。
- 控制端的编码格式默认双端协商，也可手动选择。其余七个性能实验默认关闭，单设备设置可覆盖全局值。主机报告能力，协商结果仅在当前控制端显示。固定中心压缩与局部更新互斥，触控继续使用原逻辑画布。参阅[性能实验和验收](STREAMING_PERFORMANCE.md)。

### 5.4 自串流防呆双重锁（UI 层置灰 + 协议层 `-409` 兜底）

由于桌面端同时集成了主控与本机被控，用户在设备列表里极易看到“本机”自己：

* **UI 层主动识别折叠**：`L2` 守护进程在向 `L1` 前端推送设备列表前，比对本机 `Vibepollo` 的 `32 B` Ed25519 公钥：命中本机自身时不在「远程设备」列表渲染连接按钮，而是自动归并跳转至「本机被控」标签页；
* **传输层硬熔断**：即便用户手动输入 `127.0.0.1` 或本机局域网 IP 强行连接，`vibe-quic-core` 在握手首帧比对公钥命中即返回 `CONNECT_ERR_SELF_LOOPBACK = -409`，彻底杜绝本机开启防窥幕布后自锁黑屏或无限镜面编码风暴。

### 5.5 模块化代码体积纪律

* **C++ 舞台层（`stage-worker/`）**：延续 `moonlight-qt` 按平台渲染器拆分的优良结构（`d3d11va.cpp`、`vt_metal.mm`、`plvk.cpp` 各自独立），新增的 VSP 传输适配与 ImGui HUD 拆分为独立编译单元，单文件严格 `< 1,000` 行；
* **前端工作台（`ui-workspace/`）**：按 `features/controller`（主控选机与应用墙）、`features/host`（本机 Vibepollo 管控）、`features/network`（EasyTier 组网与 NAT 诊断）三域物理分目录，共享同一套 `shadcn/ui` 基础原子组件与编译期从 Rust 自动导出的 `vspConstants.ts`，单个 `.tsx` 文件严格控制在 `< 400` 行。

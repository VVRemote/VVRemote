# Artemis + EasyTier 免 VPN 内置组网、半透明快捷抽屉与骁龙专项优化说明

## 核心架构

1. **无 VPN 用户态组网 (`com.easytier.jni`, `com.limelight.easytier`)**
   - `no_tun = true` + `use_smoltcp = true`，在进程内通过 `127.26.X.Y` 独立回环地址映射 Sunshine/Apollo 全端口族（TCP `47984/47989/48010`，UDP `47998-48000/48002/48010`），无需 `VpnService` 或 Root，服务端零改动。
   - **同局域网物理直连优先**：`ComputerManagerService.parallelPollPc()` 优先采纳物理局域网 `localAddress`（零隧道开销）；跨网段 `220ms`、异地同网段（如 `192.168.1.x`）在 UUID 校验通过后 `600ms` 自动切入 EasyTier 回环链路。
   - **P2P 默认 / 单次中转自动回切**：默认开启 `latency_first = true`、`enable_ipv6 = true`、`default_protocol = "udp"`、`need_p2p = true`、`enable_kcp_proxy = true`、`enable_quic_proxy = false`、`enable_encryption = false`、`1312B` 零分片包长；开启「单次中转」仅对当次会话生效，断开串流或快速重连时自动同步回切 P2P。
   - **结构化 AST 配置与无损热更新 (`TomlDocument`, `EasyTierJNI.patchPortForwards`)**：通过类型化 AST 深度合并自定义 TOML 块、支持脱敏预览双模式渲染（零手工字符串拼接），并在主机回环映射变更时通过 `patchPortForwards` 原子热切换转发规则，不断开既有 P2P 隧道。

2. **单调亮度阶梯半透明视觉与人机工学抽屉 (`com.limelight.ui.sidebar`)**
   - **零合成延迟烟熏毛玻璃 (`sidebar_colors.xml`, `sidebar_bg_*.xml`)**：保持 `StreamView` 硬件 `HWC Device` 直通扫描（避免跨窗口 GPU 高斯模糊带来的 `+4.2~8.3ms` 合成延迟），通过黑曜石微渐变底板（`#D9111722 -> #CF0A0E15`）、漫反射亮雾卡片（`#1AC8D6EE`）与 `1dp` 顶部高光描边（`#26D6E4FA`）维持纯白/纯黑画面下的单调亮度层级与 WCAG AA+ 对比度；悬浮球采用外暗环 + 内高光双环抗隐身结构。
   - **防误触与零黑洞交互 (`FloatingBallController`, `QuickSidebarDrawer`)**：在父容器挂载同构 `SystemGestureExclusionRects` 与 `TouchDelegate`（`>= 48dp × 56dp`），贴合屏幕物理边缘并动态避让挖孔与软键盘；触控板/直控指针模式单击即开，游戏触控模式支持「点按唤醒」或「单笔向内快拉（`>= 360dp/s`）」直开；抽屉跟随悬浮球左右停靠镜像滑出，收起首帧（`0ms`）立即归还串流焦点，快捷键面板支持「连发保持面板展开」开关。

3. **后台保持连接与秒级画面恢复 (`StreamKeepAliveService`, `MediaCodecDecoderRenderer`, `Game`)**
   - **生命周期解耦与前台保活**：仅在显式退出时销毁连接；串流建立时启动 `mediaPlayback` 前台服务并持有 `PARTIAL_WAKE_LOCK` 与 `200ms` 后台保活心跳，通知栏支持一键返回、静音与断开。
   - **零功耗挂起与 IDR 秒级恢复**：`surfaceDestroyed` 同步将 `MediaCodec` 切换至 `16x16` 占位 `Surface` 跳过后台硬解；切回前台 `attachSurface` 重新绑定 `Surface` 并通过 `DR_NEED_IDR` 请求关键帧恢复画面。

4. **高通骁龙芯片全链路专门优化 (`MediaCodecHelper`, `SnapdragonPerfHintController`, `MediaCodecDecoderRenderer`, `Game`)**
   - **Adreno/QTI VPU 零 B 帧延迟与 6 级安全回退**：兼容 3~4 位 Adreno 型号与 `Build.SOC_MANUFACTURER` 冷启动识别，探测 `getSupportedVendorParameters()`，统一开启 `vendor.qti-ext-dec-picture-order.enable = 1` 与软件输出栅栏（8 Gen 2/3/Elite），并在 6 级参数回退中全程保留 `KEY_LOW_LATENCY = 1`。
   - **ADPF 性能提示会话 (`SnapdragonPerfHintController`)**：Android 12+ 绑定解码输入、输出渲染与 Choreographer 三线程 TID 至 `PerformanceHintManager.Session`，维持 Oryon/Prime 核心高效频点且后台挂起零开销。
   - **LTPO 高刷锁定、FastConnect 低延迟锁与 LTO 原生编译**：内置屏幕显式锁定 `preferredDisplayModeId` + `Surface.FRAME_RATE_COMPATIBILITY_FIXED_SOURCE` 突破 ROM 60Hz 锁帧；独立管理 FastConnect `WIFI_MODE_FULL_LOW_LATENCY`；`libmoonlight-core` 启用 `arm64-v8a` `-O3 -flto=thin` 编译优化。

5. **极低延迟音频、Wi-Fi WMM QoS 与回前台零黑屏/零花屏闭环 (`AndroidAudioRenderer`, `PlatformSockets.c`, `VideoStream.c`, `MediaCodecDecoderRenderer`)**
   - **音频零积压与 FastTrack 旁路**：修复上游将 `playHostAudio` 误传给 `enableAudioFx` 导致丢失低延迟混音通路的缺陷；采用 16 字节对齐 `DirectByteBuffer` + `WRITE_NON_BLOCKING` 零 GC 桥接，禁用 Android 13+ Spatializer 劫持，基于 `getPlaybackHeadPosition()` 实施 `42ms` 软抽帧斜坡缝合与 `110ms`/回前台瞬时硬泄洪，并将 `RtpAudioQueue` 乱序慢恢复窗口由 `163.8s` 压缩至 `5.0s`。
   - **网络 WMM 硬件队列与 `recvmmsg` 高码率收包**：为音频/控制/输入打纯 `DSCP EF`（`WMM AC_VO`）+ 锁定本机 `SO_PRIORITY=6`（去除 `enet` `ECT(1)` 污染与丢包降级），为视频打 `DSCP CS4`（`WMM AC_VI`）；视频接收缓冲扩展至 `8192` 包并采用 `recvmmsg` 批量系统调用与全码率异步 `VideoDec` 解耦；`NvHTTP` 启用 15 秒 mTLS 连接复用并消除字面量 IP 裸 TCP `RST` 探测。
   - **回前台首帧纯净 IDR 门控与高刷渲染同步**：导出线程安全 `MoonBridge.requestIdrFrame()` 配合 `150ms/350ms` 静态桌面补发、完整 `VPS/SPS/PPS` 门控与 `VideoDepacketizer` 新 IDR 前置陈旧帧自动清空；修复 `Game` 强行覆盖 `framePacing = BALANCED`、90Hz/144Hz 屏幕 `Choreographer` 掉半帧、HDR10 `Full Range` 灰白失色及 3D 模式前后台切换死锁/黑屏问题。

6. **标准化脱敏结构化异常日志、启动熔断与输入智能归一化 (`com.limelight.diagnostics`, `EasyTierInputNormalizer`)**
   - **三层脱敏诊断流水线 (`DiagnosticLogManager`, `LogSanitizer`, `EasyTierLogBridge`, `callbacks.c`)**：统一 Rust FFI 事件环、C NDK `Limelog` 与 Java 各子系统为 `[ISO-8601Z][LEVEL][SUBSYSTEM][CODE] message | thread=... | err=...` 规范格式，内置 512 槽内存环、双滚动磁盘持久化、独立键名令牌桶限流（`10s` 窗口自动统计 `(+N suppressed)`）与全链路密钥/URI 凭据自动脱敏。
   - **崩溃面包屑与启动熔断保护 (`CrashBreadcrumbInstaller`, `StartupCircuitBreaker`)**：捕获未处理异常与 Android 11+ `ApplicationExitInfo` 原生信号退出原因，连续未完成原生启动自动熔断暂停自启并保留全部用户配置。
   - **全角/零宽/协议智能归一化 (`EasyTierInputNormalizer`, `SafeServiceBinder`)**：自动清洗中文全角标点、零宽/不换行空白符，智能补全 `udp/tcp/wg/quic/ws/wss/txt/srv` 节点 URI、IPv6 方括号及 `CIDR:port` 端点，并通过 `SafeServiceBinder` 统一收口服务绑定时序。

## 构建步骤

```bash
# 1. 编译 EasyTier Android JNI 原生库（支持 16KB 页对齐与 Android 硬加固补丁）
chmod +x scripts/build_easytier_android.sh
./scripts/build_easytier_android.sh

# 2. 运行单元测试并打包 APK
./gradlew testNonRoot_gameReleaseUnitTest assembleNonRoot_gameRelease
```

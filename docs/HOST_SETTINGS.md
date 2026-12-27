# 桌面被控设置与生效条件

工作台连接的是 [VV 被控服务](../desktop/stage-worker/src/host_daemon_backend.h)。旧版 Vibepollo 网页中的同名选项可能走另一条实现路径。下面按迁移前的两个工作台目录逐项列出 18 + 20 个可保存字段。另列本次新增的 Linux 显示器选项，共 39 项。

服务通过本地 `host.get_config` 和 `host.save_config` 返回 `vv_host_settings`。其中 `keys` 决定设置列表和搜索结果，`encoders` 表示本次被控服务验证可用的编码器，`outputs` 提供当前显示器名称。这些信息不写入配置文件。保存时服务重新校验平台、枚举和数值范围，整批拒绝不支持的字段。升级前已保存的停用项保留在磁盘上。离线或写入失败时，工作台保留尚未保存的修改。

| 序号 | 字段 | 生效平台与实际用途 |
| ---: | --- | --- |
| 1 | `virtual_display_mode` | 隐藏。控制端按会话选择实体屏或虚拟屏。 |
| 2 | `virtual_display_layout` | 隐藏。副屏与独占模式由控制端请求。 |
| 3 | `dd_use_sunshine_virtual_display_driver` | 隐藏。Windows 虚拟屏由显示服务和驱动管理。 |
| 4 | `vsp_vdd_disconnect_grace_sec` | Windows。意外掉线后保留虚拟屏的时长，正常断开按会话策略释放。 |
| 5 | `dd_resolution_option` | 隐藏。会话按控制端请求处理分辨率。 |
| 6 | `dd_refresh_rate_option` | 隐藏。刷新率取决于会话策略与显示器可用模式。 |
| 7 | `dd_hdr_option` | 隐藏。当前桌面串流提供 SDR。 |
| 8 | `dd_config_revert_on_disconnect` | 隐藏。恢复显示是会话清理的一部分。 |
| 9 | `encoder` | Windows、Linux。新连接只尝试指定厂商的硬件，失败时可尝试相同格式的软件编码。自动模式允许尝试多个厂商。 |
| 10 | `av1_mode` | Windows、Linux 探测到 AV1 时可选。0 自动，1 禁用。 |
| 11 | `hevc_mode` | 支持 HEVC 的主机。0 自动，1 禁用。旧值 2 和 3 仅允许当前实际支持的 SDR 格式。 |
| 12 | `max_bitrate` | 目标视频码率限于 1,500–250,000 kbps。编码器始终采用主机与控制端上限中的较低值，实际码率还受网络调节。 |
| 13 | `fec_percentage` | 限制动态纠错的目标百分比。发送目标取建议值与上限的较低值，实际纠错包数还受分片取整和恢复策略影响。 |
| 14 | `nvenc_preset` | 探测到 NVENC 时可选。用到对应编码器时写入 FFmpeg 的 `preset`。 |
| 15 | `nvenc_realtime_hags` | 隐藏。服务未提供 HAGS 优先级开关。 |
| 16 | `qsv_preset` | 探测到 QSV 时可选。用到对应编码器时写入 `preset`。 |
| 17 | `amd_quality` | 探测到 AMF 时可选。用到对应编码器时写入 `quality`。 |
| 18 | `vt_realtime` | 隐藏。macOS 的 VideoToolbox 使用固定实时模式。 |
| 19 | `capture` | Windows。可选择自动、DXGI 桌面复制或 Windows 图形捕获，具体回退由采集策略决定。 |
| 20 | `wgc_direct_encoder_input` | Windows。允许把兼容的 GPU 表面直接交给编码器。 |
| 21 | `frame_limiter_enable` | 隐藏。帧节奏与工作预算由串流引擎管理。 |
| 22 | `stream_audio` | 检测到 Opus 编码和采集路径时可选。按会话的声音去向传输双声道音频。 |
| 23 | `audio_format` | 隐藏。当前桌面串流只提供 Opus。 |
| 24 | `vsp_duplex_mic_aec` | 探测到独立虚拟音频端点时可选。上行语音还需控制端请求与会话授权。 |
| 25 | `vsp_spatial_audio_objects` | 隐藏。系统回采没有空间对象位置，协商和音频包均不声明对象元数据。 |
| 26 | `keyboard_mouse_backend` | 隐藏。各平台使用自身的输入实现，未提供可切换的 VHF 驱动。 |
| 27 | `controller` | Windows、Linux。关闭时释放虚拟手柄并停止注入。开启后仍需 ViGEmBus 或 uinput 访问权限。 |
| 28 | `high_resolution_scrolling` | Windows、macOS。开启时保留细小滚动，关闭时各轴分别累积到一格再注入。X11 只支持整格。 |
| 29 | `native_pen_touch` | Windows。优先使用支持压力的原生触控。关闭时主触点模拟鼠标，切换前释放旧触点。 |
| 30 | `vsp_quic_port` | 设置 QUIC 监听端口，范围 1024–65535。 |
| 31 | `vsp_zero_tax_dynamic_fec` | 按网络反馈启用动态纠错。关闭时发送目标为零。 |
| 32 | `easytier_enabled` | 启动或停止本机组网，启用时需要房间名。 |
| 33 | `easytier_network_name` | 进入组网配置中的房间名。 |
| 34 | `easytier_listener_port` | 组网监听端口，范围 1024–65534。 |
| 35 | `easytier_peers` | 通过组网编辑器维护启用的服务器。官方节点禁止业务中转。 |
| 36 | `sunshine_name` | 设置发现应答、主机引导信息与组网使用的名称。 |
| 37 | `vsp_wire_e2e_timestamps` | 隐藏。逐帧探针由会话的网络调试开关控制。 |
| 38 | `min_log_level` | 隐藏。当前被控服务未提供运行时日志等级调节。 |
| 39 | `output_name` | 新增 Linux X11 选项。可选当前连接的显示器，留空使用主屏。更改后重新连接。 |

[设置验证与兼容读取](../desktop/stage-worker/src/host_settings.h)和[工作台目录](../desktop/ui-workspace/src/features/host/vibepolloSettingsCatalog.ts)负责设置范围。[编码器选择](../desktop/stage-worker/src/host_encoder_settings.h)、[视频能力](../desktop/stage-worker/src/host_experiments.h)、[音视频发送](../server/Vibepollo/src/vsp_host_coordinator.cpp)与[输入注入](../desktop/stage-worker/src/host_os_bridge.cpp)负责应用配置。服务首次读取设置时使用合成帧逐项验证厂商编码器，并缓存结果。安装或更新显卡驱动后，请重启被控服务重新检测。实际串流还会按当前设置与画面来源协商编码格式。

离线检查使用 [test_host_settings](../desktop/stage-worker/tests/test_host_settings.cpp) 和 [hostSettings.test.tsx](../desktop/ui-workspace/src/__tests__/hostSettings.test.tsx)。两者使用模拟数据，实际显示器、编码器和音频设备仍需按目标平台验证。

//! Native UI messages. API identifiers and interpolation names are stable across copy edits.
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub enum Language {
    #[default]
    #[serde(rename = "system")]
    System,
    #[serde(rename = "zh-CN")]
    Chinese,
    #[serde(rename = "en")]
    English,
}

pub fn system_language() -> Language {
    #[cfg(windows)]
    let zh = {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetUserDefaultUILanguage() -> u16;
        }
        // SAFETY: this call takes no inputs and has no ownership requirements.
        (unsafe { GetUserDefaultUILanguage() } & 0x03ff) == 4
    };
    #[cfg(target_os = "macos")]
    let zh = crate::macos::prefers_chinese();
    #[cfg(not(any(windows, target_os = "macos")))]
    let zh = ["LC_ALL", "LC_MESSAGES", "LANGUAGE", "LANG"]
        .iter()
        .filter_map(|key| std::env::var(key).ok())
        .find(|value| !value.is_empty())
        .is_some_and(|tag| {
            tag.split(['-', '_', ':', '.'])
                .next()
                .is_some_and(|s| s.eq_ignore_ascii_case("zh"))
        });
    if zh {
        Language::Chinese
    } else {
        Language::English
    }
}

impl Language {
    pub fn tag(self) -> &'static str {
        match self {
            Self::Chinese => "zh-CN",
            Self::English => "en",
            Self::System => "system",
        }
    }

    fn resolve(self) -> Self {
        match self {
            Self::System => system_language(),
            other => other,
        }
    }
}

static CHINESE: AtomicBool = AtomicBool::new(false);

pub fn set_language(choice: Language) {
    CHINESE.store(choice.resolve() == Language::Chinese, Ordering::Relaxed);
}

fn chinese() -> bool {
    CHINESE.load(Ordering::Relaxed)
}

pub fn current() -> Language {
    if chinese() {
        Language::Chinese
    } else {
        Language::English
    }
}

pub fn join_sentences(parts: &[&str]) -> String {
    parts.join(if chinese() { "。" } else { " · " })
}

// Use named arguments in both branches. The compiler rejects missing, extra
// or misspelled placeholders, and different languages can change their order.
macro_rules! text {
    ($id:ident, $zh:literal, $en:literal) => {
        pub fn $id() -> &'static str { if chinese() { $zh } else { $en } }
    };
    ($id:ident($($arg:ident),+), $zh:literal, $en:literal) => {
        pub fn $id($($arg: impl std::fmt::Display),+) -> String {
            if chinese() { format!($zh, $($arg = $arg),+) }
            else { format!($en, $($arg = $arg),+) }
        }
    };
}

text!(service_stopped, "服务未运行", "Service stopped");
text!(probing, "后台探测中…", "Checking in the background…");
text!(not_tested, "未检测", "Not tested");
text!(
    detect_nat,
    "正在通过 STUN 节点测量当前网络映射类型",
    "Checking NAT mapping with STUN"
);
text!(
    manual_check,
    "可在网络诊断中手动检测",
    "Run a manual check under Network"
);
text!(
    gateway_pending,
    "网关自动映射待确认",
    "Waiting for gateway mapping"
);
text!(
    gateway_mapped(mapped_wan),
    "网关已映射公网端点 {mapped_wan}",
    "Gateway mapped {mapped_wan}"
);
text!(
    empty_endpoint,
    "远端节点地址不能为空",
    "Enter a remote address."
);
text!(
    self_host,
    "不能将当前电脑自身添加为远程被控设备",
    "This computer cannot be added as a remote host."
);
text!(
    public_key,
    "远端 Ed25519 钉死公钥必须为 64 位十六进制字符串（或留空后使用配对码配对）",
    "The Ed25519 public key must be 64 hexadecimal characters. Leave it blank to pair by PIN."
);
text!(pending_handshake, "待握手探测", "Awaiting handshake");
text!(full_desktop, "完整桌面", "Full desktop");
text!(enter_pin, "请输入 6 位 PIN 码", "Enter a six-digit PIN.");
text!(
    paired(fingerprint),
    "配对成功 ({fingerprint})",
    "Paired ({fingerprint})"
);
text!(hardware_encoder, "硬件编码", "Hardware encoder");
text!(
    mesh_paired(fingerprint),
    "异地组网配对成功 ({fingerprint})",
    "Paired over the mesh ({fingerprint})"
);
text!(pair_error(err), "配对失败: {err}", "Pairing failed · {err}");
text!(
    text_sent(endpoint, bytes),
    "已向 {endpoint} 投递 {bytes} B UTF-8 文本",
    "Sent to {endpoint} · {bytes} bytes of UTF-8 text"
);
text!(
    select_local_file,
    "请选择本地真实文件后再发起传输",
    "Select a local file to send."
);
text!(
    transfer_error(err),
    "文件传输失败: {err}",
    "Transfer failed · {err}"
);
text!(
    proxy_accepted,
    "SOCKS5 已接受 UDP 转发。代理模式下不向设备发送直连测速包。",
    "SOCKS5 accepted UDP forwarding. Direct probes are disabled when using a proxy."
);
text!(
    no_selection,
    "未选择要发送的文件或文件夹",
    "No files or folders selected."
);
text!(
    choose_paired,
    "请选择已配对的远程设备",
    "Select a paired computer."
);
text!(invalid_identity, "设备身份无效", "Invalid device identity.");
text!(
    file_timeout,
    "连接文件通道超时",
    "File connection timed out."
);
text!(
    directory_timeout,
    "读取目录超时",
    "Reading the folder timed out."
);
text!(
    open_nat,
    "Tier-1 Open Internet (公网直通无 NAT)",
    "Tier 1 · Open Internet (no NAT)"
);
text!(
    open_direct,
    "公网 UDP 47999 原生直连 (0 打洞开销)",
    "Direct UDP 47999 with no traversal"
);
text!(
    cone_nat,
    "Tier-2 Endpoint-Independent Cone (锥形 NAT · 可 P2P 直连)",
    "Tier 2 · Endpoint-independent cone NAT"
);
text!(
    cone_direct,
    "单端口 47999/udp VP01 1-RTT 零放大直连打洞",
    "VP01 single-port P2P on UDP 47999"
);
text!(
    increment_nat(stride),
    "Tier-3 线性递增对称 NAT (步幅 +{stride})",
    "Tier 3 · Incremental symmetric NAT (+{stride})"
);
text!(
    increment_hint(stride),
    "线性步幅预测 (+{stride} ±1 邻域端口波束并发打洞)",
    "Predict the next port (+{stride}) and try adjacent ports"
);
text!(
    decrement_nat(stride),
    "Tier-4 线性递减对称 NAT (步幅 -{stride})",
    "Tier 4 · Decremental symmetric NAT (-{stride})"
);
text!(
    decrement_hint(stride),
    "线性步幅预测 (-{stride} ±1 邻域端口波束并发打洞)",
    "Predict the next port (-{stride}) and try adjacent ports"
);
text!(
    random_nat,
    "Tier-5 随机端口对称 NAT (需双端并发波束或 EasyTier 辅助)",
    "Tier 5 · Random symmetric NAT"
);
text!(
    random_hint,
    "临时端口偏置波束并发探测 + EasyTier Route A+ 兜底",
    "Try parallel probes and fall back to EasyTier"
);
text!(
    stun_timeout,
    "Tier-6 公网 STUN 未响应 (离线局域网环境或 UDP 受限)",
    "Tier 6 · Public STUN unavailable"
);
text!(
    lan_available,
    "局域网直连可用；跨公网建议启用 EasyTier TCP/WSS 引导隧道",
    "LAN available. Try an EasyTier TCP or WSS server across networks."
);
text!(
    gateway_endpoint(wan_copy),
    "网关 PCPv2 / UPnP 已映射公网端点 {wan_copy}",
    "PCPv2 / UPnP endpoint {wan_copy}"
);
text!(
    stun_endpoint(observed_wan),
    "STUN 公网反射地址 {observed_wan}（网关未分配静态端口映射）",
    "STUN public endpoint {observed_wan} (no static mapping)"
);
text!(
    no_mapping,
    "未检测到公网映射（当前仅局域网 / 内网可达）",
    "No public mapping. Only local or private routes are available."
);
text!(nat_failed, "NAT 探测任务异常中断", "NAT check interrupted");
text!(lan, "局域网直连", "LAN");
text!(unknown, "未知", "Unknown");
text!(
    mesh_pair_unavailable,
    "组网配对未完成，请检查设备连接或重新生成配对码。",
    "Network pairing failed. Check the connection or generate a new code."
);
text!(
    pin_or_key,
    "请输入 6 位 PIN 码或配对密钥",
    "Enter a six-digit PIN or pairing key."
);
text!(bad_address(e), "地址无效: {e}", "Invalid address · {e}");
text!(
    remote_requires_key,
    "非局域网设备请使用配对密钥",
    "Use a pairing key outside the LAN."
);
text!(
    untrusted,
    "目标主机尚未完成 Ed25519 配对钉死，请先配对",
    "Pair with this host to verify its Ed25519 key."
);
text!(
    resolve_failure(endpoint, e),
    "无法解析远端地址 '{endpoint}': {e}",
    "Could not resolve '{endpoint}' · {e}"
);
text!(
    host_timeout(endpoint),
    "连接远端主机 {endpoint} 超时",
    "Connection to {endpoint} timed out."
);
text!(empty_text, "发送文本不能为空", "Enter text to send.");
text!(pair_host, "请先配对目标主机", "Pair with the host first.");
text!(
    clipboard_timeout,
    "剪贴板请求超时",
    "Clipboard request timed out."
);
text!(
    clipboard_invalid,
    "无法同步剪贴板，请检查远端权限和纯文本内容",
    "Check clipboard permissions and plain-text content."
);
text!(
    clipboard_empty,
    "远端剪贴板无可用文本",
    "The remote clipboard has no usable text."
);
text!(
    source_error(source_path, e),
    "无法读取本地路径 '{source_path}': {e}",
    "Could not read '{source_path}' · {e}"
);
text!(
    symlink,
    "不支持直接传输符号链接",
    "Symbolic links cannot be transferred directly."
);
text!(
    not_file(source_path),
    "'{source_path}' 不是普通文件或文件夹",
    "'{source_path}' is not a regular file or folder."
);
text!(
    pair_first,
    "目标主机尚未完成 Ed25519 配对，请先配对",
    "Pair with the target computer before transferring files."
);
text!(
    item_count(size, file_count),
    "{size} ({file_count} 项)",
    "{size} ({file_count} items)"
);
text!(folder, "文件夹", "Folder");
text!(download_dialog, "选择接收目录", "Choose download folder");
text!(upload_dialog, "选择要发送的文件", "Select files to send");
text!(
    out_of_range,
    "串流参数超出可用范围",
    "Stream settings are out of range."
);
text!(
    no_profile,
    "没有这台设备的配置",
    "No profile for this device."
);
text!(
    invalid_settings,
    "无效的串流设置",
    "Invalid stream settings."
);
text!(
    unsupported_settings,
    "不支持的串流设置",
    "Unsupported stream setting."
);
text!(
    bad_mac(raw_mac),
    "无效 MAC 地址格式: {raw_mac}",
    "Invalid MAC address · {raw_mac}"
);
text!(
    bad_segment(part),
    "无效 MAC 字节段 '{part}'",
    "Invalid MAC address segment '{part}'"
);
text!(
    bad_hex(part),
    "无效十六进制 MAC 字节 '{part}'",
    "Invalid hexadecimal byte '{part}'"
);
text!(
    wol_socket(e),
    "创建 UDP 广播套接字失败: {e}",
    "Could not create a UDP broadcast socket · {e}"
);
text!(
    wol_sent(target, sent, normalized_mac),
    "已向 {target} 广播 {sent} B WOL 魔术包 ({normalized_mac})",
    "Sent a {sent}-byte wake packet to {target} ({normalized_mac})"
);
text!(
    wol_failed(normalized_mac, e),
    "发送 WOL 广播包失败 ({normalized_mac}): {e}",
    "Could not broadcast to {normalized_mac} · {e}"
);
text!(
    this_host(local_host_name),
    "{local_host_name} (本机)",
    "{local_host_name} (local)"
);
text!(
    gateway_wait,
    "PCPv2 / UPnP 待网关响应（VP01 零放大直连打洞就绪）",
    "Waiting for PCPv2 / UPnP. Direct probes are ready."
);
text!(
    pcp_mapping(mapped_wan_endpoint),
    "PCPv2 已映射公网端点 {mapped_wan_endpoint}（已过滤 100.64.0.0/10 CGNAT）",
    "PCPv2 mapped {mapped_wan_endpoint} (CGNAT excluded)"
);
text!(
    restricted_nat,
    "Tier-2 Address-Restricted Cone (可 1-RTT 零放大直连)",
    "Tier 2 · Address-restricted cone NAT"
);
text!(
    authenticated_probes,
    "单端口 47999/udp VP01 对称密钥 HMAC 零放大并发探测",
    "Authenticated VP01 probes over UDP 47999"
);
text!(host_service, "VV远程 被控服务", "VV Remote Host Service");
text!(
    valve_missing,
    "Valve 官方清单中未找到 bins_win32 条目",
    "The Valve manifest is missing the bins_win32 entry."
);
text!(
    valve_open,
    "Valve 官方清单格式异常（缺少左括号）",
    "The Valve manifest is missing an opening brace."
);
text!(
    valve_close,
    "Valve 官方清单格式异常（缺少右括号）",
    "The Valve manifest is missing a closing brace."
);
text!(
    driver_name,
    "Valve 官方清单中的驱动包文件名校验未通过",
    "The driver filename in the Valve manifest is invalid."
);
text!(
    driver_digest,
    "Valve 官方清单中的 SHA-256 摘要无效",
    "Invalid SHA-256 digest in the Valve manifest."
);
text!(
    driver_consent,
    "请先阅读版权与来源说明并手动确认后再开始下载安装",
    "Read and accept the copyright and source notice before installing."
);
text!(
    driver_platform,
    "仅 Windows 系统支持安装 Steam Streaming Speakers 虚拟声卡驱动",
    "Steam Streaming Speakers can only be installed on Windows."
);
text!(
    driver_detected(device),
    "本机已检测到可用虚拟声卡：{device}",
    "Virtual audio device detected · {device}"
);
text!(
    update_busy,
    "串流进行中，请断开后再检查或安装更新",
    "Disconnect the active stream before updating."
);
text!(
    update_offline,
    "无法连接 GitHub Releases，请检查网络",
    "Could not reach GitHub Releases. Check your network."
);
text!(
    update_bad_url,
    "更新下载地址不在官方发布域名白名单内",
    "Update URL is outside the official GitHub Releases allowlist."
);
text!(
    update_bad_name,
    "安装包文件名校验未通过",
    "Invalid installer package filename."
);
text!(
    update_missing_sha256,
    "未找到该安装包对应的 SHA-256 校验值，已中止安装",
    "Missing official SHA-256 checksum for this package. Update aborted."
);
text!(
    update_sha256_mismatch,
    "安装包 SHA-256 校验未通过，已删除临时文件并中止安装",
    "SHA-256 checksum mismatch. Temporary package deleted and update aborted."
);
text!(
    update_download_failed,
    "下载更新安装包失败",
    "Failed to download the update package."
);
text!(
    update_cancelled,
    "已取消下载更新",
    "Update download cancelled."
);
text!(
    update_launch_failed(e),
    "启动安装程序失败：{e}",
    "Could not launch the installer · {e}"
);
text!(
    update_launched(name),
    "SHA-256 校验通过，已启动安装程序：{name}",
    "SHA-256 verified. Launched installer · {name}"
);
text!(
    driver_stopped(e),
    "后台安装任务异常终止: {e}",
    "Background installation stopped · {e}"
);
text!(
    driver_pending,
    "驱动文件已完成校验与注册，但系统尚未识别到虚拟声卡节点，请重启音频服务或电脑后重试",
    "The driver is registered. Restart the audio service or computer to detect the audio device."
);
text!(
    driver_workdir(e),
    "创建临时工作目录失败: {e}",
    "Could not create a temporary directory · {e}"
);
text!(
    valve_unreachable(e),
    "连接 Valve 官方服务器失败: {e}",
    "Could not connect to Valve · {e}"
);
text!(
    valve_offline,
    "无法从 Valve 官方 CDN 获取客户端驱动清单，请检查网络连接",
    "Could not fetch the driver manifest from Valve. Check your connection."
);
text!(
    driver_write(e),
    "写入临时安装脚本失败: {e}",
    "Could not write the temporary installer · {e}"
);
text!(
    driver_start(e),
    "启动驱动安装流程失败: {e}",
    "Could not start driver installation · {e}"
);
text!(
    driver_ready,
    "已完成微软 WHQL 签名校验并安装 Steam Streaming Speakers 虚拟声卡",
    "Verified the Microsoft WHQL signature and installed Steam Streaming Speakers."
);
text!(
    driver_cancelled,
    "已取消管理员权限确认，未安装虚拟声卡驱动",
    "Administrator approval was cancelled. The audio driver was not installed."
);
text!(
    driver_mismatch,
    "下载文件的 SHA-256 与 Valve 官方清单不一致，已中止安装",
    "The SHA-256 digest does not match the Valve manifest. Installation stopped."
);
text!(
    driver_unsigned,
    "驱动文件的微软 WHQL 数字签名校验未通过，已拒绝安装",
    "Microsoft WHQL signature verification failed. Installation stopped."
);
text!(unknown_error, "未知错误", "Unknown error");
text!(
    driver_incomplete(detail),
    "虚拟声卡安装未完成：{detail}",
    "Virtual audio device installation failed · {detail}"
);
text!(
    desktop_capture,
    "桌面直连 (DXGI / X11 实时采集)",
    "Live desktop (DXGI / X11)"
);
text!(
    start_host,
    "本地被控服务尚未运行，请先启动被控服务",
    "Start the local host service first."
);
text!(
    window_peer(device),
    "VV远程 ({device})",
    "VV Remote ({device})"
);
text!(
    save_failure(e),
    "无法保存控制端设置 {e}",
    "Could not save controller settings · {e}"
);
text!(
    web_proxy_addr,
    "请填写有效的应用代理 IP 地址和端口",
    "Enter a valid IP address and port for the app proxy."
);
text!(
    web_proxy_invalid,
    "应用代理地址格式无效",
    "Invalid app proxy address."
);
text!(
    adapter_gone,
    "原直连网卡不可用，请重新选择",
    "The selected network adapter is unavailable. Choose another."
);
text!(
    proxy_unsupported,
    "此系统不支持单独为 VV远程 关闭代理",
    "This system does not support disabling the proxy for VV Remote alone."
);
text!(
    network_unavailable,
    "网络设置暂不可用",
    "Network settings are unavailable."
);
text!(
    network_location,
    "无法定位网络配置目录",
    "Could not find the network settings folder."
);
text!(
    network_directory(e),
    "无法创建配置目录，{e}",
    "Could not create the settings folder · {e}"
);
text!(
    network_save(e),
    "网络设置未保存，{e}",
    "Could not save network settings · {e}"
);
text!(
    socks_forwarding,
    "SOCKS5 服务器已接受 UDP 转发请求",
    "SOCKS5 accepted UDP forwarding."
);
text!(
    adapter_bound,
    "已成功绑定所选网卡",
    "Connected using the selected adapter."
);
text!(
    default_route,
    "串流使用系统路由",
    "Streaming uses the system route."
);
text!(
    web_proxy_timeout,
    "连接应用代理超时",
    "App proxy connection timed out."
);
text!(
    web_proxy_failed(e),
    "无法连接应用代理，{e}",
    "Could not connect to the app proxy · {e}"
);
text!(
    web_proxy_open,
    "应用代理 TCP 端口可达",
    "The app proxy TCP port is reachable."
);
text!(mesh, "异地组网", "Mesh");
text!(
    missing_device,
    "未找到已配对的设备",
    "Paired device not found."
);
text!(
    apps_timeout,
    "应用列表请求超时",
    "The app list request timed out."
);
text!(
    own_address,
    "无法连接本机自身：目标地址为当前正在使用的电脑。",
    "The target address belongs to this computer."
);
text!(
    enter_pairing_code,
    "该设备尚未完成配对，请先输入配对码后再发起连接。",
    "Enter the pairing code before connecting to this device."
);
text!(
    missing_player,
    "未找到画面渲染组件 vv-stage-worker，请重新安装客户端。",
    "The vv-stage-worker player is missing. Reinstall VV Remote."
);
text!(
    review_network,
    "串流网络设置无效，请在网络设置中重新选择",
    "Check the streaming network settings before trying again."
);
text!(
    start_player,
    "无法启动原生媒体舞台进程 vv-stage-worker",
    "Could not start the vv-stage-worker player."
);
text!(
    key_mismatch,
    "远端主机 Ed25519 公钥指纹失配 (-403)：已阻断疑似中间人连接，请核对被控端指纹或重新配对。",
    "The host Ed25519 fingerprint changed (-403). Connection blocked. Verify the fingerprint or pair again."
);
text!(
    self_connection,
    "无法连接此电脑自身的被控服务（-409）。",
    "Cannot connect to this computer's host service (-409)."
);
text!(
    privacy_unsupported,
    "被控端不支持隐私模式，已停止连接。如允许本地显示画面，请关闭隐私屏和隐私幕布后重试。",
    "This host does not support privacy mode. To allow local display, turn off the privacy screen and curtain and try again."
);
text!(
    closed_by_host,
    "被控端已断开连接。",
    "The host disconnected."
);
text!(
    reconnect_timeout,
    "远端设备长时间无响应，自动重连超时，已断开连接。",
    "The host stopped responding. Reconnection timed out."
);
text!(
    player_exit(final_code),
    "串流舞台异常退出 (代码 {final_code})",
    "The player exited unexpectedly (code {final_code})."
);
text!(open_window, "打开主界面", "Open VV Remote");
text!(tray_check_update, "检查更新", "Check for updates");
text!(
    tray_update_ready(version),
    "发现新版本 v{version}（点击查看）",
    "Update available · v{version}"
);
text!(
    toggle_curtain,
    "开启 / 关闭隐私黑屏",
    "Toggle privacy curtain"
);
text!(
    toggle_input,
    "暂停 / 恢复远程键鼠",
    "Pause or resume remote input"
);
text!(disconnect, "断开当前连接", "Disconnect");
text!(restart, "重启应用", "Restart VV Remote");
text!(quit, "退出 VV远程", "Quit VV Remote");
text!(app_name, "VV远程", "VV Remote");

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_selection_and_system_fallback() {
        assert_eq!(Language::default().resolve(), system_language());
        assert_eq!(Language::Chinese.resolve().tag(), "zh-CN");
        assert_eq!(Language::English.resolve().tag(), "en");
        for language in [Language::System, Language::Chinese, Language::English] {
            let tag = serde_json::to_value(language).unwrap();
            assert_eq!(tag, language.tag());
            assert_eq!(serde_json::from_value::<Language>(tag).unwrap(), language);
        }
        assert!(serde_json::from_str::<Language>("\"other\"").is_err());
    }
    #[test]
    fn values_are_opaque() {
        let device = "工作站 {device} $1";
        assert!(window_peer(device).contains(device));
        let wake = wol_sent("target", 102, "physical");
        assert!(wake.contains("target") && wake.contains("102") && wake.contains("physical"));
    }
}

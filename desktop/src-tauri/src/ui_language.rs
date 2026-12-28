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
    "设备公钥必须为 64 位十六进制字符（留空则使用配对码配对）",
    "The device public key must be 64 hexadecimal characters. Leave it blank to pair with a code."
);
text!(pending_handshake, "待连接检测", "Awaiting connection");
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
text!(
    pair_invalid_uri,
    "配对链接无效，请重新复制或扫描后再试。",
    "This pairing link is invalid. Copy or scan a fresh one and try again."
);
text!(
    pair_invalid_address,
    "远端地址无效，请检查地址和端口后重试。",
    "This address is invalid. Check the host address and port and try again."
);
text!(
    pair_invalid_address_for(endpoint),
    "无法识别远端地址“{endpoint}”，请检查后重试。",
    "Could not recognize the address '{endpoint}'. Check it and try again."
);
text!(
    pair_busy,
    "目标设备正在处理其他配对请求，请稍后再试。",
    "The target computer is busy with another pairing request. Try again in a moment."
);
text!(
    pair_rejected,
    "配对未通过，请确认配对码未过期并在被控端允许配对。",
    "Pairing was declined. Check that the code is current and approved on the host."
);
text!(
    pair_security_failed,
    "无法验证目标设备的身份，已中止配对，请重新获取配对码。",
    "Could not verify the host's identity. Pairing stopped. Generate a new code and try again."
);
text!(
    pair_timeout,
    "配对连接超时，请确认设备在线且网络畅通。",
    "Pairing timed out. Check that the host is online and reachable."
);
text!(
    pair_connect_failed,
    "无法连接到目标设备，请检查网络或防火墙设置后重试。",
    "Could not reach the target computer. Check your network or firewall and try again."
);
text!(
    text_sent(endpoint, bytes),
    "已向 {endpoint} 发送文本（{bytes} 字节）",
    "Sent text to {endpoint} ({bytes} bytes)"
);
text!(
    select_local_file,
    "请选择本地真实文件后再发起传输",
    "Select a local file to send."
);
text!(
    transfer_source_unreadable(source_path),
    "无法读取本地文件“{source_path}”，请检查文件是否存在及读取权限。",
    "Could not read '{source_path}'. Check that it exists and is readable."
);
text!(
    transfer_generic_failed,
    "文件传输失败，请检查网络连接后重试。",
    "File transfer failed. Check your connection and try again."
);
text!(
    ime_send_failed,
    "无法发送文本到远端设备，请确认设备在线后重试。",
    "Could not send text to the remote computer. Check that it is online and try again."
);
text!(
    settings_save_failed,
    "无法保存设置，请稍后重试。",
    "Could not save settings. Please try again."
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
    invalid_remote_folder,
    "请在远端目录中输入单个文件夹名称。",
    "Enter one folder name in a remote directory."
);
text!(
    create_folder_timeout,
    "创建文件夹超时，请刷新目录确认结果。",
    "Creating the folder timed out. Refresh to check the result."
);
text!(
    invalid_download_id,
    "下载任务已存在或无效。",
    "This download already exists or has an invalid ID."
);
text!(
    create_folder_failed,
    "创建失败，请检查目录、名称和文件传输权限。",
    "Could not create the folder. Check the location, name and file transfer permission."
);
text!(
    open_nat,
    "公网直连（无 NAT 限制）",
    "Open internet (direct connection)"
);
text!(
    open_direct,
    "可直接建立公网直连，无需打洞",
    "Direct connection available without NAT traversal"
);
text!(
    cone_nat,
    "标准 NAT（支持点对点直连）",
    "Standard NAT (direct connection supported)"
);
text!(
    cone_direct,
    "支持点对点直连，延迟更低",
    "Direct peer-to-peer connection supported"
);
text!(
    increment_nat(stride),
    "对称 NAT（端口递增，步幅 +{stride}）",
    "Symmetric NAT (predictable port +{stride})"
);
text!(
    increment_hint(stride),
    "尝试按端口规律（+{stride}）建立直连",
    "Trying predictable port traversal (+{stride})"
);
text!(
    decrement_nat(stride),
    "对称 NAT（端口递减，步幅 -{stride}）",
    "Symmetric NAT (predictable port -{stride})"
);
text!(
    decrement_hint(stride),
    "尝试按端口规律（-{stride}）建立直连",
    "Trying predictable port traversal (-{stride})"
);
text!(
    random_nat,
    "严格对称 NAT（端口随机）",
    "Strict symmetric NAT (random ports)"
);
text!(
    random_hint,
    "尝试直连。仅在双方允许时使用自建中转服务器。",
    "Trying a direct connection. A private relay requires approval on both ends."
);
text!(
    stun_timeout,
    "公网探测无响应（离线局域网或 UDP 受限）",
    "Public network check unavailable (offline LAN or UDP blocked)"
);
text!(
    lan_available,
    "局域网内可直连。跨网访问建议启用异地组网。",
    "Local network connections work. Enable Mesh for remote access."
);
text!(
    gateway_endpoint(wan_copy),
    "路由器已自动映射公网地址 {wan_copy}",
    "Router mapped public address {wan_copy}"
);
text!(
    stun_endpoint(observed_wan),
    "检测到公网地址 {observed_wan}（路由器未开启自动端口映射）",
    "Detected public address {observed_wan} (automatic router port mapping inactive)"
);
text!(
    no_mapping,
    "未检测到公网映射（当前仅局域网 / 内网可达）",
    "No public mapping. Only local or private routes are available."
);
text!(
    nat_failed,
    "网络类型检测被中断",
    "Network check interrupted"
);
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
    "目标设备尚未完成配对验证，请先配对。",
    "Pair with this computer to verify its identity first."
);
text!(
    resolve_host_failed(endpoint),
    "无法解析远端地址“{endpoint}”，请检查网络或地址拼写。",
    "Could not resolve '{endpoint}'. Check the address and your network."
);
text!(
    resolve_failure(endpoint, e),
    "无法解析远端地址 '{endpoint}': {e}",
    "Could not resolve '{endpoint}' · {e}"
);
text!(
    connection_timeout,
    "连接远端设备超时。",
    "The connection to the host timed out."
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
    clipboard_failed,
    "无法连接被控端并同步剪贴板，请检查网络后重试。",
    "Could not reach the host to sync the clipboard. Check your connection and try again."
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
    "目标设备尚未配对，请先配对后再传输文件。",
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
    "创建唤醒广播通道失败: {e}",
    "Could not open a network socket for Wake-on-LAN · {e}"
);
text!(
    wol_sent(normalized_mac),
    "已向 {normalized_mac} 发送远程唤醒信号。",
    "Sent a wake signal to {normalized_mac}."
);
text!(
    wol_failed(normalized_mac, e),
    "发送远程唤醒信号失败 ({normalized_mac}): {e}",
    "Could not send a wake signal to {normalized_mac} · {e}"
);
text!(
    this_host(local_host_name),
    "{local_host_name} (本机)",
    "{local_host_name} (local)"
);
text!(
    gateway_wait,
    "正在等待路由器自动端口映射（点对点直连已就绪）",
    "Waiting for automatic router port mapping. Direct connections are ready."
);
text!(
    pcp_mapping(mapped_wan_endpoint),
    "路由器已映射公网地址 {mapped_wan_endpoint}（已排除运营商内网地址）",
    "Router mapped public address {mapped_wan_endpoint} (carrier-grade NAT excluded)"
);
text!(
    restricted_nat,
    "受限锥形 NAT（支持点对点直连）",
    "Address-restricted NAT (direct connection supported)"
);
text!(
    authenticated_probes,
    "已启用身份验证的直连探测",
    "Authenticated direct connection checks enabled"
);
text!(host_service, "VV远程 被控服务", "VV Remote Host Service");
text!(
    valve_missing,
    "Valve 官方驱动清单缺少 Windows 驱动条目，请稍后重试。",
    "The Valve driver manifest is missing the Windows driver package."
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
    "已完成微软数字签名校验并安装 Steam Streaming Speakers 虚拟声卡。",
    "Verified the Microsoft driver signature and installed Steam Streaming Speakers."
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
    "驱动文件的微软数字签名校验未通过，已拒绝安装。",
    "Microsoft driver signature verification failed. Installation stopped."
);
text!(unknown_error, "未知错误", "Unknown error");
text!(
    driver_incomplete(detail),
    "虚拟声卡安装未完成：{detail}",
    "Virtual audio device installation failed · {detail}"
);
text!(desktop_capture, "完整桌面（实时画面）", "Live desktop");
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
    "未找到串流播放组件，请重新安装 VV远程。",
    "The streaming player component is missing. Reinstall VV Remote."
);
text!(
    review_network,
    "串流网络设置无效，请在网络设置中重新选择",
    "Check the streaming network settings before trying again."
);
text!(
    start_player,
    "无法启动串流播放组件，请重试或重新安装 VV远程。",
    "Could not start the streaming player. Try again or reinstall VV Remote."
);
text!(
    key_mismatch,
    "远端设备的身份验证信息已变更：为保护安全已阻止连接，请核对设备或重新配对。",
    "The host's security identity changed. Connection blocked for your safety. Verify the host or pair again."
);
text!(
    self_connection,
    "无法连接当前电脑自身。",
    "Cannot connect to this computer itself."
);
text!(
    privacy_unsupported,
    "被控端不支持隐私模式，已停止连接。如允许本地显示画面，请关闭隐私屏和隐私幕布后重试。",
    "This host does not support privacy mode. To allow local display, turn off the privacy screen and curtain and try again."
);
text!(
    app_unavailable,
    "被控端无法启动该应用。请检查应用配置，或选择进入桌面。",
    "The host could not launch this app. Check its settings or open the desktop."
);
text!(
    display_unavailable,
    "被控端无法切换到所选分辨率。请选择其他分辨率，或保持实体屏不变。",
    "The host could not switch to this resolution. Choose another resolution or keep the physical display unchanged."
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
    player_exit,
    "远程连接意外中断，请确认对方电脑在线且服务正常运行后重试。",
    "The remote session ended unexpectedly. Check that the host is online and try again."
);
text!(
    p2p_direct_only_failed,
    "无法建立直连 P2P 通道：当前网络节点仅允许直连（已禁用中转）。请检查双端防火墙或 NAT 设置，或添加允许中转的自建节点。",
    "Direct P2P connection failed while relay is disabled on this network node. Check firewall or NAT settings, or add a self-hosted node with relay enabled."
);
text!(
    p2p_udp_blocked,
    "未能获取公网 UDP 映射。请检查网络是否拦截出站 UDP，或切换至支持 TCP/WSS 的自建节点。",
    "No public UDP mapping was obtained. Check outbound UDP firewall rules or switch to a self-hosted TCP/WSS node."
);
text!(
    p2p_nat_traversal_failed,
    "P2P NAT 穿透失败。请在网络诊断中查看 NAT 类型，或启用允许中转的自建节点。",
    "P2P NAT traversal failed. Check your NAT type in Network diagnostics or enable a self-hosted node with relay."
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
text!(
    bootstrap_fleet_degraded(err),
    "设备列表加载受限，已以空列表启动: {err}",
    "Device list unavailable during startup · {err}"
);
text!(
    bootstrap_autostart_degraded(err),
    "开机自启动状态检查失败，已跳过此项: {err}",
    "Launch-at-login check unavailable during startup · {err}"
);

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
        let wake = wol_sent("AA:BB:CC:11:22:33");
        assert!(wake.contains("AA:BB:CC:11:22:33"));
    }

    #[test]
    fn user_copy_omits_protocol_and_binary_jargon() {
        let forbidden = [
            "Tier-1",
            "Tier-2",
            "Tier-3",
            "Tier-4",
            "Tier-5",
            "Tier-6",
            "Endpoint-Independent Cone",
            "Address-Restricted Cone",
            "VP01",
            "PCPv2",
            "100.64.0.0/10",
            "Ed25519",
            "(-403)",
            "vv-stage-worker",
            "DXGI / X11",
            "bins_win32",
            "WHQL",
        ];
        for lang in [Language::English, Language::Chinese] {
            set_language(lang);
            let samples = [
                public_key().to_string(),
                open_nat().to_string(),
                open_direct().to_string(),
                cone_nat().to_string(),
                cone_direct().to_string(),
                increment_nat(2),
                increment_hint(2),
                decrement_nat(2),
                decrement_hint(2),
                random_nat().to_string(),
                random_hint().to_string(),
                stun_timeout().to_string(),
                lan_available().to_string(),
                gateway_endpoint("1.2.3.4:47999"),
                stun_endpoint("1.2.3.4:47999"),
                untrusted().to_string(),
                pair_first().to_string(),
                wol_sent("AA:BB:CC:11:22:33"),
                gateway_wait().to_string(),
                pcp_mapping("1.2.3.4:47999"),
                restricted_nat().to_string(),
                authenticated_probes().to_string(),
                valve_missing().to_string(),
                driver_ready().to_string(),
                driver_unsigned().to_string(),
                desktop_capture().to_string(),
                missing_player().to_string(),
                start_player().to_string(),
                key_mismatch().to_string(),
                self_connection().to_string(),
            ];
            for sample in samples {
                for term in forbidden {
                    assert!(
                        !sample.contains(term),
                        "forbidden jargon '{term}' found in {lang:?} copy: {sample}"
                    );
                }
            }
        }
    }
}

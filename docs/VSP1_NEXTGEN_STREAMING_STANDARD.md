# VSP/1 v1.2 串流协议

VSP/1 在同一 UDP 端口上传送控制消息、音视频、输入和桌面更新。本文说明 VV远程各端的通信格式与协商规则。处理时限、显示质量与测量方法见[媒体性能与验收](STREAMING_PERFORMANCE.md)。

[架构](#overview) · [网络与穿透](#network) · [配对与切换](#session) · [媒体与输入](#media) · [报文与 ABI](#wire)

<a name="overview"></a>

## 1. 架构与实现位置

| 模块 | 实现文件 | 约定 | 验证指标 |
| :--- | :--- | :--- | :--- |
| 五域网络抽象与跨语言 ABI | `net_policy.rs` + `net_traversal_policy.rs` / `vsp_network_policy.h` + `vibe_quic_ffi.h` / `VibeNetworkPolicy.java` + `VibeProtocolConstants.java` + `StreamPrefContract.java` | 五域正交策略（MTU、路径迁移、模 `253` 纪元环、合成地址/Fake-IP 防火墙、NAT 穿透与租期钳位）统一维护。<br>合成 IPv4 总线置于 `198.19.254.0/24` 避开 Clash 默认 `198.18.0.1/16` | 按 §5 核对常量与结构布局，C 接口以当前头文件和 Rust 导出为准，JNI 描述符由 `easytier-android-jni` 测试逐项校验 |
| 物理 `47999/udp` 二路分流与直连优先竞速 | `stun_mux.rs` + `phys_net.rs` + `phys_dns.rs` + `nat_classify.rs` + `portmap_gateway.rs` + `nat_punch.rs` / `upnp.cpp` / `VibeDirectRaceCoordinator.java` + `VibePhysicalNicStunProber.java` | 物理 OS 套接字仅分流 `STUN/VP01` 与 `QUIC`（Route A+ `"VS\x01"` 严格隔离于进程内内存队列）。<br>**严禁 `0 ms` 中继秒开**。<br>裸 STUN 零响应（`0.0x`），稳态 `VP01` 以非公开 `pair_punch_secret` 鉴权并满足 `<= 1.00x` 零放大 | Linux/Android 双栈统一网络序 `if_index.to_be()`。<br>物理裸 UDP/53 仅查国内递归 + `TCP/853` DoT。<br>`6` 档 NAT 步幅分类完整闭合 |
| `376 B` 反放大探针、`256` 槽纪元防护与亚 RTT 解钳 | `transport_ula.rs` + `transport.rs` + `server.rs` + `client_handover.rs` + `peer_pipe_config.rs` / `pipe_spec_compiler.cpp` / `EasyTierTomlBuilder.java` | **`376 B`** `0x09` 探针封装纯 QUIC 最小包长 `403..408 B`（`3 × 403 = 1209 ≥ 1200 B`）。<br>入口直接拦截 `{0, 254, 255}` 哨兵。<br>QUIC Long Header 豁免防重连锁死。<br>被动流 `<= 1 RTT` 解钳 | 三仓 `8` 协议引导 URI AST 编译器 100% 同构。<br>伪造随机 `PeerId` 洪泛下未命中严格只读，合法连接 **0% 丢包** |
| 双轨视频、局部更新与拥塞控制 | `dgram_video.rs` + `packetizer.rs` + `rs_fec.rs` + `tw_arrival_tracker.rs` + `gcc.rs` + `congestion.rs` / `cbs_sps_policy.h` / `H264SpsBitstreamPatcher.java` | Track A（`VVF1` `24 B` 单向流）+ Track B（`0x01` `24 B` `1 <= k <= 64` RS-FEC）。<br>`0x01/0x02` 在 `quinn` 入队点原子赋 `tw_seq` 并由 `O(1)` `u128` 位图统一追踪。<br>按延迟梯度、丢包和 QUIC 拥塞事件减速。<br>三编码器零重排 | `1,000 µs` 240/360Hz 帧预算地板。<br>消除 `0x02` `200 pps` 音频引发的伪丢包与 `33..66 ms` DPB 重排积压 |
| 全量扫描码、`47` 抽头 FIR 语音与 Windows 内核安全 | `dgram_input.rs` + `audio_duplex.rs` / `win32_process_hardening.h` + `win32_privacy_curtain.h` + `service_startup_watchdog.h` + `vsp_virtual_display_lifecycle.h` / `VibeDuplexMicController.java` + `QuickSidebarDrawer.java` | `0x8300` 键边沿掩码（`0x0213` Pause、`0x00A1` 右 Shift）。<br>**`47` 抽头**（`46` 阶）`-57.44 dB` FIR + `0x10` `"VM"`。<br>`O:SY` + `OWNER_RIGHTS (S-1-3-4)` 压制隐式 `WRITE_DAC` 并剥夺 `PROCESS_VM_READ`。<br>`Build >= 19041` 四路防窥幕布 | 短 PIN 单次销毁与高熵长令牌防旁路作废分治。<br>`SudoVDA` 单活跃席位抢占。<br>回滚同步删 `.prev.manifest` 单次熔断。<br>全栈单文件严格 **`< 1,000` 行** |

<a name="network"></a>

## 2. 网络与 NAT 穿透

### 2.1 网络策略与引导地址

1. **`VspMtuPolicy`（路径 MTU、条带预算与无污染 DPLPMTUD）**：
   - 内层 QUIC 最小安全净荷 `QUIC_MIN_SAFE_MTU = 1,200 B`，RFC 8899 DPLPMTUD 探测上界 `QUIC_MAX_DPLPMTUD_UPPER_BOUND = 1,452 B`，双端固定连接标识符 `VSP_QUIC_CID_LEN = 8 B`。
   - 保守基础 Datagram 载荷上限 `CONSERVATIVE_BASE_MAX_DGRAM_BYTES = 1,144 B`；Track B 视频分片安全条带上限 `SAFE_DGRAM_STRIPE_CAP = 1,120 B`（`1,120 B` 条带 + `24 B` `VideoShardHeader` = `1,144 B` Datagram，加 `10..13 B` 1-RTT Short Header + `1..3 B` `0x30/0x31` 帧头 + `16 B` AEAD Tag 后单包 UDP 净荷恒 `<= 1,176 B`，为同包捆绑 ACK 预留 `>= 24 B` 裕量）；DPLPMTUD 验证 `1,452 B` 通过后条带上限动态扩展至 `MAX_DPLPMTUD_DGRAM_STRIPE_CAP = 1,384 B`（最小下限 `MIN_DGRAM_STRIPE_CAP = 512 B`）。
   - **Linux / Android `IP_PMTUDISC_PROBE` 防内核路由缓存污染**：外层物理 UDP 套接字在 Linux / Android 上优先设置 **`IP_PMTUDISC_PROBE (3)`** 与 **`IPV6_PMTUDISC_PROBE (3)`**（仅在旧内核不支持 `PROBE` 时回退 `DO (2)`），Windows 设 `IP_DONTFRAGMENT` / `IPV6_DONTFRAG`，macOS/iOS 设 `IP_DONTFRAG` / `IPV6_DONTFRAG`。使用 `PROBE` 可在强制硬件置位 `DF = 1` 的同时忽略内核 PMTU 缓存校验，确保单枚 `1,452 B` DPLPMTUD 探测包触发的 ICMP PTB 或本地 `EMSGSIZE` 由 `quinn` 用户态 DPLPMTUD 独立吸收，绝不污染宿主内核路由缓存而阻塞后续常规 `1,200 B` 媒体包。
2. **`VspMigrationPolicy`（`376 B` 反放大探针精确下界算式）**：
   - 未验证新路径瞬态发送码率硬钳位 `MIGRATION_UNVERIFIED_CLAMP_KBPS = 18,000 kbps`，路径信用阈值 `MIGRATION_VERIFIED_CREDIT_BYTES = 2,200 B`。
   - **RFC 9000 §8.1 反放大数学闭合**：`quinn-proto` 在 RFC 9221 `DATAGRAM` 位于 QUIC 包尾时默认发出无长度字段的 **`0x30` 帧**（仅 `1 B` 帧头），且新路径初期包号可压缩为 `1 B`（`1 B` flags + `8 B` DCID + `1 B` PN = `10 B` Short Header）。因此 `DGRAM_PATH_MIGRATION_PROBE (0x09)` 固定净荷定为 **`WEAK_NET_MIGRATION_PROBE_BYTES = 376 B`**（`8` 字节对齐，`MIN_QUIC_1RTT_PROBE_OVERHEAD_BYTES = 27 B` 编译期 `static_assert` 锁定）：封装 `10..13 B` Short Header（`1..4 B` PN）+ `1..3 B` `0x30/0x31` 帧头 + `16 B` AEAD Tag 后，纯 QUIC 外层 UDP 净荷严格落在 **`403..408 B`**，最极端单包下界满足 `3 × 403 = 1209 B ≥ 1200 B`，使服务端收到单枚探针后即可合法发出 `1,200 B` `PATH_CHALLENGE` PMTU 验证包。
3. **`VspEpochRingPolicy`（无分支哨兵拦截与模 `253` 纪元环）**：
   - 合法数据面线上路径纪元域严格为 **`1..=253`**（无分支判别式 `ep.wrapping_sub(1) < 253`）；**`0`（未初始化）、`254`（链路心跳保活）、`255`（保留控制哨兵）严禁折叠映射为 `1/2/3`**。
   - 入站拆包（`decode_tunnel_wire_prefix` 与 `AtomicPeerEpochFilter::accept_inbound`）遇到 `ep in {0, 254, 255}` 必须在入口直接按控制哨兵分流或丢弃，绝不混入数据纪元水线；发送端切网递增严格执行 **`next_tunnel_epoch(cur) = (cur % 253) + 1`**（即 `253 -> 1`，绝不跳过纪元 `1`）。
   - 纪元新旧判定采用模 `253` 半环无符号距离：记 `a = cand - 1, b = cur - 1 ∈ [0, 252]`，`Δ_ep(cand, cur) = (a + 253 - b) mod 253`；当 `1 ≤ Δ_ep ≤ 126` 时判定为前向新纪元，`Δ_ep = 0` 为当前活跃纪元，`Δ_ep > 126` 为过期滞后旧包。
4. **`VspSyntheticFirewallPolicy`（`198.19.254.0/24` 上半区合成总线与零包防火墙）**：
   - 物理 OS 套接字双向拦截 VSP 合成 IPv6 ULA **`fd56:5350:0100::/48`** 与进程内合成 IPv4 测试总线 **`198.19.254.0/24`**（`0xC613_FE00/24`），保证 `0 B` 合成地址泄漏至宿主内核路由表。
   - **避让 Clash 默认 Fake-IP 池**：将合成 IPv4 总线置于 RFC 2544 `198.18.0.0/15` 的上半 `/16` 末尾 `198.19.254.0/24`，避免与 Clash / Mihomo / Stash 默认分配的 `198.18.0.1/16`（含 `198.18.254.x` 高活跃域名段）重叠；除 `198.19.254.0/24` 外的整个 `198.18.0.0/15`（含 `::ffff:198.18.0.0/111` 与 `64:ff9b::198.18.0.0/111`）完整保留为 Fake-IP TUN 兼容识别域。
   - 物理 STUN 探测器在发包前与 DNS 解析后统一执行零包防火墙校验：拒绝 `:0` 端口、未指定地址（`0.0.0.0/8`、`::`）、回环（非本机测试态）、链路本地（`169.254.0.0/16`、`fe80::/10`）、组播/广播（`>= 224.0.0.0`、`ff00::/8`）、文档示例段（`192.0.2.0/24`、`198.51.100.0/24`、`203.0.113.0/24`、`2001:db8::/32`）、合成网段及 `198.18.0.0/15` Fake-IP。
5. **`VspTraversalPolicy` 与三仓同构引导 URI AST 编译器**：
   - STUN 探测超时统一钳位于 **`[25, 5000] ms`**，网关端口映射租期钳位于 **`[120, 86400] s`**（默认 `3,600 s`），虚拟/VPN 接口名前缀黑名单统一覆盖 `15` 类前缀（`tun`, `tap`, `utun`, `ppp`, `wg`, `tailscale`, `zt`, `easytier`, `clash`, `mihomo`, `sing`, `meta`, `veth`, `docker`, `virbr`）。
   - `peer_pipe_config.rs`、`pipe_spec_compiler.cpp` 与 `EasyTierTomlBuilder.java` 共享完全同构的 `8` 协议（`udp / tcp / ws / wss / http / https / txt / srv`）URI AST 规范化器：拒绝控制字符、空标签双点、WHATWG 八进制/十六进制/整数 IPv4 别名、非 IPv6 `%zone`、`txt/srv` 端口或路径及未括号化 `http(s)/ws(s)` IPv6；剥离回环/未指定/链路本地/组播/合成网段（`198.19.254.0/24`、`fd56:5350:0100::/48`）及本机自身接口端点，保留 `198.18.254.1` 等 Clash Fake-IP 引导地址，并按小写主机、RFC 4291 压缩 IPv6、去前导零十进制端口重建唯一规范化 URI。

### 2.2 单端口分流、网卡绑定与 DNS

#### 物理套接字二路分流与进程内 Route A+ 裸帧严格物理隔离（消除 `0x56` 1-RTT 碰撞）

   - 由于 `0x56`（`'V'`）落在 RFC 9000 / RFC 9443 QUIC 1-RTT Short Header 首字节法定区间 `0x40..=0x7F` 内，若在物理 OS `47999/udp` 套接字上匹配 `[0x56, 0x53, 0x01, ep]`，当随机 `8 B` DCID 前两字节碰巧为 `[0x53, 0x01]`（`1/65,536`）时，Header Protection 会导致该连接约 `1/32`（`3.125%`）的合法 1-RTT 包首字节呈现 `0x56` 而遭误剥头丢弃。
   - **硬性隔离契约**：物理 OS `47999/udp` 套接字（`stun_mux.rs` / `transport_os_bundle.rs`） **仅执行二路正交分流**——（a）首字节 `0x00..=0x03` 且偏移 `[4..8] == 0x2112A442`（且 `msg_len` 4 字节对齐）进入 RFC 5389 `VP01` 处理器；（b）首字节 `0x40..=0xFF` 100% 原样直通 `quinn` 状态机，**物理套接字严禁匹配或剥离 `"VS\x01"`**。
   - **进程内 Route A+ 裸帧专属内存通道**：`[0x56, 0x53, 0x01, wire_path_epoch (1..=253)]` 4 字节前缀仅存在于 EasyTier `PeerManager` 进程内虚拟链路载荷（`PacketType::Data` + `NOT_SEND_TO_TUN`）中，由 `VirtualOverlayQuicSocket` 在独立内存 `mpsc` 队列入口完成哨兵校验、剥头并映射为合成源地址 `fd56:5350:0100:<epoch_be16>:<peer_hi16>:<peer_lo16>:0000:0001` 后注入 `transport_os_bundle`，与物理 UDP 字节流零交叉。
   - **`EPOLLET` 纯 STUN 批次防饥饿循环**：单次 `poll_recv` 若收到的物理 UDP 包全被 STUN 消费或丢弃（交付 `quinn` 的 QUIC 包数为 `0`），必须在同一轮询周期内继续循环 `inner.poll_recv` 直至读到 QUIC 包或底层返回 `Poll::Pending (WouldBlock)` 重新挂载 Reactor `Waker`。

#### 跨平台非特权物理网卡绑定字节序权威矩阵（`phys_net.rs`）

| 操作系统内核 | IPv4 套接字选项（`IPPROTO_IP = 0`） | IPv6 套接字选项（`IPPROTO_IPV6 = 41`） | 内核源码依据与补充契约 |
| :--- | :--- | :--- | :--- |
| **Linux / Android** | `IP_UNICAST_IF (50)`：**`i32` 网络字节序 `if_index.to_be()`** | `IPV6_UNICAST_IF (76)`：**`i32` 网络字节序 `if_index.to_be()`** | Linux `net/ipv4/ip_sockglue.c` 与 `net/ipv6/ipv6_sockglue.c` 统一执行 `ntohl()`；小端机向 `76` 传主机序 `1` 必报 `EADDRNOTAVAIL (Errno 99)`。优先尝试 `SO_BINDTODEVICE (25)`，`EPERM` 无损回退 `UNICAST_IF`；Android 活跃第三方 VPN 时走 `NET_CAPABILITY_NOT_VPN` `Network.bindSocket()` `fwmark` |
| **Windows (Winsock2)** | `IP_UNICAST_IF (31)`：**`u32` 网络字节序 `if_index.to_be()`** | `IPV6_UNICAST_IF (31)`：**`u32` 主机字节序 `if_index`** | MS-WS2 历史双栈非对称定义；所有物理 UDP 套接字同步设置 `SIO_UDP_CONNRESET = FALSE` 屏蔽 ICMP `10054` 假死 |
| **macOS / iOS (XNU)** | `IP_BOUND_IF (25)`：**`u32` 主机字节序 `if_index`** | `IPV6_BOUND_IF (125)`：**`u32` 主机字节序 `if_index`** | BSD XNU `inp_bindif` 直接读取主机序 `uint32_t` 接口索引 |

#### 大陆网络反抢答物理 DNS 与加密 DoT 双轨解析（`phys_dns.rs`）

   - 当系统 DNS 返回 `198.18.0.0/15` Fake-IP 时，若在绕开 TUN 的大陆物理网口向海外 `1.1.1.1:53` / `8.8.8.8:53` 直发裸 UDP/53 查询跨境域名，旁路抢答注入的虚假公网单播 IP 会在 `2..5 ms` 内抢先到达（早于国内递归的 `15..30 ms`）并绕过单播合法性过滤。
   - **双轨防污染契约**：（a）物理网卡裸 UDP/53 **仅查询国内公共递归 DNS**（`223.5.5.5:53` `t = 0 ms`、`119.29.29.29:53` `t = +18 ms` 单套接字 Happy-Eyeballs 交错复用），彻底移除裸 UDP `1.1.1.1 / 8.8.8.8`；每个上游分配独立 `ring::rand::SystemRandom` CSPRNG `16-bit tx_id`，严格校验响应源 `IP:port`、`QR == 1`、`OPCODE == 0`、`TC == 0`、`RCODE == 0`、`QDCOUNT == 1` 以及大小写无关的 **`QNAME + QTYPE + QCLASS(IN)` 完整 Question 区回显**，并对返回的全部 `A/AAAA` 记录执行 `is_forbidden_physical_stun_ip` 清洗；（b）裸 UDP/53 超时或全被拦截时，自动升级至预先绑定 `physical_if_index`（`connect()` 前完成网卡绑定）的 **RFC 7858 DNS-over-TLS**（`TCP/853`，`rustls` TLS 1.3 WebPKI/系统根证书校验，`223.5.5.5:853` `dns.alidns.com` 与 `1.12.12.12:853` `dot.pub` 单连接流水线并发 `A + AAAA`）。

### 2.3 探测、NAT 分类与路径选择

#### `0-RTT` 预握手 `VP01` 非公开配对密钥 KDF 与严格 `<= 1.00x` 零反射放大门控（`stun_mux.rs` + `crypto_pair.rs`）

   - **静默丢弃裸 STUN（`0.0x` 放大、零公网指纹）**：服务端 `47999/udp` `try_handle_inbound_stun_packet` 收到任何未携带合法 `0x8056 ("VP01")` 属性的裸 `20 B` RFC 5389 STUN Binding Request 时，一律静默丢弃（返回 `Some(None)`，`0 B` 回复），既彻底消除 `20 B -> 44..56 B`（`2.2x..2.8x`）反射放大向量，又使 `47999/udp` 对全网 Shodan/Masscan STUN 扫描完全隐身。
   - **稳态配对对称密钥 `pair_punch_secret` 阻断 `PK_host` 证书采集污染**：由于主动探测者向 `47999/udp` 发送单包 QUIC `Initial` 即可从 TLS 1.3 `ServerHello / Certificate` 中提取宿主机公开 Ed25519 公钥 `PK_host`，若稳态直接以 `PK_host` 作为 `VP01` HMAC 密钥，攻击者即可离线计算合法令牌探测在线状态并污染宿主机 `PRFLX` 候选表。因此 VSP/1 v1.2 采用**双态分级密钥派生契约**：
     - **稳态非公开 `32 B` `pair_punch_secret`**

       在线 `vibe-pair/1` CPace 配对完成时，双端从 TLS 1.3 RFC 5705 `EXPORTER-vibe-pair-v1` 导出密钥材料同步持久化。

       ```math
       \text{pair\_punch\_secret}_{\text{ekm}} = \text{HMAC-SHA256}(\text{key} = \text{ekm},\ \text{msg} = \texttt{"VSP1-PAIR-PUNCH-SECRET-v1"})
       ```

       针对离线预授权 `vibe-ed25519` 公钥对，双端通过各自 Ed25519 私钥种子转换的 Curve25519 标量 `a_local` 与对端公钥点 `A_peer` 执行余因子清除静态 ECDH（拒绝小阶挠点与全零共享点），派生。

       ```math
       \text{pair\_punch\_secret}_{\text{dh}} = \text{SHA-256}(\texttt{"VSP1-VP01-STATIC-DH-v1"} \parallel \text{compress}([8 \cdot a_{\text{local}}] \cdot A_{\text{peer}}) \parallel \min(\text{PK}_C, \text{PK}_H) \parallel \max(\text{PK}_C, \text{PK}_H))
       ```

     - **配对窗口期与时间槽令牌算式**：记 `300 s` Unix 时间槽 `slot = ⌊t_unix / 300⌋`，工作密钥 `K_32` 在稳态取 `pair_punch_secret`；**唯有当宿主机尚未绑定任何已配对设备或管理员显式开启未过期的配对窗口（`active_pin` 激活期）时**，`PrflxProbeFilter` 才临时接纳 `K_32 = PK_host`（供 `vsp://pair?...&fp=<64-hex>` 首次扫码穿透），配对窗口关闭后所有仅持 `PK_host` 的伪造 `VP01` 探针一律 `0 B` 静默丢弃。

       ```math
       \text{raw}_{64} = \text{trunc}_{64,\text{be}}\!\left(\text{HMAC-SHA256}\!\left(\text{key} = K_{32},\ \text{msg} = \texttt{"VSP1-VP01-PRFLX-TOKEN-v1"} \parallel \text{be64}(\text{slot})\right)\right)
       ```

       ```math
       \text{token} = \begin{cases} 1 & \text{raw}_{64} = 0 \\ \text{raw}_{64} & \text{raw}_{64} \neq 0 \end{cases}
       ```

       服务端同时接纳已登录会话随机令牌与 `slot in {cur - 1, cur, cur + 1}`（`±300 s` 时钟容差）的 `pair_punch_secret` 派生令牌。
   - **`76 B` 请求与 `64 B / 72+4 B` 响应逐字节精确零放大账本（`resp_len <= req_len`）**：客户端与探测器统一发送固定 **`76 B`** `encode_vsp_zero_amp_stun_request_stack` 请求（`20 B` STUN 头 + `20 B` `0x8056 VP01` + `28 B` `0x8022 SOFTWARE` `"VSP/1.2-ZEROAMP-PRFLX-V1"` + `8 B` `0x8028` CRC-32 `FINGERPRINT`；`0x8056` 与 `0x8022` 均为 RFC 5389 Comprehension-Optional 属性，对标准公共 STUN 服务器 100% 兼容）。服务端 `encode_stun_binding_response_stack` 固定写入 `20 B` STUN 头 + `XOR-MAPPED-ADDRESS`（IPv4 `12 B` / IPv6 `24 B`）+ **`4 B` 空长 `0x8022 SOFTWARE (len = 0)` 属性头** + `20 B` `0x8056 VP01` 回显 + `8 B` `0x8028 FINGERPRINT`，响应精确总长在 **IPv4 下恒为 `64 B`**（`20 + 12 + 4 + 20 + 8 = 64 B`）、**IPv6 下恒为 `76 B`**（`20 + 24 + 4 + 20 + 8 = 76 B`；无 `VP01` 回显时为 `44 B / 56 B`），出口同步执行 **`if resp_len > pkt.len() { drop }` 硬门控** 与 `256` 桶源 IP 限速，数学保证放大倍率恒 **`<= 1.00x`**。

#### 完整 6 档容损 NAT 步幅分类器（`nat_classify.rs::NatMappingBehavior`）与分支策略

| 序号 | `NatMappingBehavior` | 判定条件（`δ = Δp / Δi`） | 选路策略 |
| :---: | :--- | :--- | :--- |
| 1 | `OpenInternet` | 2 样点同外部 `(ip, port)` 短路，且 `local_addr == mapped_addr` 为全局公网单播 IP | `0 ms` Tier 0 直接向公网物理套接字发起 QUIC 握手，跳过打洞波次 |
| 2 | `EndpointIndependentCone` | 2 个不同 STUN 目标返回完全一致的外部 `(ip, port)`（立即跳过第 3 样点 `65 ms` 等待） | 直接对准反射端口发送 `VP01` 双向开洞帧，单端口精确建连 |
| 3 | `SymmetricLinearInc { stride }` | 归一化有符号步幅恒正且 `1 ≤ δ ≤ 64`（无符号幅值 `stride` `∈ [1, 64]`，允许相邻样点 `±1` 抖动） | 围绕 `last_port + k * stride`（`k ∈ [1, 8]`）叠加 `[0, -1, +1]` 邻域微抖动优先精确狙击 |
| 4 | `SymmetricLinearDec { stride }` | 归一化有符号步幅恒负且 `-64 ≤ δ ≤ -1`（无符号幅值 `stride` `= -δ ∈ [1, 64]`，允许相邻样点 `±1` 抖动） | 围绕 `last_port - k * stride`（`k ∈ [1, 8]`，等价于有符号负步幅累加）叠加 `[0, +1, -1]` 邻域反向递减精确狙击 |
| 5 | `SymmetricRandom` | 多样点端口跳变超出线性有界步幅或多出口 CGNAT IP 漂移 | 启动单轮上限 `<= 96` 枚 `VP01` 的生日悖论波次：**`70%` 预算投向 `[32768, 65535]` Linux/Android 临时端口带** + `30%` `[1024, 32767]` 全域采样 |
| 6 | `UdpBlocked` | 在本轮预算内未收到 STUN 回复 | 仍可验证已知直连候选。查询超时不能证明运营商封锁了 UDP。 |

#### 直连竞速与单次会话中继授权

   - 已有稳定的组网直连时保留现有路径。仍在中继时，先在当前网络复核最近的直连地址。需要新映射时，控制端用同一 IPv4 端口并行查询最多两个 STUN 服务，按发送次序解释回包。
   - IPv4 与 IPv6 候选并行，单个地址族按 25 ms 步长错开发送。只考虑经过筛选的直连地址，总数最多 8 个。首个通过来源地址、端口、事务 ID 和会话令牌验证的响应获胜，取消未发出的探测。失败时保留 IPv4 套接字供后续协商使用。
   - 仅当全部 `cost < 2` 直连/P2P 路径不可达时才检查 `RelayCircuitBreaker`：默认熔断拒载并下发 `NOTICE_RELAY_CIRCUIT_TRIPPED (3)`；仅在用户显式授予**单次会话级许可**后放行中继并钳制于 `relay_max_bitrate_kbps`，会话结束即自动清零。

<a name="session"></a>

## 3. 配对、会话与路径切换

### 3.1 身份验证与配对

桌面被控服务通过 `vibe_server_start_desktop_managed` 预留端口，先核对主机身份，恢复已保存的逐设备权限，再通过 `vibe_server_set_desktop_media_capabilities` 首次发布可用目录。发布前不接受会话。恢复失败时关闭未就绪的实例，禁止以空授权表对外服务。原有独立调用方仍可继续使用即时启动接口。

配对验证通过后，`vibe_server_pump_enrollment` 由被控服务的控制线程调用。保存回调只在本次调用内借用，参数为上下文、控制端公钥、请求权限和配对操作编号。原子保存成功后回调返回非零权限子集，服务再发布授权并发送配对成功响应。错误、过期请求和已撤销的请求不能生成新授权。此过程不改变配对线格式。

控制端收到明确的身份拒绝时应停用对应凭据，不再尝试使用旧凭据。暂时停用、重启、发现记录去重均不清除单设备偏好。重新配对同一身份后沿用其偏好，用户明确删除设备或解除配对时才删除。工作台的 `clients_ready` 表示授权列表与服务状态均来自本轮成功的本地查询。

1. `vibe-pair/1` 与 `vibe-stream/1` 强制禁用 `0-RTT`（`max_early_data_size = 0`），双端采用 `0600` 权限 RFC 8410 Ed25519 身份证书执行双向 mTLS；默认权限掩码为 `PERM_ALL_DEFAULT = 0xBF`，旧权限位 `0x40` 保留且不授予任何权限。配对协议采用绑定 RFC 5705 `EXPORTER-vibe-pair-v1` 的 Ristretto255 平衡 PAKE（`CpacePakeState`），并对**短 PIN 与高熵长配对令牌实施分级销毁契约**（`server_pair.rs`）：
   - **低熵人工短 PIN（`< 32` 字符；非局域网 WAN 默认硬拒 `< 16` 字符短 PIN）**：首次 `PairConfirm (0x03)` 校验**无论成功或失败均立即原子销毁 `active_pin`**（彻底封死低熵 PIN 在线字典猜测），且客户端在未钉死/配对失败后立即擦除内存 PIN 并严禁后台自动重连重试；
   - **高熵跨网配对长令牌（`>= 32` 字符，如 `vsp://pair` `128-bit` hex 随机令牌；WAN 准入门槛 `>= 16` 字符）**：绑定 **`300 s`（`5 min`）TTL 有效期 + `pairing_in_flight` 并发互斥锁 + 失败校验 `200 ms` 冷却限速**，仅在**真实客户端成功完成 `PairConfirm` 验证或 TTL 到期时销毁**，彻底杜绝旁路扫描器发送单包伪造 `PairConfirm` 恶意作废合法跨网配对链接。
2. 已钉死公钥失配或返回 `401/403` 时立即以 `CONNECT_ERR_SECURITY_PIN_REJECTED = -403` 终止，严禁回退传统未钉死通道；若客户端与宿主机 `32 B` Ed25519 公钥一致或命中 `host_uuid / loopback-self`，立即返回 `CONNECT_ERR_SELF_LOOPBACK = -409`（QUIC close `409`）阻断镜面递归自串流与本地防窥自锁死。

   客户端收到已配对主机的明确授权拒绝后，暂停使用该身份，返回未配对设备卡片并提示重新配对。取消提示保留停用状态。连接超时、自连接或主机主动断开不改变授权。

### 组网入口与连接权限

本机保存的自建服务器包含标识、名称、地址、启用状态和中转偏好。传给原生层的 `bootstrap_peers` 仅含启用地址。`relay_peers` 为地址白名单，取已授权的启用节点与校验后的实际地址的交集。官方入口及其 TCP 入口始终排除，`strict_p2p_only` 可进一步禁止所有中转。组网、发现和设备配对仍使用各自的既有身份及权限校验。不得把会话同意或其他服务器的授权当作当前网关的许可。

连接建立时按实际拨号地址绑定本机权限。收发均检查当前连接，撤销时已建立的连接也受限制。控制消息可继续用于发现和协调。原生状态中的 `server_rtt_us` 按连接地址记录实际采样，值为微秒，0 表示已连接但没有有效样本。没有对应条目时不可借用其他节点的延迟。

### 会话前的 EasyTier 直连协商

在两端都已获得对方 Peer ID 和控制路由后，内置 EasyTier 的控制端可用 `VvRendezvousV1.Exchange` 与被控端交换候选。共享节点只需转发 Peer RPC。测试配置为 `relay_all_peer_rpc = true`、空 `relay_network_whitelist` 和 `disable_relay_data = true`，两个终端分别启用 `strict_p2p_only`。不要求共享节点运行 VV远程。

- 发现使用固定 96 字节的 `VVD1` 随机挑战和签名回执。收到的公钥须与配对记录或明确的首次配对流程核对。这个往返时间只反映控制路径，不能证明视频可达。
- 已配对的控制端可发送 `VVR1` 候选请求。消息绑定双方 Peer ID、设备配对密钥、时间戳和随机事务标识。被控端按本次操作检查授权，限制请求速率并拒绝重复请求。请求和响应各不超过 1200 字节，允许的两端时钟差为 30 秒。
- 首批本地地址和后续映射地址独立交换，接收次序不影响验证。原生 UDP 探测与 EasyTier 建立直连并行。控制端只在选定路径上发起一次 QUIC 双向认证。已建立的 EasyTier 直连不重复打洞。仅直连模式下，两路都失败时终止本次连接。
- 组网切换后丢弃旧路由的结果。取消本地探测无需远端持久任务。协商不创建串流会话、不开放配对窗口，也不修改活动会话的探测令牌。下文会话内的 `0x27` 等消息仍用于已获授权的会话。

### 3.2 路径纪元与切换时序

1. **`256` 槽（`32 × 8`）未命中只读与复连防锁死 `AtomicPeerEpochFilter`（`transport_ula.rs`）**：
   - 每个 `AtomicU64` 槽位无锁打包 `[bit63 occupied, bits62..48 tick15, bits47..40 aead_locked_epoch, bits39..8 peer_id, bits7..0 unverified_epoch]`。
   - **三项铁律**：（a） **哨兵硬拦截**：`wire_epoch` 不满足 `1..=253` 时直接返回 `false` 丢弃；（b） **QUIC Long Header 握手豁免（防客户端崩溃重启锁死）**：当客户端崩溃重启以同一 `peer_id`、`wire_epoch = 1` 重新发起 `Initial / Handshake`（`first_quic_byte & 0x80 != 0`）时，即便服务端残留上次会话的 `aead_locked_epoch in 2..=127`（`Δ_ep(1, cur) > 126`），过滤器**无条件放行 Long Header 包直达 `quinn`**，并在新连接完成 mTLS 握手（`takeover_or_reset_peer`）或旧连接经 `stable_id()` 确认彻底销毁时原子接管/清槽；（c） **未命中严格只读防挤占**：对未知 `peer_id` 的 1-RTT 包 `accept_inbound` 执行零写入、零驱逐放行交由 `quinn` AEAD 鉴别，唯有通过 1-RTT AEAD 解密或 `PATH_RESPONSE` 后才由 `commit_remote_ula_epoch` 写入或推进 `aead_locked_epoch`。
2. **统一三步切网管线与被动观看 `<= 1 RTT` 双门控渐近解钳**：
   - 客户端切网（含蜂窝 `NETWORK_HINT_CELLULAR_OR_METERED = 1 << 63` 清零 `override_pair`）严格按序执行：（1）按 `ProbePlan` 发送 `0x09` 探针（弱网 376 B，其他路径最多 1,140 B）；（2）旋转 ULA 纪元 `(cur % 253) + 1` 或切换物理覆盖端点，触发 `quinn` 重置新路径 PMTU 回 `1,200 B`；（3）重置拥塞与步调基线。
   - **被动观看友好的双门控解钳（`congestion.rs` + `client_rx.rs` + `server_media.rs`）**：服务端检测到连接切换至新路径后立即施加 `18,000 kbps` 钳位并下发 `NOTICE_PATH_MIGRATED (4)`，解钳**必须同时满足门控 A 与门控 B**：
     - **门控 A（路径可达与反放大验证）**由 `quinn` 的 `PATH_RESPONSE` 或累计至少 `2,200 B` 的新路径探针与确认信用满足。只计算本次迁移后由当前连接发出并获 `ACK` 的字节。
     - **门控 B（下行反馈）**要求当前连接收到序号更新的 `0x04` 传输反馈。单独的 `ACK` 或 RTT 样本不能代替它。被动观看时，客户端收到新一代 `NOTICE_PATH_MIGRATED (4)` 后重置到达统计。如果此前收到过媒体数据报，立即回发一帧权威 `0x04`，保留解码与参考槽状态，收包数、丢包数与采样窗口清零。两项条件可按任意顺序满足，最后一项到达时解除钳位。
   - **渐近凹恢复递推律（`<= 8` 步闭合）**：解钳后每 `40 ms` 推进一次码率上限 。

     ```math
     R_{k+1} = \min\!\left(R_{\max},\ R_k + \max\!\left(\lfloor 0.48 \cdot (R_{\max} - R_k) \rfloor,\ 1500\text{ kbps}\right)\right)
     ```

     当 `R_max - R_(k+1) ≤ 1000 kbps` 时直接吸附至 `R_max`；在典型 `50..80 Mbps` 会话中 `6` 步（`240 ms`）完成收敛，全量程 `[18 Mbps -> 120 Mbps]` 严格 **`<= 8` 步**（`<= 320 ms`）无超调闭合。

<a name="media"></a>

## 4. 媒体、输入与显示

### 工作台只读查询与断开

桌面端预热使用已配对设备的 VP01 探测结果。应用列表刷新只提供 `vibe-status/1` ALPN，沿用相同的双向身份校验和服务端公钥固定，禁用早期数据。被控端要求当前授权包含 `PERM_PRESENCE`，只处理一次 `FRAME_BOOTSTRAP_REQUEST` 并返回 `FRAME_BOOTSTRAP_RESPONSE`。查询不会建立或抢占媒体会话，不能发送输入或修改隐私幕布。查询失败时保留已有设备信息。

上行麦克风只在控制端明确请求、当前设备有启动和麦克风授权、双方格式匹配且被控端已确认专用虚拟麦克风可用时协商。桌面被控端接收 16 kHz 单声道 `VM`，解码后向该虚拟设备写入 48 kHz 单声道 PCM。撤销授权或虚拟设备失效时，主机立即停收、清除缓存，并在独立双向流发送 `0x14 SessionControlNotice`，`kind = 10`（`NOTICE_HOST_MIC_STOPPED`），`extra_payload` 仅包含对应媒体会话 ID（8 字节小端无符号整数）。控制端只停止该会话的采集。通知不能授予权限，重新启用须重新协商。

正常断开通过独立双向流发送 `NOTICE_CLIENT_TEARDOWN`。服务端核对连接所有权，清除活动会话并排入撤销幕布事件，再关闭 QUIC 连接。客户端等待上限为 100 毫秒。对正在改变显示布局或启用幕布的连接，服务端在缺少传输确认时发送空 QUIC DATAGRAM 获取 ACK。连续失联约 4 至 12 秒后关闭该连接，已启用的虚拟屏按下文的宽限期规则处理。静止画面无需为此重复编码。

### Windows 显示倍率与鼠标位序

已启动的媒体会话可在独立双向控制流发送 `FRAME_DISPLAY_SCALE_REQUEST`（0x1D），接收 `FRAME_DISPLAY_SCALE_RESPONSE`（0x1E）。请求字段 1 为有符号倍率，0 表示读取，-1 表示恢复，正值为 Windows 支持的百分比。字段 2 是本次输出的标识。写入和恢复须携带查询返回的标识，并且当前会话仍须具备输入权限。主机替换显示器时更新标识，拒绝对旧输出发出的写操作。

响应字段 1 至 6 依次为已应用标记、当前百分比、初始百分比、支持的最高百分比、是否为虚拟屏及输出标识。字段 7 和 8 为同一显示输出的桌面宽度和高度（`uint32`，物理像素，缩放及编码前）。任一维缺失、为零或超过 65535 时，控制端视为尺寸未知，不用串流尺寸代替。

`vibe_client_display_scale(client, percent, output, desktop_size)` 返回原有 64 位倍率数据。低位起依次为当前倍率、原始倍率、最大倍率（各 10 位）、虚拟屏标记和已应用标记，高 32 位为输出标识。`desktop_size` 可为空指针，非空时须指向可写的两个 `uint32_t`，按宽、高顺序写入同一应答的数据，未知时均为零。安卓 `nativeDisplayScale(JII[I)J` 使用至少两个元素的 `int[]` 同步返回相同尺寸。每次异步操作均按当前连接和输出变更代次核对结果。

安卓只保存 Windows 已确认的手动选择。视频重配时传入的 DPI 建议值与用户手动选择分离。显示倍率控制不推进媒体代次，结束会话时先恢复原倍率，再撤销显示器覆盖。

鼠标 `button_flags` 使用 HID 位序。位 0 至 4 依次为左、右、中、后退、前进，对应 Moonlight 按钮编号 1、3、2、4、5。安卓虚拟鼠标和外设在 VSP 边界统一转换，Windows 和 SDL 按同一顺序解释。

### 4.1 视频、局部更新、连接级序号和音频

1. **双轨视频封装与 H.264 / HEVC / AV1 全编码器零重排契约**：
   - **跟随被控端**。主机在认证后的 `GetHostBootstrapResponse` 中报告实体显示器宽、高和刷新率（字段 9、10、11，刷新率单位为 0.01 Hz）。客户端分别解析分辨率和帧率，再发送 `StartSessionRequest`。保存的“跟随”选项在每次连接时重新解析。
   - **显示模式**。`StartSessionRequest.virtual_display_as_secondary`（字段 21）默认关闭，开启时单独串流扩展副屏。关闭时，字段 10 的 `request_virtual_display` 在分辨率不一致时请求独占虚拟屏，字段 22 的 `adjust_physical_display` 请求临时调整实体屏分辨率，两者都关闭时保留原桌面。断开后恢复原布局。不可用的显示模式回退到实体屏。默认按比例显示，只有字段 23 的 `stretch_to_fit` 启用时才允许拉伸。触摸和绝对指针按同一可视区域映射。隐私幕布独立控制。
   - **启流条件**。配对、查询主机信息和订阅在线状态均不启动桌面采集。只有当前 `vibe-stream/1` 连接仍具备 `PERM_LAUNCH`，且服务器已成功写出同一连接的 `StartSessionResponse.accepted = true` 后，才能发送媒体。`app_id = 0` 用于旁路控制，不开启视频。每次重新启动串流都要重置桌面缓存和编码器，新连接不能复用旧连接的发送队列。
   - **会话内直连协商**。被控端在已授权的视频会话用 `StartSessionResponse.p2p_rendezvous`（字段 17）通告支持。缺失或关闭时不启动探测。双方线路策略允许时，控制端通过当前已认证双向流发送 `0x27` 请求，被控端回复 `0x28`。消息定义见 [protocol.rs](../core/easytier-v2.7.2/easytier-contrib/vibe-quic-core/src/protocol.rs)。切网后丢弃上一网络的探测结果。媒体仍通过当前 QUIC 会话传送，不能凭缓存地址跳过身份验证。
   - **并行准备**。控制端仅在允许直连、当前视频请求经过组网中继且未使用 SOCKS5 时，随媒体目录发送可选扩展 `vsp.p2p.prepare.v1`（版本 1，非必需，空载荷）。被控端写出成功响应后，核对会话归属和实际线路，再与控制端并行采集本地映射。首个 `0x27` 可在 1.5 秒内复用同一会话正在进行的采样。扩展本身不携带地址、不发起对端连接，也不授予中继权限。缺少扩展时仍按原请求采集。
   - **乱序恢复**。缺少前置帧时先等一个帧周期，限制为 4–12 ms。已知大帧在途时可放宽到 80 ms，关键帧在途时可放宽到 240 ms。换路后的 600 ms 内，重排窗口至少为 120 ms，最多暂存 32 帧。旧物理地址在 2 秒内仍可接收在途数据，媒体代和帧号检查继续生效。完整参考链立即交付。
   - **安卓独立串流**。拿到有效句柄和协商计划后再创建解码器。默认 H.264，启用相应实验且双方硬件支持时可协商 HEVC 或 AV1。AVC 启动和恢复使用带 SPS、PPS 的完整 IDR，HEVC 还需要 VPS，AV1 使用包含序列头的独立关键帧。Rust 重组器在交给 JNI 前拆出可选的侧带信息，`nativePopVideoFrame` 返回完整视频访问单元长度，四个元数据依次为轨道号、帧号、标志位和 LTR 槽位。协商启用 VDP1 后，JNI 元数据的轨道号为 -1 时按 §5.1.1 的区域像素处理，禁止交给视频解码器。
   - **Track A**（`VVF1` 单向流）承载 `KEYFRAME` 以及超出 Track B `64` 分片包络的大帧（旧帧被新关键帧取代或超时时以 `0x5653_0101..0104` `RESET_STREAM` 抢占中止，排队和写入共用期限。预测帧取三倍平滑 RTT，限制为 85–200 ms，关键帧取四倍平滑 RTT，限制为 120–500 ms）；**Track B**（`0x01` Datagram）承载 `1 <= k <= 64`、`0 <= m <= 16` 系统码 `GF(2⁸)` RS-FEC 低延迟 P 帧，RS 编码前依次写入可选的 `4 B` 对齐 `VideoSidebandTlv` 块、`u32_le exact_raw_len` 和 NALU/OBU 数据。`exact_raw_len` 仅包含视频数据字节数，接收端在 RS 恢复后据此去除末分片填充。
   - 同轨大预测帧保持发送顺序，最多排队 3 张，累计最多 1 MiB。单张超过 1 MiB 的预测帧可独占待发预测队列，仍受单帧上限约束。超限时同步拒绝最新输入，主机在后续时间片补关键帧。旧参考槽的修复不能抢占尚未确认的关键帧。接收端最多并发读取 4 条单向流的前缀或视频内容，以轨道、媒体代和帧号确认新旧，按参考关系交付。解码器丢失参考时通过现有 `0x04` 请求修复。重复请求沿用退避，若反馈已表明上一个关键帧到达，新的断链无需再等 180 ms。
   - **三编码器零重排（Zero-Reorder Decode）**：（a） **H.264 / HEVC**：宿主机 `cbs_sps_policy.h` 与客户端 `H264SpsBitstreamPatcher.java` 无论是否启用双槽硬件 LTR（`max_dec_frame_buffering = max(max_num_ref_frames, 2..3)`），均强制写入 VUI `bitstream_restriction_flag = 1` 且 **`max_num_reorder_frames = 0`**（HEVC `sps_max_num_reorder_pics[i] = 0`）；（b） **AV1**：编码器强制 Low-Delay 单向参考模式（禁用双向复合预测与前向 `ARF/BWDREF/ALTREF2`，`enable_order_hint = 0` 或零显示重排偏置，`buffer_removal_time` 满足 `decoder_buffer_delay == 0` 即收即显），彻底根除移动硬件解码器预留 `2..4` 帧（`33..66 ms`）重排缓冲。
2. **媒体序号和反馈**
   - 视频分片 `0x01` 和下行音频 `0x02` 在同一连接内共享 `MediaSequence`。先完成视频 FEC 或音频封装，再在短临界区写入 `tw_seq` 与入队时间戳并调用 `send_datagram`。只有入队成功才递增，按 u32 回绕。QUIC 后续丢弃、传输丢包和网络重排仍可能发生。探针与单向流不占该序号。
   - `TwSeqArrivalTracker` 使用 128 位历史位图，保留 8 包乱序窗口和最多 48 个样本。发送端结合延迟梯度、丢包与 Quinn 的 `congestion_events` 变化调整节奏。该计数包含丢包及 ECN 拥塞事件，不能当作 CE 包数。当前依赖默认发送 ECT(0)，独立的 L4S ECT(1) 和 CE 比例控制仍待验证。
   - **直连区域更新**使用可选能力 `vsp.desktop-patch.v1`，详见 §5.1.1。完整视频仍独立可解码。已验证的移动可复用大面积内容。切网、拥塞或无法证明像素一致时按剩余预算回退视频。
3. **`47` 抽头（`46` 阶）Blackman-Harris FIR 与显式 `0x10` `"VM"` 双工麦克风（`0x05`）**：
   - Android 端以 `48 kHz` 采集并通过 `480` 样本短读累加器保持跨帧历史连续，经 **`47` 抽头**（`46` 阶对称线性相位，群延迟固定为 `23` 个 `48 kHz` 样本 = `479.17 µs`） **Blackman-Harris Q15 低通 FIR 滤波器**（`8 kHz` 奈奎斯特折返频点实测阻带衰减 **`-57.44 dB`**）执行 `3:1` 抽取至 `16 kHz`，封装为 `164 B` `"VM"` G.711 `μ`-law（`[0x56, 0x4D, u16_le valid_48k_samples (<=480), 160B ulaw]`）或 Opus LBRR 变长帧。
   - 发送 `"VM"` 帧时必须在 `AudioUplinkMicHeader.flags` 置位 **`MIC_FLAG_CODEC_G711_VM = 0x10`**；服务端严格按 `flags & 0x10` 分流 `"VM"` 与任意 `164 B` Opus 包，并通过双索引 `AecReferenceAligner` 按 `render_ref_audio_seq` `O(1)` 对齐下行扬声器参考帧。

### 4.2 键鼠、触控和 Windows 显示保护

失焦时，触摸取消和全部松键通过与客户端同寿命的有界队列异步提交。C ABI 和 JNI 的返回值 0 表示已接收提交。全部松键使用独立的双向 QUIC 流发送既有 `FRAME_INPUT_KEY_SYNC`，不等待其他控制请求释放互斥锁。触摸事件按队列顺序发送，同轨全部取消可淘汰该轨未发送的事件。不得在界面焦点回调中同步等待网络完成。


1. **键边沿掩码（`0x8300`）与 C-ABI vs JNI 触控布局区分**：
   - `InputEdgeEvent::normalize_vk_code` 统一以 `KEY_EDGE_CLEAN_HIGH_MASK = 0x8300` 清洗高位：`0xE0` 扩展键置 `0x0100`，`VK_PAUSE (0x13)` 归一为 **`0x0213`**（剥离 `0x0100` 防误触 `VK_NUMLOCK`），**`VK_RSHIFT (0xA1)` 恒归一为 `0x00A1`**（PS/2 Set-1 `0x36` 非扩展码）；UTF-16 代理对在 `64` 槽 `SendInput` 批次尾槽 `63` 强制整对不拆分。
   - **触控三层布局精确区分**：（a）`vsp.touch.v1`（`0x35`）线上流承载 `TouchPenContactFrame` Protobuf；（b）Rust/C++23 C-ABI 结构体为 **`VibeCTouchFrameInfo (24 B)` + `VibeCTouchContact (40 B)`**；（c）Android JNI Direct `ByteBuffer` 批量零拷贝通道为 **`16 B` 批次头 + `48 B * N` 触点记录**（含 `contactMajor` / `contactMinor` 椭圆接触轴）。
2. **Windows `O:SY` + `OWNER_RIGHTS (S-1-3-4)` 宿主进程保护与 Session-0 双门控（`win32_process_hardening.h`）**：
   - **封堵 NT `SeAccessCheck` Owner 隐式 `WRITE_DAC` 与 `PROCESS_VM_READ`**：Windows NT 内核默认赋予对象 `Owner SID` 隐式 `READ_CONTROL | WRITE_DAC` 权限；若仅限制 `IU` 而保留 `IU` 为进程 Owner，同桌面同 UID 恶意 `Medium-IL` 进程可调用 `OpenProcess(WRITE_DAC)` 篡改 DACL 后注入，或经 `PROCESS_VM_READ (0x0010)` 读取内存中的 `64-bit auth_secret` 借道 Session-0 命名管道提权。因此：（a）`sunshinesvc`（`LocalSystem`）在 `CREATE_SUSPENDED` 拉起宿主进程后立即调用 `SetKernelObjectSecurity(OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION)` 写入 **`O:SYD:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x1000;;;OW)(A;;0x1000;;;IU)`**，将内核对象 Owner 移交 `LocalSystem (SY)`；（b）用户态自启动路径同步写入含 **`OWNER_RIGHTS`**（`OW` / `S-1-3-4`）受限 ACE `(A;;0x1000;;;OW)` 的保护型 DACL，将 `OW` 与 `IU` 严格锁死在单一 `PROCESS_QUERY_LIMITED_INFORMATION (0x1000)`，彻底剥夺隐式 `WRITE_DAC`、`PROCESS_VM_READ`、`PROCESS_VM_WRITE`、`PROCESS_TERMINATE`、`PROCESS_SUSPEND_RESUME`、`PROCESS_CREATE_THREAD` 与 `PROCESS_DUP_HANDLE`；并同步开启 `DynamicCode (2)`、`StrictHandleCheck (3)`、`Signature (8)`、`ImageLoad (10)` 四项进程缓解策略。
   - Session-0 `vibepollo_winlogon_agent.exe` 强制 `FILE_FLAG_FIRST_PIPE_INSTANCE` + `0x0012019b` 管道 SDDL + 一次性继承匿名管道投递 `64-bit auth_secret`（读后立即 `SecureZeroMemory` + 擦除 PEB 环境变量 + 关句柄）。Windows 系统桌面沿用已认证串流的画面权限 `PERM_LAUNCH`，键鼠和触控还需要 `PERM_INPUT`。Windows 登录和 UAC 确认仍由系统处理。断连同一 Tick 立即清零 `live_perms = 0` 并释放全部按住键鼠/手柄/触控。
3. **Win10 `Build >= 19041` 硬门控四路秒关防窥幕布、双钥单次熔断看门狗与 `SudoVDA` 异客户端抢占**：
   - **`ntdll!RtlGetVersion` `Build >= 19041` 防远端黑屏硬门控（`win32_privacy_curtain.h`）**：因 `WDA_EXCLUDEFROMCAPTURE (0x11)` 最低位包含 `WDA_MONITOR (0x01)`，在 Windows 10 2004 之前的旧内核（`< 19041`，如 `1809 / 1909 LTSC`）上调用 `SetWindowDisplayAffinity(hwnd, 0x11)` 会返回 `TRUE` 却按 `WDA_MONITOR` 执行，导致物理屏与 DXGI/WGC 远端采集画面**同时全黑**。宿主在创建遮罩 `HWND` 前必须直调 `ntdll.dll!RtlGetVersion`（免疫 Manifest 版本伪装）硬校验 **`major > 10 || (major == 10 && build >= 19041)`**，不满足则拒绝创建遮罩窗，确保远端画面永不黑屏。幕布默认关闭（`false`），支持 **4 路独立瞬时关闭**：Android `QuickSidebarDrawer`（`NOTICE_SET_PRIVACY_CURTAIN = 7`）、宿主本地热键 `Ctrl+Alt+Shift+P`（锁存防强开）、Web UI `POST /api/vsp/easytier/privacy-curtain`、以及普通会话主动退出或宽限期到期后撤除。持久隐私锁需要用户显式解锁。
   - **`8 s` 两振出局 `2-of-2` 双 Ed25519 回滚看门狗与单次熔断（`service_startup_watchdog.h`）**：连续 2 次启动 `< 8,000 ms` 异常崩溃时，必须**同时通过 `2-of-2` 分离信任校验**——即 `online_release_pubkey != offline_cold_root_pubkey` 且两把独立公钥对 `"vibepollo-rollback-v1\n<sha256_hex>\n<version_seq>"` 的标准 RFC 8032 Ed25519 签名（严拒 `S >= L` 可塑性签名）与磁盘 `<exe>.prev` 实算 SHA-256 全部匹配——随后原子执行 `<exe> -> <exe>.failed`、`<exe>.prev -> <exe>`，并**立即删除已消费的 `<exe>.prev.manifest` 作为单次回滚防死循环熔断器**（若回滚后环境级故障仍致崩溃，因清单已消费将直接停机告警，绝不陷入 `.failed <-> .prev` 无限乒乓重启风暴）。
   - **虚拟屏回收与复用**。由已验证的客户端 Ed25519 公钥派生显示器 GUID。媒体线程在 Windows 驱动创建成功后登记实际占用，首次提交画面后才具备断线保留资格。主动退出 `NOTICE_CLIENT_TEARDOWN (5)` 立即开始回收，同一控制端切换分辨率和刷新率时优先对已验证的虚拟目标试设并读回显示模式。虚拟模式不会因分辨率相同或创建失败自动改采实体屏。启动失败和零宽限期均不保留普通虚拟屏。Windows 无法建立目标时按媒体会话 ID 发送 QUIC 关闭码 414，控制端按显示不可用处理，旧会话不得关闭新会话。意外断线时按主机配置保留布局和幕布，默认 300 秒，范围 0 到 3600 秒。期限内原设备可复用同一显示器，超时或已授权的新设备接入时先释放原显示器。仅控制端播放且启用了串流音频时可在此期间保持主机静音。持久隐私锁独立于普通宽限期，断开后仍保持遮挡和静音，直至用户明确解除。

   - **隐私状态**。`PrivacyScreenMode`（`0x23/0x24`）字段 4 为媒体会话 ID，字段 5 为主机回复序号，均为 uint64。旧端缺省 0。主机核对当前连接、会话和启动权限。回复只确认锁定策略。幕布窗口状态变化后，主机以 `NOTICE_HOST_PRIVACY_STATE (9)` 单向通知当前媒体连接。`extra_payload` 恰为 17 字节，依次为小端 uint64 会话 ID、小端 uint64 递增序号、1 字节状态，其中位 0 为隐私锁，位 1 为 Windows 确认可见，位 2 为请求显示。丢弃会话不符或过期的报告。`vibe_client_host_display_mode` 与 `nativeHostDisplayMode` 保持低 48 位不变，位 48 至 52 依次为锁定、不支持、已收到幕布报告、幕布可见、请求显示。位 50 为 0 时可见性未知。

   - **等待显示**。`NOTICE_HOST_DISPLAY_WAIT (12)` 仅从被控端发给本次已授权媒体会话。`extra_payload` 依次为小端 uint64 会话 ID、小端 uint64 递增序号和 1 字节等待状态（1 等待，0 结束）。控制端忽略无效、过期和其他会话的通知。等待时主机每秒续报。静止画面可能没有新的解码回调，控制端收到有效续报时可重发已解码帧的反馈。主机收到当前会话恢复关键帧或后续帧的解码反馈，并重新确认采集目标可用后解除等待。控制端在 3 秒未续报后清除提示，沿用正常超时。显示模式查询的第 53 位表示当前等待状态，不改变授权或隐私位。控制端只在首帧等待期间暂缓请求关键帧，持续等待最长约 120 秒，网络超时、用户取消和明确断开仍然生效。
   - **虚拟屏分辨率提醒**。Windows 仅在当前虚拟屏重复读到原有的系统保存尺寸，且未检测到全屏占用时尝试恢复请求尺寸。每次写入前复核会话、目标显示器和实际模式，验证读回且持续匹配后允许再次恢复。连续三次尝试仍未恢复或驱动反复立即撤销更改时，保留可用画面并通过 `NOTICE_HOST_DISPLAY_MISMATCH (13)` 提醒当前控制端。载荷为小端 uint64 会话 ID、小端 uint64 递增序号和 1 字节提醒状态（1 显示，0 清除）。状态独立于等待显示，控制端按会话去重并拒绝旧序号。主机最多续报 5 秒，控制端 3 秒未收到续报时清除显示模式查询的第 54 位。此提醒不触发补帧、延长等待或更改隐私状态。
   - **等待期间的输入**。Windows 被控端独立暂停输入，释放远端持有的按键、按钮、触控和手柄状态，继续处理隐私与显示设置。恢复前丢弃积压输入。新的采集失败、桌面切换或会话替换使旧确认失效。提示过期不会解除输入暂停。

   - **Windows 无人值守恢复**。以当前用户会话和已核实的 UAC 提示为准，区分以下两条路径。自动恢复仅可尝试取消提示，不自动同意提权，也不授予控制端输入权限。
     - **有媒体会话**。主机仍持有会话，媒体会话 ID 匹配，连接有效且保有启动权限（`VSP_PERM_LAUNCH`）。等待中转授权期间不触发。显示准备、采集、编码或画面提交受阻，或控制端无法操作系统提示时，进入恢复判断。无法操作包括不能采集系统桌面、只读串流、手动暂停输入及串流目标是非独占的虚拟副屏。远程键鼠和触控仍要求输入权限（`VSP_PERM_INPUT`），这项权限不是自动恢复的前提。
     - **没有媒体会话**。主机仍负责保留显示布局，传输层与主机都确认没有控制端占用，Windows 会话活跃且隐私屏锁定。独占虚拟屏未就绪时先尝试恢复布局，尝试后仍未就绪才进入恢复判断。独占屏正常或本次恢复成功时不触发。
     - **连续计时与次数上限**。两条路径独立计时。用进程 ID 和创建时间识别提示。连续阻塞满 2 秒才首次尝试，间隔至少 1.5 秒，每个恢复流程对同一提示最多尝试 3 次。空观测、观测间隔或查询耗时超过 650 毫秒、时钟回退及恢复检查暂停都会打断连续计时，已用次数保留。核实为新提示、确认恢复成功或切换媒体会话时才开始新的计数。主机确认 Windows 返回普通桌面后，重新校验显示和采集目标。

<a name="wire"></a>

## 5. 线格式与 C ABI

### 5.1 报文与控制流

除 STUN（RFC 5389 网络大端）、控制流帧头（`[u8 frame_type][u24_be payload_len]`）与 `VCH1` 通道打开头（`u16_be name_len`）采用大端（`_be`）外，其余所有多字节数值字段均为 **Little-Endian（`_le`）**。**非自然对齐紧凑解码铁律**：紧凑线上数据报（如 `0x03 InputSnapshot` 偏移 `30/34` 的 `i32_le` 与 `39/42/45` 的 `u16_le`、`0x04 TransportFeedback` 偏移 `2` 的 `u32_le` 及 `22 B` 步长样本内的 `u64_le`）存在非自然边界偏移，跨语言收发端**必须**按字节切片小端读写（Rust `from_le_bytes` / C++ `std::memcpy` / Java `ByteBuffer`），**严禁**将裸字节缓冲区直接强转为 `#[repr(C)]` 结构体引用或裸指针解引用（防范 ARMv7/严格对齐目标 `SIGBUS` 与 C++/Rust 未对齐引用 UB）。

| 报文及尺寸 | 字段偏移与负载 |
| :--- | :--- |
| **`VP01` 零放大 STUN 请求与响应**（请求 **`76 B`**。<br>响应 IPv4 **`64 B`** / IPv6 **`76 B`**） | **请求（固定 `76 B`）**：`[0..2] = 0x0001_be`, `[2..4] = 56_be`, `[4..8] = 0x2112A442_be`, `[8..20] = tx_id[12]`; `[20..40]` 属性 `0x8056_be`（`len = 16_be`, `"VP01"`, `u64_be hmac_token`, `u8 role`, `u8 flags`, `u16_be wave_seq`）; `[40..68]` 属性 `0x8022_be`（`len = 24_be`, `"VSP/1.2-ZEROAMP-PRFLX-V1"`）; `[68..76]` 属性 `0x8028_be`（`len = 4_be`, `crc32(pkt[0..68]) ^ 0x5354554E`）。**响应（IPv4 `64 B` / IPv6 `76 B`）**：`20 B` `0x0101_be` 头 + `XOR-MAPPED-ADDRESS`（IPv4 `12 B` / IPv6 `24 B`）+ **`4 B` 空 `0x8022_be SOFTWARE (len = 0)`** + `20 B` `0x8056_be VP01` 回显 + `8 B` `0x8028_be FINGERPRINT`（恒 `<= 76 B`）。<br>裸 `20 B` 请求 `100%` 静默丢弃 |
| **Route A+ 进程内隧道头**（固定 **`4 B`**） | `[0..2] = [0x56, 0x53]` (`"VS"`), `[2] = 0x01`, `[3] = wire_path_epoch: u8`（仅 **`1..=253`** 合法；`{0, 254, 255}` 入口直接拦截，发送递增 `(cur % 253) + 1`；严禁出现在物理 OS `47999/udp` 套接字） |
| **控制流帧头 & `0x01..0x1C` 帧类型**（`4 B + N`） | `[0] = frame_type: u8`, `[1..4] = payload_len: u24_be` (`<= 4 MiB`), `[4..4+N] = Protobuf v3`：`0x01 PairRequest`, `0x02 PairChallenge`, `0x03 PairConfirm`, `0x04 PairComplete`, `0x10 BootstrapReq`, `0x11 BootstrapResp`, `0x12 StartSessionReq`, `0x13 StartSessionResp`, `0x14 SessionControlNotice`, `0x15 ReconfigureReq`, `0x16 ReconfigureResp`, `0x17 PresencePush`, `0x18 SetObservabilityCfg`, `0x19 SetObservabilityResp`, `0x1A InputKeySync`, `0x1B SetRelayPolicy`, `0x1C SetRelayPolicyResp` |
| **扩展单向流 `VCH1` 打开头 & `0x31..0x35`** | 流首打开头 **`7 B + name_len`**：`[0..4] = "VCH1"`, `[4] = flags: u8`, `[5..7] = name_len: u16_be (1..=128)`, `[7..7+L] = UTF-8 channel_name`。<br>后续循环承载 `[u8 ext_frame_type][u24_be len][Protobuf]`：`0x31 vsp.ime.v1`, `0x32 vsp.clipboard.v1`, `0x33 vsp.cursor.v1`（`4 MiB` `64` 项 RGBA 真 LRU）, `0x34 vsp.file.v1`（QUIC 优先级 `-50` 拾荒流）, `0x35 vsp.touch.v1` |
| **Track A `VideoStreamFrameHeader`**（`24 B`） | `[0..4] = "VVF1"`, `[4] = flags`（`VIDEO_FLAG_*`）, `[5] = epoch_and_ltr`（**`bits[7:4] = media_epoch_low4`, `bits[3:2] = mark_slot`, `bits[1:0] = ref_slot`**）, `[6] = track_id`, `[7] = reserved(0)`, `[8..12] = frame_id: u32_le`, `[12..16] = payload_len: u32_le` (`<= 4 MiB`), `[16..24] = send_ts_us: u64_le`。<br>后随可选 `VideoSidebandTlv` 块 + `payload_len` NALU/OBU + `FIN`。抢占 `RESET_STREAM` 码：`0x5653_0101 SUPERSEDED`, `0x5653_0102 DEADLINE_EXPIRED`, `0x5653_0103 STALE_EPOCH`, `0x5653_0104 OVERSIZED` |
| **视频边带块 `VideoSidebandTlv`**（`4 B` 对齐） | 当 `flags & 0x40 != 0` 时紧跟视频头（Track B 位于 `exact_raw_len` 之前）：块头 `[0..2] = total_block_bytes: u16_le`（`4` 的整数倍，`<= 65,532`）, `[2] = entry_count: u8`, `[3] = 0`。<br>每项 `[0] = tlv_type`（`0x02` HDR10+ ST.2094-40, `0x03` Dolby Vision RPU, `0x04` NPU MV Manifest）, `[1] = flags`, `[2..4] = val_len: u16_le`, `[4..4+val_len] = value`, 补 `0x00` 至 `4 B` 边界 |
| **Track B `VideoShardHeader`**（`24 B`，`0x01`） | `[0] = 0x01`, `[1] = flags`, `[2] = epoch_and_ltr`（同上 `[7:4]/[3:2]/[1:0]`）, `[3] = track_id`, `[4..8] = tw_seq: u32_le`（入 `quinn` FIFO 时原子赋号）, `[8..16] = send_ts_us: u64_le`, `[16..20] = frame_id: u32_le`, `[20] = shard_idx: u8`, `[21] = data_shards: u8 (1..=64)`, `[22] = parity_shards: u8 (0..=16)`, `[23] = 0`。硬校验不变量：`shard_idx < data_shards + parity_shards`、`(shard_idx >= data_shards) == ((flags & 0x04) != 0)`。<br>系统码条带 `[0..k]` 拼接体跳过可选侧带块后的 `4 B` 为 `u32_le exact_raw_len`，满足 `sideband_bytes + 4 + exact_raw_len <= data_shards * stripe_len`。实际条带按分片数均分，小帧可以短于 512 B。512 B 是常规容量策略的下界，容量上限为 1,384 B，迁移保护期至多 1,120 B |
| **下行音频头 `AudioFrameHeader`**（`16 B`，`0x02`） | `[0] = 0x02`, `[1] = flags`（`0x01 = AUDIO_FLAG_HAS_SIDEBAND_TLV` 空间对象扩展）, `[2..4] = channels_mask: u16_le`, `[4..8] = tw_seq: u32_le`（与 `0x01` 在 `conn.send_datagram` 入队点共享原子递增 `tw_seq`）, **`[8..16] = send_ts_us: u64_le`**。置位时先写 `[0x01][bed_id << 4 或 M][u16_le 8*M]`（第二字节用按位或合并，M 为 1–15），随后是 M 个 8 B 对象，最后是 Opus。未置位时直接写 Opus |
| **输入快照联合体 `InputSnapshot`**（`48 B`，`0x03`） | `[0] = 0x03`, `[1] = track_id`, `[2] = controller_id`（**`0xFF` = 键鼠/滚轮快照**。<br>**`0..=15` = 手柄槽位**）, `[3] = edge_count (0..=3)`, `[4..8] = input_seq: u32_le`, `[8..16] = client_ts_us: u64_le`, `[16..20] = button_flags: u32_le`（`0xFF` 时为鼠标 5 键掩码，`0..15` 时为 XInput 按键掩码）, `[20] = lt: u8`, `[21] = rt: u8`, `[22..24] = lx: i16_le`, `[24..26] = ly: i16_le`, `[26..28] = rx: i16_le`（当 `[47] & 0x02 != 0` 时复用为累积垂直滚轮 `wheel_v_120`）, `[28..30] = ry: i16_le`（复用为水平滚轮 `wheel_h_120`）, `[30..34] = accum_mouse_x: i32_le`, `[34..38] = accum_mouse_y: i32_le`, `[38..47] = 3 × InputEdgeEvent(3 B: [u8 edge_flags][u16_le vk_code])`, `[47] = pointer_mode_and_mods`（`bit0 = ABSOLUTE`, `bit1 = HAS_WHEEL_RX_RY`, `bits[7:2] = mods_low6`。<br>偏移 `30..47` 按字节小端非对齐读写） |
| **多轨传输反馈 `TransportFeedback`**（`12+22N+12T B`，`0x04`） | **连接头 `12 B`**：`[0] = 0x04`, `[1] = version_and_tracks`（`bit7 = 1`, `bits[6:0] = T`, 编码值 `0x80 + T`, `1 <= T <= 16`）, `[2..6] = feedback_seq: u32_le`, `[6..8] = received_packets_window: u16_le`, `[8..10] = lost_packets_window: u16_le`, `[10] = sample_count (N <= 48)`, `[11] = decoder_pending_frames: u8`。<br>紧跟 **`N × 22 B` `PacketArrivalSample`**（`[0..4] tw_seq: u32_le`, `[4..12] send_ts_us: u64_le`, `[12..20] recv_ts_us: u64_le`, `[20..22] wire_bytes: u16_le`，按字节切片非对齐解码）。<br>末尾紧跟 **`T × 12 B` `TrackDecodeFeedbackBlock`**（`[0] track_id`, `[1] ltr_control_byte`, `[2..4] avg_decode_time_us: u16_le` 饱和 `65,535 µs`, `[4..8] last_acked_ltr_frame_id: u32_le`, `[8..12] last_decoded_frame_id: u32_le`）。动态截断公式：`N ≤ min(48, ⌊(min(max_dgram, 1144) - (12 + 12T)) / 22⌋)`，优先保留最新 `N` 个样本 |
| **上行麦克风头 `AudioUplinkMicHeader`**（`24 B`，`0x05`） | `[0] = 0x05`, `[1] = flags`（`0x01 = HW_AEC`, `0x02 = VAD_SPEECH`, `0x04 = OPUS_INBAND_FEC`, `0x08 = STEREO`, **`0x10 = CODEC_G711_VM`**）, `[2..4] = mic_seq: u16_le`, `[4..8] = tw_seq: u32_le`, `[8..16] = client_capture_ts_us: u64_le`, `[16..20] = render_ref_audio_seq: u32_le`, `[20..24] = acoustic_echo_delay_us: u32_le`。<br>当 `flags & 0x10 != 0` 时后随固定 `164 B` `"VM"` 帧（`["VM", u16_le valid_48k <= 480, 160B ulaw]`），否则为 Opus 负载 |
| **视频辅助分片头 `VideoAuxShardHeader`**（`16 B`，`0x06`） | `[0] = 0x06`, `[1] = aux_kind`（`0x01` `16×16` MV Delta, `0x02` `8×8` MV Delta, `0x03` ROI QP Map）, `[2] = track_id`, `[3] = epoch_low8`, `[4..8] = frame_id: u32_le`, `[8..10] = aux_idx: u16_le`, `[10..12] = aux_total: u16_le (1..=256)`, `[12..16] = uncompressed_len: u32_le (<= 262,144 B)`。<br>并发在途重组上限 `8` 帧防 OOM |
| **帧尾四段耗时探针 `ObservabilityProbe`**（`32 B`，`0x08`） | `[0] = 0x08`, `[1] = track_id`, `[2..4] = flags: u16_le`, `[4..8] = frame_id: u32_le`, `[8..16] = server_eof_send_ts_us: u64_le`, `[16..20] = host_capture_dur_us: u32_le`, `[20..24] = host_encode_queue_us: u32_le`, `[24..28] = host_encode_dur_us: u32_le`, `[28..32] = host_pacer_hold_us: u32_le`（默认关闭 `0 B` 开销，开启时仅于采样帧 `EOF` 发出，不占 `tw_seq`） |
| **路径迁移探针 `MigrationProbe`**（`0x09`） | `[0] = 0x09`，`[1] = wire_epoch`（1–253）。其余字节补零。弱网或按量计费路径为 376 B，其他路径遵循 `max_datagram_size()`，上限 1,140 B。376 B 的长度推导仅适用于弱网档。 |

#### 手柄体感与震动

手柄槽位沿用 `0..15`。普通 `0x03` 快照仍为 48 字节。调用 `vibe_client_set_gamepad_capabilities` 后，同槽快照保留原 48 字节并追加 16 字节，依次为 `u8 version=1`、`u8 flags`、`u16 zero`、`u64 session_id`、`u32 generation`。本节所有多字节数值均为小端。扩展快照的键盘边沿计数、鼠标位移和指针模式均为零。能力位为震动 1、加速度 2、角速度 4，允许组合。0 表示普通手柄。8 单独表示拔出，此时按键、扳机和摇杆都须归零。宿主通过 `VibeCServerGamepadEvent.reserved` 读取 flags。

宿主只接受已配对、拥有启动与输入权限的当前媒体会话。收到同槽快照且虚拟设备就绪后，宿主用 `vibe_server_set_gamepad_capabilities` 确认所请求能力的子集。授权变化通过可靠的 `SessionControlNotice.kind=11` 下行。控制端读取 `vibe_client_gamepad_allowed_capabilities`，只对获准且用户已启用的传感器采样。未获确认时仍能使用普通按键。换设备或切换能力时控制端更新代次，宿主每次改变许可时递增授权版本，均按 u32 回绕并跳过零。断连、撤权或拔出清空相应队列。撤权通知触发停震，控制端在本地解除手柄时还须停止传感器和马达。

许可通知的 `extra_payload`、体感和震动数据报共用 20 字节头。依次为 `u8 tag`、`u8 controller_id`、`u8 kind`、`u8 zero`、`u64 session_id`、`u32 generation`、`u32 revision`。会话、代次和授权版本都必须非零。上下行数据报只用于当前授权，独立于媒体序号，直接复用 QUIC 接收循环。

| 消息 | 总长度 | tag 与 kind | 头后字段 |
| --- | --- | --- | --- |
| 许可通知 | 20 B | tag 为版本 1，kind 为已允许的能力位 | 无 |
| 上行体感 | 40 B | tag 为 `0x0B`，kind 1 为含重力的加速度（m/s²），2 为角速度（rad/s） | `u64 timestamp_us`，随后为 `f32 x, y, z` |
| 下行震动 | 30 B | tag 为 `0x0C`，kind 为 0 | `u32 seq`、`u16 low`、`u16 high`、`u16 duration_ms` |

体感采用右手坐标系，X 向右、Y 向上、Z 朝向玩家。每轴须为有限数，加速度绝对值不超过 200，角速度不超过 70。同一槽位的两类传感器各自使用单调微秒时间戳，非零且相邻样本至少间隔 8,000 µs，每类上限 125 Hz。接收端各保留最新样本，排队达到 100 ms 即丢弃。

震动强度按低频、高频两台马达分别取 0 至 65,535。非零指令持续 1 至 500 ms，每槽最高 100 Hz。两台马达均为零时立即停止，持续时间为零，停震不受限速。序号非零且按 u32 回绕判新。每槽只保留最新指令，取出时扣除排队毫秒数，过期按停震处理。播放端使用有时限的震动，避免停震报文丢失后持续运行。

#### 视频突发与关键帧替换

Windows 的物理 UDP 接收队列需要覆盖一组视频分片和并发到达的关键帧数据。接受视频会话后，控制端按套接字请求至少 256 KiB，启用移动复用时请求 512 KiB。保留已有的较大容量，切网时将选择应用到新套接字。只读查询和代理不启用这项调节。该容量与解码队列、FEC 份额及帧处理期限相互独立。

每条视频轨道最多保护两张尚未确认的关键帧。QUIC 接受写入并返回 FIN 时，正文仍可能占用发送窗口。替换过期关键帧时，调度器也会通知这些已结束写入的流停止发送。最后的关键帧受保护，后来的普通预测帧不能将它抢占。写入沿用 32 KiB 分块，复用不可变字节切片。临时拥塞窗口额度仍按原截止时间释放。

#### 5.1.1 直连桌面区域更新 VDP1

1. 接收端在 `MediaCapabilityCatalog.extensions` 声明 `namespace_uri = "vsp.desktop-patch.v1"`、`version = 1`、空 payload。被控端启用自动编码、实际视频会话为 8 位 SDR 且未使用固定中心压缩时，可在 `StartSessionResponse.desktop_patches`（字段 12）确认格式。普通单矩形自动更新仅限物理局域网。公网直连和组网 P2P 还要求双方协商至少一个区域更新模式（位 3、5、6）。允许转入直连的组网会话可先确认格式，中继期间发送额度为零。
2. 发送时同时核对当前媒体会话、路径代次、实时对端路由和中继授权状态。物理局域网要求初始稳定 150 ms、RTT 不高于 12 ms，单次上限取 65,572 B、拥塞窗口一半、当前每帧码率份额 72% 三者最小值。公网直连和组网 P2P 要求稳定 1 秒、RTT 大于零且不高于 60 ms，上限取 65,572 B、拥塞窗口四分之一、每帧份额 50% 三者最小值。两类均要求至少 8 Mbps、丢包率不超过 0.5%，出现新丢包或拥塞等异常后至少观察 1 秒。代理、中继、未识别的覆盖网及迁移保护期不发送。
3. 每次更新占一个 QUIC 单向流，以 FIN 结束。写入数据后、发送 FIN 前重新核对连接所有权、直连条件、媒体会话、代次和截止时间。若已过期则重置该流，接收端不得应用不完整的消息。数值字段为小端，矩形取左闭右开。一条更新独立覆盖自最近一次完整视频基准帧以来的所有编辑，可替换更早的更新。发送端最多允许两条在途，接收端只保留最新待合成的一条。超时、越界、参考失效或超过限额时，下一次完整视频提交仍受本地帧预算约束。

| 偏移 | 含义 |
|---|---|
| 0–3 | ASCII `VDP1` |
| 4–11 | 非零 session_id，u64 |
| 12–15、16–19 | 基准视频 frame_id 与更新序号，各 u32。序号按半环处理回绕 |
| 20–23 | 单矩形的宽、高，各 u16。每边 1–4096，总像素数不超过 16,384。宽为 0 时切换到下述组合格式 |
| 24–31 | 在编码画布上的左、上、右、下边界，各 u16，0–65535 归一化，含留边或拉伸的几何变换 |
| 32–35 | u32，0 为原始像素，1 为独立 RFC 1951 DEFLATE 数据，其他值拒收 |
| 36 至 FIN | 单矩形解压后为逐行连续 BGRA8，长度等于宽 × 高 × 4，透明度固定为 255。组合格式先放描述符，再放像素 |

组合格式用六个小端 u16 覆盖偏移 20–31，依次为 0、像素矩形数 R、移动数 M、用途、解压正文长度低 16 位和高 16 位。用途 0 表示普通更新，1 表示静止细化。R ≤ 16，M ≤ 8，R + M ≥ 1。R > 1、M > 0 和用途 1 分别要求协商位 3、5、6。**一条更新共享一个字节上限**，描述符也占用额度。

1. 正文先放 R 个 12 B 的像素描述符，布局同单矩形的偏移 20–31。随后放 M 个 16 B 的移动描述符，各含原框和目标框的左、上、右、下边界，均用 u16 归一化。源和目标的宽高应相等，允许归一化取整导致相差 1。
2. 最后依次紧排各矩形的 BGRA8。解压后总字节必须精确等于 `12R + 16M + 4Σ(wᵢhᵢ)`，普通更新和细化正文不超过 65,536 B。只有协商移动、M 大于零且用途为 0 时，正文上限为 262,132 B，连同 12 B 头适配现有 256 KiB 接收缓冲区。压缩后的整条消息仍须通过第 2 条的发送限额，超出限额就回到视频。压缩前后均校验长度和上限。任何一项非法则整条丢弃。不能依赖接收端收到先前的小块。
3. 合成器只接受匹配当前视频帧的更新。所有移动均从同一份未修改的基准图读取，最后覆盖新像素。下一张完整帧清空叠加。Windows 优先采用 DDA 提供的可信移动记录。若正常桌面未提供移动记录，可基于两张 GPU 纹理提出轴向位移，必须逐像素核对复用区域的 RGB 并传输新露出的条带。一次不匹配则整个候选无效。连续滚动始终重算到同一个视频基准。重叠目标、不可描述的分割、模式切换和系统桌面均不得沿用旧移动。
4. C++ 与 Android 取到 12 B 几何头加未压缩正文。JNI `nativePopVideoFrame` 通过 `[-1, base_frame_id, serial, -1]` 交付更新。只有协商静止细化时需要非零 serial。等待媒体可用的 `nativeWaitVideo` 与 `vibe_client_wait_video` 单次等待最多 50 ms。
5. **应用层合成确认**使用 17 B QUIC 数据报，依次为 `0x0A`、会话 ID（u64）、基准视频帧号（u32）、更新序号（u32），多字节均为小端。桌面在成功提交显示后发送，Android 在 EGL 交换成功或视图叠加已应用时发送。它不测量屏幕扫描时间。宿主只认可活动授权连接、当前会话、当前基准和最新序号全匹配的确认。传输层 ACK 不可代替该确认。
6. 画面连续 350 ms 不变时，若最终无损更新已确认，可免除整帧补发。小范围编辑已作为视频提交时，可按保留的区域坐标从当前画面提取一次细化。没有确认时保留原有预测帧恢复，细化确认最多等待 100 ms。新编辑或强制恢复立即终止等待。无周期性静止 IDR。

#### 5.1.2 桌面性能能力协商

本开发版的主机、播放器和 JNI 从同一源码版本构建。控制端用 `vsp.desktop-options.v1` 扩展，版本 1，负载恰好两个字节。首字节为能力位，次字节为编码偏好，0 自动、1 H.264、2 HEVC、3 AV1。JSON 入口对应 `desktopOptions` 和 `preferredDesktopCodec`。仅对实际视频会话生效。能力声明与设置分离。`vsp.experiment-requests.v1` 扩展版本 1 的一个字节对应启动目录 JSON 的 `experimentRequests`，取 0–255 的整数。控制端先合并单设备设置和控制端全局模板，再发送完整掩码。单设备显式值（包括 0）优先，全局默认值为 0。主机将未指定、无效或重复的请求扩展视为全部关闭。编码偏好由普通视频设置决定，控制端在启动和原地重连时按解码能力填入位 4，忽略旧实验配置中的该位。桌面端的 preferredCodec 字符串和安卓的 preferredDesktopCodec 数字映射到同一个格式偏好。实验菜单的第 1–7 项依次对应位 0、1、2、3、5、6、7。

| 位 | 主机功能 | 生效条件 |
|---|---|---|
| 0、1、2 | 并行变化检测、相同画面去重、融合颜色处理 | 主机本地判定。Windows 显存直连并具备相应的图形能力 |
| 3、5、6 | 多矩形、移动复用、静止细化 | 字段 12 确认 VDP1，且双方均选择对应能力。代理路径不提出 VDP1 |
| 4 | 双端自动选择编码 | 自动编码，双方有可用的 8 位 4:2:0、BT.709 SDR 硬件能力 |
| 7 | 固定中心压缩 | 支持逆映射，开始时为偶数尺寸，长边至少 1280、短边至少 720、最长边不超过 8192。生效时禁用整个 VDP1 通道 |

`GetHostBootstrapResponse` 字段 12 和 `StartSessionResponse` 字段 15 都是可选的 `experimentCapabilities`。它们只描述该主机支持的 7 项实验和编码协商能力。缺失表示待检测，明确返回 0 表示全部不支持。单设备页和当前会话把不支持的项置灰并标注“不支持”，全局模板不受限。短时拥塞、代理或互斥引起的限制与硬件不支持分开标注。

`StartSessionResponse.performance_flags` 字段 13 仅返回当前连接协商结果，字段 14 保留。控制端拒绝未声明、未选择或主机不支持的能力，以及同时使用固定中心和局部叠加的应答。C 与 JNI 的 64 位计划中，0–7 位为当前协商结果，8–15 位为编码 ID，16–31 位为逻辑宽度，32–47 位为逻辑高度，48–55 位为主机能力，位 56 表示能力已知，位 57 表示本次桌面串流已协商 H.264 8 位 SDR 4:4:4，58–63 位留零。主机引导查询没有其他控制端的实验状态。触控、桌面模式、显示倍率和比例均以逻辑尺寸为准。AVC 和 HEVC 使用 Annex B，AV1 使用带长度的 OBU。关键帧必须可独立解码。

**桌面 4:4:4 色度采样**默认关闭。控制端在启动目录 JSON 中明确设置布尔值 `requestYuv444` 为 `true` 时，才在 `StartSessionRequest.client_media_catalog`（字段 13）中附加一次非关键扩展 `vsp.desktop-yuv444.v1`，版本 1、空负载。显式请求 HDR 时不附加。控制端按实际解码能力在 `videoProfiles` 中另列 `codec = 1`、`bitDepth = 8`、`chromaSubsampling = 3` 的 BT.709 SDR 档位，保留原有 4:2:0 档位。单独声明档位不会开启 4:4:4。

被控端通过 `vibe_server_set_desktop_media_capabilities` 的 `options` 位 24 或 `software_codecs` 位 8，分别声明已验证的硬件或软件 H.264 4:4:4 编码能力，同时须有 H.264 4:2:0 后备。引导目录把 4:4:4 作为独立的 `VideoFormatProfile`，复用 H.264 编码 ID，不占用实验位。只有启动视频、用户选择自动或 H.264、未请求 HDR 且双端档位都满足分辨率和帧率时才选择 4:4:4。扩展缺失、重复、格式不符或能力不足时，沿用原有 4:2:0 编码协商。没有共同格式时拒绝启动。

`StartSessionResponse.negotiated_video.chroma_subsampling` 取 1 或 3，分别表示桌面 4:2:0 或 4:4:4。主机和控制端根据应答填入计划位 57。4:4:4 会话关闭 VDP1 和计划低 8 位的优化，保留主机能力掩码和控制端偏好。分辨率重配、实验切换和原地重连保持原色度，失去相应能力时拒绝本次变更。下一次新建串流时重新协商。

**会话内切换**使用独立双向控制流。客户端序列化启动、分辨率重配和实验修改。所有消息包含会话标识及单调递增的请求序号。

| 帧 | Protobuf 字段 |
|---|---|
| `0x1F` 请求 | 1 会话 ID，2 请求序号，3 选项与动作位 |
| `0x20` 确认 | 1 会话 ID，2 请求序号，3 有效计划，4 媒体代次，5 是否启用 VDP1，6 是否需要新基准 |

- `nativeApplyExperiments(JI)J` 与 `vibe_client_apply_experiments` 接受相同参数。低 8 位为请求。普通修改只更新第 1、2、3、4、6 项。加 `0x100` 确认原地重连，可重新协商编码和第 5、7 项并强制提交新关键帧。其他高位禁止使用。侧栏的“保存并重连”总是附加 `0x100`。返回非负有效计划，失败为负。
- 仅当前有启动权限的媒体连接可提交修改。主机在帧间验证会话、序号和权限，涉及编码器变化时先准备候选，准备后再次验证。请求过期或准备失败保留原编码器。处理线程不在图像时间片内等待控制回复。控制流可以在换码时短暂停顿。
- 刷新时保留 QUIC、输入、显示器、显示倍率及会话 ID，切换媒体代次，清除过期的参考和局部更新，从可独立解码的关键帧开始。新关键帧可能比控制响应更早到达，清空旧帧时必须保留已经到达的新基准及其后续帧。重新挂接控制端输出前先更新解码格式和逆映射方式。

**网络统计**由 `nativeNetworkTiming(J)J` 从当前连接读取。高 32 位是 QUIC 平滑往返时间，低 32 位是媒体包间抖动，单位均为微秒。无会话返回 -1，低 32 位全 1 表示尚无有效抖动。音视频数据报共用序号，按相邻有效包的收发时间间隔之差取绝对值，以 1/16 权重平滑。跳号、重复和乱序不产生新样本，路径切换和重连清空旧值。连续两秒无有效时间差时显示缺样。该读数不要求开启额外的时间戳探针。

固定中心按轴处理。设逻辑长度为 N，边缘宽度 `m = 4 floor((3N + 20) / 40)`，编码长度 `C = N − m`。编码坐标 t 位于中心区 `[m/2, C − m/2]` 时对应原坐标 `t + m/2`。左侧令 `k = 2t/m`，对应原坐标 `m k (1.25 − 0.25 k²)`。右侧镜像。中心区保留原采样间距。先按逻辑画布计算留边或拉伸，再压缩，解码时先去除有效画面以外的硬件填充。该映射不随光标移动。

### 5.2 C ABI 结构体布局

下列结构体的字节数在 Rust 和 C++23 的 `vibe_quic_ffi.h` 中均有编译期断言。

| 序号 | 结构体 | 字节数 | 字段顺序和类型 |
| :---: | :--- | :---: | :--- |
| 1 | `VibeCAbrDecision` | **`44 B`** | `i32 state`, `u32 target_max_bitrate_kbps`, `u32 min_floor_bitrate_kbps`, `u32 recommended_encoder_bitrate_kbps`, `u32 single_frame_vbv_bytes`, `u8 recommended_fec_pct`, `u8 recovery_kind`, `u8 repair_ltr_slot`, `u8 next_ltr_mark_slot`, `u32 repair_ltr_frame_id`, `u32 observed_recv_rate_kbps`, `i32 trendline_slope_x1000`, `i32 gamma_x1000`, `u32 loss_permille` |
| 2 | `VibeCE2eDiagnostic` | **`48 B`** | `u32 frame_id`, `u32 host_capture_dur_us`, `u32 host_encode_queue_us`, `u32 host_encode_dur_us`, `u32 host_pacer_hold_us`, `u32 calibrated_net_flight_us`, `u32 net_jitter_above_min_us`, `u32 client_reassembly_us`, `u32 client_decode_queue_us`, `u32 client_decode_dur_us`, `u32 total_glass_to_glass_us`, `u8 bottleneck_origin`, `u8 reserved_pad[3]` |
| 3 | `VibeCUplinkMicInfo` | **`20 B`** | `u16 mic_seq`, `u8 bypass_host_software_aec`, `u8 has_matched_downlink_ref`, `u32 matched_downlink_ref_seq`, `u16 matched_downlink_rms_q15`, `u8 flags`, `u8 reserved_pad`, `u32 effective_filter_tail_us`, `u32 opus_len` |
| 4 | `VibeCServerInputEvent` | **`24 B`** | `u8 track_id`, `u8 pointer_flags`, `i16 wheel_v_120`, `i16 wheel_h_120`, `u16 edge_vk_code`, `i32 dx_or_abs_x`, `i32 dy_or_abs_y`, `u32 button_flags`, `u8 has_key_edge`, `u8 edge_is_down`, `u16 reserved_pad` |
| 5 | `VibeCServerGamepadEvent` | **`20 B`** | `u32 button_flags`, `i16 lx`, `i16 ly`, `i16 rx`, `i16 ry`, `u8 controller_id`, `u8 lt`, `u8 rt`, `u8 track_id`, `u32 reserved` |
| 6 | `VibeCReconfigureEvent` | **`40 B`** | `u32 width`, `u32 height`, `u32 fps_x100`, `u32 target_max_bitrate_kbps`, `u32 min_floor_bitrate_kbps`, `u32 codec`, `u32 bit_depth`, `u32 chroma_subsampling`, `u32 host_dpi_scale_percent`, `u8 track_id`, `u8 enable_hdr10`, `u8 refresh_tier`, `u8 reserved` |
| 7 | `VibeCImeEvent` | **`16 B`** | `u32 action`, `u32 track_id`, `i32 cursor_char_offset`, `u32 delete_before_chars` |
| 8 | `VibeCKeyStateSync` | **`20 B`** | `u32 track_id`, `u32 sync_seq`, `u8 all_keys_up`, `u8 reserved_pad[3]`, `u32 modifiers_mask`, `u32 pressed_vk_count` |
| 9 | `VibeCTouchContact` | **`40 B`** | `u32 pointer_id`, `u32 tool_type (1..=3)`, `u32 phase (1..=8)`, `f32 norm_x`, `f32 norm_y`, `f32 pressure`, `i32 tilt_x_deg`, `i32 tilt_y_deg`, `u32 twist_deg`, `u32 barrel_buttons`（注：Android JNI `nativeSendTouchBatchDirect` 独立使用 `16 B` 头 + `48 B * N` 含 `major/minor` 椭圆轴的 DirectBuffer 布局） |
| 10 | `VibeCTouchFrameInfo` | **`24 B`** | `u32 track_id`, `u32 frame_seq`, `u64 client_ts_us`, `u32 contact_count`, `u32 reserved_pad` |
| 11 | `VibeCIdleGateDecision` | **`16 B`** | `u8 phase (0..=3)`, `u8 should_encode_frame`, `u8 wakeup_from_deep_sleep`, `u8 force_ltr_repair_pto`, `u8 has_pto_ref_ltr_slot`, `u8 pto_ref_ltr_slot`, `u8 force_intra_fallback`, `u8 min_parity_shards`, `u32 anchor_still_frame_id`, `u32 latest_emitted_frame_id` |
| 12 | `VibeCRoiDirtyRect` | **`16 B`** | `u32 x`, `u32 y`, `u32 width`, `u32 height` |
| 13 | `VibeCSpsVuiLowLatencyParams` | **`8 B`** | `u8 bitstream_restriction_flag`, `u8 motion_vectors_over_pic_boundaries_flag`, `u8 max_bytes_per_pic_denom`, `u8 max_bits_per_mb_denom`, `u8 log2_max_mv_length_horizontal`, `u8 log2_max_mv_length_vertical`, `u8 num_reorder_frames (== 0)`, `u8 max_dec_frame_buffering` |
| 14 | `VibeCGamepadMotion` | **`24 B`** | `u64 timestamp_us`, `f32 x`, `f32 y`, `f32 z`, `u8 controller_id`, `u8 kind`, `u16 reserved` |
| 15 | `VibeCGamepadRumble` | **`8 B`** | `u16 low`, `u16 high`, `u16 duration_ms`, `u8 controller_id`, `u8 reserved` |
| 16 | `VibeDisplayScaleInfo` | **`28 B`** | `u32 current`, `u32 original`, `u32 maximum`, `u32 virtual_display`, `u32 output`, `u32 width`, `u32 height` |

### 5.3 跨语言常量

| 常量族 | 名称与数值 |
| :--- | :--- |
| **连接错误码与 Fake-IP / 合成网段（`4` 项）** | `CONNECT_ERR_SECURITY_PIN_REJECTED = -403`, `CONNECT_ERR_SELF_LOOPBACK = -409`, `CLASH_FAKE_IP_TUN_IPV4_PREFIX = 0xC6120000` (`198.18.0.0`), `CLASH_FAKE_IP_TUN_IPV4_MASK = 0xFFFE0000` (`/15`，排除 `198.19.254.0/24` 合成总线) |
| **细粒度设备能力权限位（`9` 项）** | `PERM_PRESENCE = 0x01`, `PERM_LAUNCH = 0x02`, `PERM_INPUT = 0x04`, `PERM_IME = 0x08`, `PERM_CLIPBOARD = 0x10`, `PERM_FILE = 0x20`, `0x40` 保留, `PERM_MIC_UPLINK = 0x80`, `PERM_ALL_DEFAULT = 0xBF` |
| **双轨视频标志位（`8` 项，`VIDEO_FLAG_*`）** | `KEYFRAME = 0x01`, `END_OF_FRAME = 0x02`, `PARITY_SHARD = 0x04`, `LTR_MARK = 0x08`, `LTR_REPAIR = 0x10`, `INTRA_REFRESH = 0x20`, `HAS_SIDEBAND_EXT = 0x40`, `DESKTOP_IDLE_WAKE = 0x80` |
| **上行麦克风标志位（`5` 项，`MIC_FLAG_*`）** | `CLIENT_HW_AEC_ACTIVE = 0x01`, `VAD_SPEECH = 0x02`, `OPUS_INBAND_FEC = 0x04`, `STEREO = 0x08`, **`CODEC_G711_VM = 0x10`** |
| **指针模式与键边沿标志位（`10` 项）** | `POINTER_MODE_CUMULATIVE_REL = 0x00`, `POINTER_MODE_ABSOLUTE = 0x01`, `POINTER_HAS_WHEEL_RX_RY = 0x02`; `KEY_EDGE_VK_MASK = 0x00FF`, `KEY_EDGE_EXTENDED_E0 = 0x0100`, `KEY_EDGE_PAUSE_E1 = 0x0200`, `LEGACY_MOONLIGHT_KEY_PREFIX = 0x8000`, `KEY_EDGE_CLEAN_HIGH_MASK = 0x8300`, `KEY_EDGE_PS2_EXTENDED_E0 = 0xE000`, `KEY_EDGE_PS2_PAUSE_E1 = 0xE100` |
| **IME 动作、触控工具与 8 态相位（`16` 项）** | `IME_ACTION_PREEDIT_COMPOSITION = 1`, `COMMIT_UTF8 = 2`, `DELETE_SURROUNDING = 3`, `CLEAR_COMPOSITION = 4`; `TOUCH_TOOL_FINGER = 1`, `PEN_STYLUS = 2`, `PEN_ERASER = 3`, `MAX_TOUCH_CONTACTS_PER_FRAME = 32`; `TOUCH_PHASE_DOWN = 1`, `MOVE = 2`, `UP = 3`, `HOVER = 4`, `CANCEL = 5`, `BUTTON_ONLY = 6`, `HOVER_LEAVE = 7`, `CANCEL_ALL = 8` |
| **控制流通知与硬件光标形状（`18` 项）** | `NOTICE_UPDATE_MAX_BITRATE = 1`, `DESKTOP_IDLE_STATE = 2`, `RELAY_CIRCUIT_TRIPPED = 3`, `PATH_MIGRATED = 4`, `CLIENT_TEARDOWN = 5`, `PRIVILEGE_DESKTOP_BLOCKED = 6`, **`SET_PRIVACY_CURTAIN = 7`**; `CURSOR_KIND_ARROW = 1`, `IBEAM = 2`, `HAND = 3`, `CROSSHAIR = 4`, `RESIZE_EW = 5`, `RESIZE_NS = 6`, `RESIZE_NWSE = 7`, `RESIZE_NESW = 8`, `WAIT = 9`, `HIDDEN = 10`, `CUSTOM_RGBA = 11` |

## 双端网络采样扩展

控制端在 `MediaCapabilityCatalog.extensions` 中声明可选的 `vsp.network-metrics.v1`。双方使用当前已认证、已获串流权限的连接。状态查询、文件连接和旧端不启动交换。默认关闭。启用后由被控端发起低优先级双向流，`0x29` 发送数值样本，`0x2A` 在同一流返回控制端数值样本。报文须匹配媒体会话和采样序号。再次连接不沿用前一会话的调试授权。具体字段见 [network_debug.rs](../core/easytier-v2.7.2/easytier-contrib/vibe-quic-core/src/network_debug.rs)。

每次只保留一个采样请求，等待上限 900 毫秒。正常每秒采样，初始与流量重新升高时短时改为 250 毫秒。任一端本地内存至多保留 120 行、128 KiB。桌面控制端的本地文件沿用已有的轮换策略。用 [数据口径](INPUT_DISPLAY_NETWORK.md#network-debug) 判断每项统计的时间窗口。采样序号对齐两端的观察区间，同帧探针仍按视频轨、媒体代次和帧号匹配，终点为画面提交。

直连读发送套接字的当前 TTL 或单播 Hop Limit，接收端只在调试采样窗口通过 [Linux 辅助数据](https://man7.org/linux/man-pages/man2/IP_RECVTTL.2const.html) 或 [Windows WSARecvMsg](https://learn.microsoft.com/en-us/windows/win32/api/mswsock/nc-mswsock-lpfn_wsarecvmsg) 尝试读取对端报文的剩余值。窥读不消耗原包，不修改默认 TTL。地址族不一致或剩余值超出范围时不给出估计。网络设备可以改写这些字段，结果只作诊断参考。

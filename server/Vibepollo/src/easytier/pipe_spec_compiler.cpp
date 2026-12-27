/**
 * @file src/easytier/pipe_spec_compiler.cpp
 * @brief Route A+ `EasyTierPipeSpecCompiler` 8-scheme endpoint validator, WHATWG octal/hex/dword
 *        IPv4 alias guard, structural empty-label/trailing-dot canonicalizer, and deterministic
 *        loopback, link-local, multicast/reserved, VSP/1 synthetic overlay (`fd56:5350:0100::/48`,
 *        `198.19.254.0/24`), NAT64 / IPv4-mapped / IPv4-compatible, and self-interface bootstrap
 *        peer stripping (< 640 lines).
 *
 * Self-Dial, Loopback, WHATWG Alias & Synthetic Overlay Invariants (`pipe_config.rs` & `EasyTierTomlBuilder.java` 1:1):
 *  1. Rejects IPv4 `127.0.0.0/8`, `0.0.0.0/8`, `169.254.0.0/16` link-local, `198.19.254.0/24` VSP/1
 *     in-process synthetic overlay bus (while allowing Clash/Mihomo `198.18.0.0/15` Fake-IP outside
 *     `198.19.254.0/24`), `224.0.0.0/3` multicast/Class-E reserved, leading-dot or `..` empty-label
 *     hosts (`203.0.113.10..`), all non-canonical WHATWG / POSIX `inet_aton` octal/hex/dword/shorthand
 *     IPv4 aliases (`0177.0.0.1`, `012.0.0.1`, `0x7f.0.0.1`, `0x7f000001`, `2130706433`, `127.1`),
 *     and trailing-dot `localhost.` / `127.0.0.1.`, while canonicalizing single trailing-dot unicast
 *     IPv4 peers (`udp://203.0.113.10.:11010` -> `udp://203.0.113.10:11010`).
 *  2. Parses full RFC 4291 IPv6 literals into 8x16-bit segments (`parse_ipv6_segments`) without
 *     stripping trailing dots from colon-bearing hosts, rejecting unspecified (`::`), loopback (`::1`),
 *     link-local (`fe80::/10`), multicast (`ff00::/8`), VSP/1 synthetic ULA (`fd56:5350:0100::/48`),
 *     malformed colon-bearing literals (`[::ffff:203.0.113.10.]`), and IPv4-mapped (`::ffff:0:0/96`),
 *     RFC 6052 NAT64 (`64:ff9b::/96`), or RFC 4291 IPv4-compatible (`::/96`) forbidden/self addresses.
 *  3. Enforces the 8-scheme Route A+ zero-TUN whitelist (`udp`, `tcp`, `ws`, `wss`, `http`, `https`,
 *     `txt`, `srv`), promotes schemeless `host[:port]` peers to `udp://`, normalizes portless
 *     `udp://`/`tcp://` peers to `:11010`, resolves default ports (`11010`, `80`, `443`, `0`), and
 *     strips any bootstrap URI matching `local_listen_port` on `self_hostname` or local NIC IPs.
 */
#include "peer_pipe_config_ast.h"

#include <algorithm>
#include <array>
#include <cctype>
#include <charconv>
#include <unordered_set>

#if defined(__unix__) || defined(__APPLE__)
  #if __has_include(<arpa/inet.h>) && __has_include(<ifaddrs.h>) && __has_include(<netinet/in.h>)
    #include <arpa/inet.h>
    #include <ifaddrs.h>
    #include <netinet/in.h>
    #define VIBE_HAS_POSIX_IFADDRS 1
  #endif
#endif

namespace vibe::easytier {

  namespace {

    std::string to_lower_ascii(std::string_view sv) {
      std::string out(sv);
      std::ranges::transform(out, out.begin(), [](unsigned char c) {
        return static_cast<char>(std::tolower(c));
      });
      return out;
    }

    constexpr bool is_ascii_ctl_or_space(char ch) noexcept {
      const auto u = static_cast<unsigned char>(ch);
      return u <= 0x20U || u == 0x7FU;
    }

    constexpr std::string_view strip_trailing_dots_sv(std::string_view sv) noexcept {
      while (!sv.empty() && sv.back() == '.') {
        sv.remove_suffix(1);
      }
      return sv;
    }

    constexpr std::string_view strip_non_ipv6_trailing_dots_sv(std::string_view sv) noexcept {
      return (sv.find(':') != std::string_view::npos) ? sv : strip_trailing_dots_sv(sv);
    }

    constexpr bool is_ascii_hex_digit(char c) noexcept {
      return (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f') || (c >= 'A' && c <= 'F');
    }

    constexpr bool is_valid_rfc3986_scheme(std::string_view scheme) noexcept {
      if (scheme.empty()) {
        return false;
      }
      const char f = scheme.front();
      if (!((f >= 'a' && f <= 'z') || (f >= 'A' && f <= 'Z'))) {
        return false;
      }
      for (std::size_t i = 1; i < scheme.size(); ++i) {
        const char c = scheme[i];
        const bool ok = (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') ||
                        (c >= '0' && c <= '9') || c == '+' || c == '-' || c == '.';
        if (!ok) {
          return false;
        }
      }
      return true;
    }

    constexpr std::optional<std::array<uint8_t, 4>> parse_ipv4_octets(std::string_view host) noexcept {
      std::array<uint8_t, 4> octets {};
      std::size_t pos = 0;
      for (int i = 0; i < 4; ++i) {
        const std::size_t dot = (i < 3) ? host.find('.', pos) : host.size();
        if (dot == std::string_view::npos || dot <= pos || (dot - pos) > 3) {
          return std::nullopt;
        }
        unsigned int val = 0;
        const auto sub = host.substr(pos, dot - pos);
        if (sub.size() > 1 && sub[0] == '0') {
          return std::nullopt;
        }
        auto [ptr, ec] = std::from_chars(sub.data(), sub.data() + sub.size(), val);
        if (ec != std::errc {} || ptr != sub.data() + sub.size() || val > 255) {
          return std::nullopt;
        }
        octets[i] = static_cast<uint8_t>(val);
        pos = dot + 1;
      }
      return octets;
    }

    constexpr bool is_decimal_or_hex_whatwg_token(std::string_view tok) noexcept {
      if (tok.empty()) {
        return false;
      }
      if (tok.size() >= 2 && tok[0] == '0' && (tok[1] == 'x' || tok[1] == 'X')) {
        for (std::size_t i = 2; i < tok.size(); ++i) {
          if (!is_ascii_hex_digit(tok[i])) {
            return false;
          }
        }
        return true;
      }
      for (char c : tok) {
        if (c < '0' || c > '9') {
          return false;
        }
      }
      return true;
    }

    /// Detects non-canonical WHATWG URL §3.5 / POSIX `inet_aton` IPv4 numeric aliases
    /// (`0177.0.0.1`, `012.0.0.1`, `0x7f.0.0.1`, `0x7f000001`, `2130706433`, `127.1`, `999.0.0.1`)
    /// in 1:1 parity with Android `NetHelper.isNonCanonicalWhatwgIpv4Alias` and Rust `net_policy.rs`.
    constexpr bool is_non_canonical_whatwg_ipv4_alias(std::string_view raw_host) noexcept {
      if (raw_host.find(':') != std::string_view::npos) {
        return false;
      }
      const std::string_view clean = strip_trailing_dots_sv(raw_host);
      if (clean.empty() || parse_ipv4_octets(clean).has_value()) {
        return false;
      }
      std::size_t parts = 1;
      std::size_t part_start = 0;
      for (std::size_t i = 0; i <= clean.size(); ++i) {
        if (i == clean.size() || clean[i] == '.') {
          if (i == part_start || parts > 4 ||
              !is_decimal_or_hex_whatwg_token(clean.substr(part_start, i - part_start))) {
            return false;
          }
          if (i < clean.size()) {
            ++parts;
            part_start = i + 1;
          }
        }
      }
      return true;
    }

    constexpr std::optional<std::size_t> parse_ipv6_hex_groups(
      std::string_view sv,
      std::array<uint16_t, 8> &out,
      std::size_t max_groups
    ) noexcept {
      if (sv.empty()) {
        return std::size_t {0};
      }
      std::size_t count = 0;
      std::size_t pos = 0;
      while (true) {
        if (count >= max_groups) {
          return std::nullopt;
        }
        const std::size_t colon = sv.find(':', pos);
        const std::string_view grp =
          (colon == std::string_view::npos) ? sv.substr(pos) : sv.substr(pos, colon - pos);
        if (grp.empty() || grp.size() > 4) {
          return std::nullopt;
        }
        unsigned int val = 0;
        auto [ptr, ec] = std::from_chars(grp.data(), grp.data() + grp.size(), val, 16);
        if (ec != std::errc {} || ptr != grp.data() + grp.size() || val > 0xFFFFU) {
          return std::nullopt;
        }
        out[count++] = static_cast<uint16_t>(val);
        if (colon == std::string_view::npos) {
          break;
        }
        pos = colon + 1;
      }
      return count;
    }

    constexpr std::optional<std::array<uint16_t, 8>> parse_ipv6_segments(std::string_view host) noexcept {
      if (host.find(':') == std::string_view::npos) {
        return std::nullopt;
      }
      bool has_v4_tail = false;
      uint16_t v4_hi = 0, v4_lo = 0;
      std::string_view hex_part = host;
      if (host.find('.') != std::string_view::npos) {
        const std::size_t last_colon = host.rfind(':');
        if (last_colon == std::string_view::npos) {
          return std::nullopt;
        }
        const auto tail_v4 = parse_ipv4_octets(host.substr(last_colon + 1));
        if (!tail_v4.has_value()) {
          return std::nullopt;
        }
        has_v4_tail = true;
        v4_hi = static_cast<uint16_t>((static_cast<uint16_t>((*tail_v4)[0]) << 8U) | (*tail_v4)[1]);
        v4_lo = static_cast<uint16_t>((static_cast<uint16_t>((*tail_v4)[2]) << 8U) | (*tail_v4)[3]);
        hex_part = (last_colon > 0 && host[last_colon - 1] == ':') ? host.substr(0, last_colon + 1) : host.substr(0, last_colon);
      }

      const std::size_t max_segs = has_v4_tail ? 6U : 8U;
      std::array<uint16_t, 8> segs {};
      const std::size_t dc = hex_part.find("::");
      if (dc == std::string_view::npos) {
        const auto n = parse_ipv6_hex_groups(hex_part, segs, max_segs);
        if (!n.has_value() || *n != max_segs) {
          return std::nullopt;
        }
      } else {
        std::array<uint16_t, 8> left {}, right {};
        const auto n_left = parse_ipv6_hex_groups(hex_part.substr(0, dc), left, max_segs);
        const auto n_right = parse_ipv6_hex_groups(hex_part.substr(dc + 2), right, max_segs);
        if (!n_left.has_value() || !n_right.has_value() || (*n_left + *n_right) >= max_segs) {
          return std::nullopt;
        }
        for (std::size_t i = 0; i < *n_left; ++i) {
          segs[i] = left[i];
        }
        for (std::size_t i = 0; i < *n_right; ++i) {
          segs[max_segs - *n_right + i] = right[i];
        }
      }
      if (has_v4_tail) {
        segs[6] = v4_hi;
        segs[7] = v4_lo;
      }
      return segs;
    }

    constexpr bool is_structurally_valid_clean_host(std::string_view host) noexcept {
      if (host.empty() || host.find_first_of("[]") != std::string_view::npos) {
        return false;
      }
      if (host.find(':') != std::string_view::npos) {
        return parse_ipv6_segments(host).has_value();
      }
      return host.front() != '.' && host.find("..") == std::string_view::npos;
    }

    constexpr std::optional<std::array<uint8_t, 4>> extract_embedded_ipv4(
      const std::array<uint16_t, 8> &s
    ) noexcept {
      const bool v4_mapped =
        (s[0] == 0 && s[1] == 0 && s[2] == 0 && s[3] == 0 && s[4] == 0 && s[5] == 0xFFFFU);
      const bool nat64 =
        (s[0] == 0x0064U && s[1] == 0xFF9BU && s[2] == 0 && s[3] == 0 && s[4] == 0 && s[5] == 0);
      const bool v4_compat =
        (s[0] == 0 && s[1] == 0 && s[2] == 0 && s[3] == 0 && s[4] == 0 && s[5] == 0 &&
         !(s[6] == 0 && s[7] <= 1U));
      if (!v4_mapped && !nat64 && !v4_compat) {
        return std::nullopt;
      }
      return std::array<uint8_t, 4> {
        static_cast<uint8_t>((s[6] >> 8U) & 0xFFU),
        static_cast<uint8_t>(s[6] & 0xFFU),
        static_cast<uint8_t>((s[7] >> 8U) & 0xFFU),
        static_cast<uint8_t>(s[7] & 0xFFU),
      };
    }

    constexpr bool is_forbidden_ipv4(const std::array<uint8_t, 4> &ip) noexcept {
      if (ip[0] == 127 || ip[0] == 0) {
        return true;
      }
      if (ip[0] == 169 && ip[1] == 254) {
        return true;
      }
      if (ip[0] == policy::kVspSyntheticOverlayIpv4Prefix[0] &&
          ip[1] == policy::kVspSyntheticOverlayIpv4Prefix[1] &&
          ip[2] == policy::kVspSyntheticOverlayIpv4Prefix[2]) {
        return true;
      }
      return ip[0] >= 224;
    }

    struct ParsedEndpointView {
      std::string scheme;
      std::string host;
      std::string userinfo;
      std::string suffix;
      uint16_t explicit_port = 0;
      uint16_t port = 0;
      bool had_ipv6_zone = false;
      bool unbracketed_ipv6 = false;
      bool malformed = false;
    };

    constexpr uint16_t default_port_for_scheme(std::string_view scheme) noexcept {
      if (scheme == "tcp" || scheme == "udp") {
        return policy::kDefaultEasyTierListenerPort;
      }
      if (scheme == "ws" || scheme == "http") {
        return policy::kDefaultWsBootstrapPort;
      }
      if (scheme == "wss" || scheme == "https") {
        return policy::kDefaultWssBootstrapPort;
      }
      return 0;
    }

    bool strip_ipv6_zone_and_verify(std::string &s, bool was_bracketed, bool &had_ipv6_zone) noexcept {
      if (const auto zone = s.find('%'); zone != std::string::npos) {
        if (zone == 0 || zone + 1 >= s.size()) {
          return false;
        }
        s.erase(zone);
        if (s.find(':') == std::string::npos) {
          return false;
        }
        had_ipv6_zone = true;
      }
      return !was_bracketed || (s.find(':') != std::string::npos);
    }

    ParsedEndpointView parse_endpoint_uri(std::string_view raw) noexcept {
      ParsedEndpointView out;
      std::string s = policy::trim_ascii_copy(raw);
      if (s.empty() || std::ranges::any_of(s, is_ascii_ctl_or_space)) {
        out.malformed = true;
        return out;
      }
      if (const auto scheme_pos = s.find("://"); scheme_pos != std::string::npos) {
        const std::string_view raw_scheme = std::string_view(s).substr(0, scheme_pos);
        if (!is_valid_rfc3986_scheme(raw_scheme)) {
          out.malformed = true;
          return out;
        }
        out.scheme = to_lower_ascii(raw_scheme);
        s.erase(0, scheme_pos + 3);
        if (s.empty()) {
          out.malformed = true;
          return out;
        }
      }

      if (policy::is_dns_discovery_pipe_scheme(out.scheme)) {
        while (!s.empty() && s.back() == '/') {
          s.pop_back();
        }
        if (s.empty() || s.find_first_of("/?#@") != std::string::npos) {
          out.malformed = true;
          return out;
        }
        bool was_bracketed = false;
        if (s.front() == '[') {
          if (s.back() != ']' || s.size() <= 2) {
            out.malformed = true;
            return out;
          }
          was_bracketed = true;
          s = s.substr(1, s.size() - 2);
        }
        if (!strip_ipv6_zone_and_verify(s, was_bracketed, out.had_ipv6_zone)) {
          out.malformed = true;
          return out;
        }
        out.unbracketed_ipv6 = !was_bracketed && (s.find(':') != std::string::npos);
        out.host = to_lower_ascii(s);
        out.malformed = !is_structurally_valid_clean_host(out.host);
        return out;
      }

      if (const auto slash_pos = s.find_first_of("/?#"); slash_pos != std::string::npos) {
        out.suffix = s.substr(slash_pos);
        s.erase(slash_pos);
      }
      if (const auto at_pos = s.rfind('@'); at_pos != std::string::npos) {
        out.userinfo = s.substr(0, at_pos + 1);
        s.erase(0, at_pos + 1);
      }

      bool was_bracketed = false;
      bool has_explicit_port = false;
      std::string port_str;
      if (!s.empty() && s.front() == '[') {
        const auto close = s.find(']');
        if (close == std::string::npos || close <= 1) {
          out.malformed = true;
          return out;
        }
        if (close + 1 < s.size()) {
          if (s[close + 1] != ':') {
            out.malformed = true;
            return out;
          }
          has_explicit_port = true;
          port_str = s.substr(close + 2);
        }
        was_bracketed = true;
        s = s.substr(1, close - 1);
      } else {
        if (s.find(']') != std::string::npos) {
          out.malformed = true;
          return out;
        }
        const auto first_colon = s.find(':');
        const auto last_colon = s.rfind(':');
        if (first_colon != std::string::npos && first_colon == last_colon) {
          has_explicit_port = true;
          port_str = s.substr(first_colon + 1);
          s.erase(first_colon);
        } else if (first_colon != std::string::npos) {
          out.unbracketed_ipv6 = true;
        }
      }
      if (!strip_ipv6_zone_and_verify(s, was_bracketed, out.had_ipv6_zone)) {
        out.malformed = true;
        return out;
      }
      out.host = to_lower_ascii(s);
      if (!is_structurally_valid_clean_host(out.host)) {
        out.malformed = true;
        return out;
      }

      if (has_explicit_port) {
        unsigned int parsed_port = 0;
        auto [ptr, ec] = std::from_chars(port_str.data(), port_str.data() + port_str.size(), parsed_port);
        if (port_str.empty() || ec != std::errc {} || ptr != port_str.data() + port_str.size() ||
            parsed_port < 1 || parsed_port > 65535) {
          out.malformed = true;
          return out;
        }
        out.explicit_port = static_cast<uint16_t>(parsed_port);
        out.port = out.explicit_port;
      }
      if (out.port == 0 && !out.scheme.empty()) {
        out.port = default_port_for_scheme(out.scheme);
      }
      return out;
    }

    std::string format_compiled_pipe_peer_uri(
      const std::string &original_trimmed,
      const ParsedEndpointView &ep
    ) {
      const bool needs_default_tcp_udp_port =
        (ep.scheme == "udp" || ep.scheme == "tcp") && ep.explicit_port == 0;
      const std::string_view dot_stripped_host = strip_non_ipv6_trailing_dots_sv(ep.host);
      const bool trailing_dot_ipv4 =
        (dot_stripped_host.size() < ep.host.size()) && parse_ipv4_octets(dot_stripped_host).has_value();
      const std::string_view effective_host =
        trailing_dot_ipv4 ? dot_stripped_host : std::string_view(ep.host);
      const bool is_v6 = effective_host.find(':') != std::string_view::npos;
      std::string out;
      out.reserve(original_trimmed.size() + 16);
      out.append(ep.scheme).append("://").append(ep.userinfo);
      if (is_v6) {
        out.push_back('[');
      }
      out.append(effective_host);
      if (is_v6) {
        out.push_back(']');
      }
      const uint16_t port_to_emit = needs_default_tcp_udp_port ? ep.port : ep.explicit_port;
      if (port_to_emit > 0) {
        out.push_back(':');
        out.append(std::to_string(port_to_emit));
      }
      if (ep.scheme == "ws" || ep.scheme == "wss" || ep.scheme == "http" || ep.scheme == "https") {
        out.append(ep.suffix);
      }
      return out;
    }

    constexpr std::string_view strip_cidr_bracket_and_zone_sv(std::string_view raw) noexcept {
      const auto slash = raw.find('/');
      std::string_view sv = policy::trim_ascii_sv(slash == std::string_view::npos ? raw : raw.substr(0, slash));
      if (sv.size() > 2 && sv.front() == '[' && sv.back() == ']') {
        sv = sv.substr(1, sv.size() - 2);
      }
      if (const auto zone = sv.find('%'); zone != std::string_view::npos) {
        sv = sv.substr(0, zone);
      }
      return sv;
    }

    std::string canonical_ip_key(std::string_view lowered_host) {
      const std::string_view clean = strip_non_ipv6_trailing_dots_sv(lowered_host);
      if (const auto v4 = parse_ipv4_octets(clean)) {
        return std::to_string((*v4)[0]) + "." + std::to_string((*v4)[1]) + "." +
               std::to_string((*v4)[2]) + "." + std::to_string((*v4)[3]);
      }
      if (const auto v6 = parse_ipv6_segments(clean)) {
        if (const auto emb = extract_embedded_ipv4(*v6)) {
          return std::to_string((*emb)[0]) + "." + std::to_string((*emb)[1]) + "." +
                 std::to_string((*emb)[2]) + "." + std::to_string((*emb)[3]);
        }
        std::string key = "v6";
        for (uint16_t w : *v6) {
          key.push_back(':');
          key.append(std::to_string(w));
        }
        return key;
      }
      return std::string(clean);
    }

    std::unordered_set<std::string> collect_host_interface_ips(const std::vector<std::string> &extra_ips) {
      std::unordered_set<std::string> ips;
      for (const auto &raw_ip : extra_ips) {
        const auto cleaned = to_lower_ascii(strip_cidr_bracket_and_zone_sv(raw_ip));
        if (!cleaned.empty()) {
          ips.insert(canonical_ip_key(cleaned));
        }
      }
#if defined(VIBE_HAS_POSIX_IFADDRS)
      struct ifaddrs *ifaddr = nullptr;
      if (::getifaddrs(&ifaddr) == 0 && ifaddr != nullptr) {
        char addr_buf[INET6_ADDRSTRLEN] {};
        for (struct ifaddrs *ifa = ifaddr; ifa != nullptr; ifa = ifa->ifa_next) {
          if (ifa->ifa_addr == nullptr) {
            continue;
          }
          const int fam = ifa->ifa_addr->sa_family;
          if (fam == AF_INET) {
            const auto *sin = reinterpret_cast<const struct sockaddr_in *>(ifa->ifa_addr);
            if (::inet_ntop(AF_INET, &sin->sin_addr, addr_buf, sizeof(addr_buf)) != nullptr) {
              ips.insert(canonical_ip_key(to_lower_ascii(addr_buf)));
            }
          } else if (fam == AF_INET6) {
            const auto *sin6 = reinterpret_cast<const struct sockaddr_in6 *>(ifa->ifa_addr);
            if (::inet_ntop(AF_INET6, &sin6->sin6_addr, addr_buf, sizeof(addr_buf)) != nullptr) {
              ips.insert(canonical_ip_key(to_lower_ascii(addr_buf)));
            }
          }
        }
        ::freeifaddrs(ifaddr);
      }
#endif
      return ips;
    }

  }  // namespace

  bool EasyTierPipeSpecCompiler::is_forbidden_loopback_or_self_host(
    std::string_view host_or_authority,
    std::string_view self_ip_or_host
  ) noexcept {
    const ParsedEndpointView parsed = parse_endpoint_uri(host_or_authority);
    if (parsed.malformed) {
      return true;
    }
    const std::string_view host = strip_non_ipv6_trailing_dots_sv(parsed.host);
    if (host.empty() || host == "localhost" || host.ends_with(".localhost")) {
      return true;
    }
    const std::string self_raw = to_lower_ascii(strip_cidr_bracket_and_zone_sv(self_ip_or_host));
    const std::string_view self_target = strip_non_ipv6_trailing_dots_sv(self_raw);
    if (!self_target.empty() && host == self_target) {
      return true;
    }
    if (is_non_canonical_whatwg_ipv4_alias(host)) {
      return true;
    }
    if (const auto v4 = parse_ipv4_octets(host)) {
      return is_forbidden_ipv4(*v4);
    }
    if (const auto v6 = parse_ipv6_segments(host)) {
      const auto &s = *v6;
      if (s[0] == 0 && s[1] == 0 && s[2] == 0 && s[3] == 0 &&
          s[4] == 0 && s[5] == 0 && s[6] == 0 && s[7] <= 1U) {
        return true;
      }
      if ((s[0] & 0xFFC0U) == 0xFE80U || (s[0] & 0xFF00U) == 0xFF00U) {
        return true;
      }
      if (s[0] == policy::kVspSyntheticUlaSeg0 &&
          s[1] == policy::kVspSyntheticUlaSeg1 &&
          s[2] == policy::kVspSyntheticUlaSeg2) {
        return true;
      }
      if (const auto emb_v4 = extract_embedded_ipv4(s)) {
        if (is_forbidden_ipv4(*emb_v4)) {
          return true;
        }
        if (!self_target.empty()) {
          if (const auto self_v4 = parse_ipv4_octets(self_target); self_v4.has_value() && *emb_v4 == *self_v4) {
            return true;
          }
        }
      }
      if (!self_target.empty()) {
        if (const auto self_v6 = parse_ipv6_segments(self_target); self_v6.has_value() && s == *self_v6) {
          return true;
        }
      }
      return false;
    }
    return host.find(':') != std::string_view::npos;
  }

  bool EasyTierPipeSpecCompiler::is_forbidden_loopback_or_self_endpoint(
    std::string_view endpoint_uri,
    uint16_t local_listen_port,
    std::string_view self_hostname,
    const std::vector<std::string> &known_local_ips
  ) noexcept {
    if (is_forbidden_loopback_or_self_host(endpoint_uri)) {
      return true;
    }
    if (local_listen_port == 0) {
      return false;
    }
    const ParsedEndpointView parsed = parse_endpoint_uri(endpoint_uri);
    const uint16_t effective_port =
      (parsed.port != 0) ? parsed.port : (parsed.scheme.empty() ? policy::kDefaultEasyTierListenerPort : uint16_t {0});
    if (effective_port != local_listen_port) {
      return false;
    }
    const std::string self_raw = to_lower_ascii(policy::trim_ascii_sv(self_hostname));
    const std::string_view norm_self_host = strip_non_ipv6_trailing_dots_sv(self_raw);
    const std::string_view clean_host = strip_non_ipv6_trailing_dots_sv(parsed.host);
    if (!norm_self_host.empty() && clean_host == norm_self_host) {
      return true;
    }
    try {
      if (collect_host_interface_ips(known_local_ips).contains(canonical_ip_key(clean_host))) {
        return true;
      }
    } catch (...) {
    }
    return false;
  }

  std::optional<EasyTierCompileResult> EasyTierPipeSpecCompiler::compile(
    const EasyTierHostConfig &cfg,
    std::string *out_error
  ) {
    const std::string_view net_name = policy::trim_ascii_sv(cfg.network_name);
    if (net_name.empty()) {
      if (out_error != nullptr) {
        *out_error = "easytier_network_name must not be empty when EasyTier is enabled";
      }
      return std::nullopt;
    }

    EasyTierCompileResult res;
    const std::string_view inst = policy::trim_ascii_sv(cfg.instance_name);
    const std::string_view host = policy::trim_ascii_sv(cfg.hostname);
    res.spec.instance_name = std::string(inst.empty() ? policy::kDefaultEasyTierInstanceName : inst);
    res.spec.hostname = std::string(host.empty() ? policy::kDefaultEasyTierHostname : host);
    res.spec.network_name = std::string(net_name);
    res.spec.network_secret = policy::trim_ascii_copy(cfg.network_secret);
    res.spec.listen_port =
      cfg.listener_port > 0 ? cfg.listener_port : policy::kDefaultEasyTierListenerPort;
    res.spec.enable_ipv6 = cfg.enable_ipv6;
    res.spec.enable_upnp = cfg.enable_upnp;
    res.spec.need_p2p = cfg.need_p2p;
    res.spec.sym_hole_punching = cfg.sym_hole_punching;
    res.spec.latency_first = cfg.latency_first;
    res.spec.strict_p2p_only = cfg.p2p_only;

    const auto local_ips = collect_host_interface_ips(cfg.known_local_ips);
    const std::string self_raw = to_lower_ascii(res.spec.hostname);
    const std::string_view norm_self_host = strip_non_ipv6_trailing_dots_sv(self_raw);
    std::unordered_set<std::string> seen_peers;

    for (const auto &peer_raw : cfg.peers) {
      std::string uri = policy::trim_ascii_copy(peer_raw);
      if (uri.empty()) {
        continue;
      }
      ParsedEndpointView parsed = parse_endpoint_uri(uri);
      if (!parsed.malformed && parsed.scheme.empty()) {
        uri = std::string(policy::kDefaultEasyTierPeerScheme) + "://" + uri;
        parsed = parse_endpoint_uri(uri);
      }
      const bool valid_scheme =
        !parsed.malformed && policy::is_supported_easytier_pipe_scheme(parsed.scheme);
      const bool missing_required_port =
        valid_scheme && !policy::is_dns_discovery_pipe_scheme(parsed.scheme) &&
        (parsed.port == 0 ||
         (parsed.unbracketed_ipv6 && parsed.scheme != "udp" && parsed.scheme != "tcp"));
      const std::string_view clean_host = strip_non_ipv6_trailing_dots_sv(parsed.host);
      const bool self_listen_loop =
        valid_scheme && (parsed.port == res.spec.listen_port) &&
        ((!norm_self_host.empty() && clean_host == norm_self_host) ||
         local_ips.contains(canonical_ip_key(clean_host)));
      if (!valid_scheme || missing_required_port ||
          is_forbidden_loopback_or_self_host(uri) || self_listen_loop) {
        ++res.stripped_loopback_peers;
        continue;
      }
      std::string normalized = format_compiled_pipe_peer_uri(uri, parsed);
      const bool matches_relay =
        !cfg.p2p_only &&
        (std::find(cfg.relay_peers.begin(), cfg.relay_peers.end(), peer_raw) != cfg.relay_peers.end() ||
         std::find(cfg.relay_peers.begin(), cfg.relay_peers.end(), normalized) != cfg.relay_peers.end());
      if (matches_relay &&
          std::find(res.spec.relay_peers.begin(), res.spec.relay_peers.end(), normalized) ==
            res.spec.relay_peers.end()) {
        res.spec.relay_peers.push_back(normalized);
      }
      if (seen_peers.insert(normalized).second) {
        res.spec.bootstrap_peers.push_back(std::move(normalized));
      }
    }

    res.pipe_json = serialize_peer_pipe_config_json(res.spec);
    return res;
  }

  std::optional<std::string> EasyTierPipeSpecCompiler::compile_pipe_json(
    const EasyTierHostConfig &cfg,
    std::string *out_error,
    std::size_t *out_stripped_loopback_peers
  ) {
    auto compiled = compile(cfg, out_error);
    if (!compiled.has_value()) {
      return std::nullopt;
    }
    if (out_stripped_loopback_peers != nullptr) {
      *out_stripped_loopback_peers = compiled->stripped_loopback_peers;
    }
    return std::move(compiled->pipe_json);
  }

}  // namespace vibe::easytier

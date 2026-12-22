package com.limelight.utils;

import android.content.Context;
import android.net.ConnectivityManager;
import android.net.LinkProperties;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.net.NetworkInfo;
import android.os.Build;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import java.net.Inet4Address;
import java.net.InetAddress;
import java.net.InterfaceAddress;
import java.net.NetworkInterface;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.Locale;

/**
 * Zero-DNS, allocation-conscious IPv4/IPv6 literal parser, active-subnet classifier,
 * {@link LinkProperties} DNS extractor, and hex/SHA-256 codec shared across VSP/1, EasyTier,
 * and legacy {@code NvHTTP}/{@code NvConnection} networking layers.
 */
public final class NetHelper {
    private static final char[] HEX_LOWER = "0123456789abcdef".toCharArray();
    private static final char[] HEX_UPPER = "0123456789ABCDEF".toCharArray();

    private NetHelper() {
    }

    public static boolean isActiveNetworkVpn(Context context) {
        ConnectivityManager connMgr = (ConnectivityManager) context.getSystemService(Context.CONNECTIVITY_SERVICE);
        if (connMgr == null) {
            return false;
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            Network activeNetwork = connMgr.getActiveNetwork();
            if (activeNetwork != null) {
                NetworkCapabilities netCaps = connMgr.getNetworkCapabilities(activeNetwork);
                if (netCaps != null) {
                    return netCaps.hasTransport(NetworkCapabilities.TRANSPORT_VPN)
                            || !netCaps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN);
                }
            }
        } else {
            NetworkInfo activeNetworkInfo = connMgr.getActiveNetworkInfo();
            if (activeNetworkInfo != null) {
                return activeNetworkInfo.getType() == ConnectivityManager.TYPE_VPN;
            }
        }
        return false;
    }

    /**
     * Extracts non-empty numeric DNS server strings from an Android {@link LinkProperties} snapshot.
     * Shared between {@code EasyTierController} and {@code NetworkHandoverCoordinator} so underlay
     * DNS updates follow a single canonical extraction path.
     */
    @NonNull
    public static List<String> extractDnsServers(@Nullable LinkProperties lp) {
        if (lp == null) {
            return Collections.emptyList();
        }
        List<InetAddress> dnsList = lp.getDnsServers();
        if (dnsList == null || dnsList.isEmpty()) {
            return Collections.emptyList();
        }
        List<String> dnsIps = new ArrayList<>(dnsList.size());
        for (InetAddress addr : dnsList) {
            if (addr != null) {
                String hostAddr = addr.getHostAddress();
                if (hostAddr != null && !hostAddr.isEmpty()) {
                    dnsIps.add(hostAddr);
                }
            }
        }
        return dnsIps;
    }

    /**
     * Strips trailing root-zone dots ({@code '.'}) from an extracted hostname or IPv4 literal in
     * 1:1 parity with Rust {@code pipe_config.rs} ({@code trim_end_matches('.')}) and C++23
     * {@code pipe_spec_compiler.cpp::strip_trailing_dots_sv}.
     */
    @NonNull
    public static String stripTrailingDots(@Nullable String raw) {
        if (raw == null || raw.isEmpty()) {
            return "";
        }
        int end = raw.length();
        while (end > 0 && raw.charAt(end - 1) == '.') {
            end--;
        }
        return end == raw.length() ? raw : raw.substring(0, end);
    }

    /**
     * Zero-regex, zero-DNS strict RFC 3986 / RFC 6943 unsigned 32-bit IPv4 parser.
     * Rejects ambiguous multi-digit leading-zero octets (e.g. {@code 0177.0.0.1}, {@code 012.0.0.1})
     * in 1:1 parity with Rust {@code std::net::Ipv4Addr::from_str} and C++23 {@code parse_ipv4_octets}.
     *
     * @return unsigned 32-bit big-endian IPv4 in {@code [0, 0xFFFFFFFFL]}, or {@code -1L} if invalid.
     */
    public static long parseIpv4ToLong(@Nullable CharSequence raw) {
        if (raw == null) {
            return -1L;
        }
        int start = 0;
        int end = raw.length();
        while (start < end && raw.charAt(start) <= ' ') start++;
        while (end > start && raw.charAt(end - 1) <= ' ') end--;
        if (end - start < 7 || end - start > 15) {
            return -1L;
        }

        long acc = 0L;
        int octet = 0;
        int digits = 0;
        int dots = 0;
        for (int i = start; i < end; i++) {
            char c = raw.charAt(i);
            if (c >= '0' && c <= '9') {
                if (digits >= 3 || (digits > 0 && octet == 0)) {
                    return -1L;
                }
                octet = octet * 10 + (c - '0');
                if (octet > 255) {
                    return -1L;
                }
                digits++;
            } else if (c == '.') {
                if (digits == 0 || dots >= 3) {
                    return -1L;
                }
                acc = (acc << 8) | octet;
                octet = 0;
                digits = 0;
                dots++;
            } else {
                return -1L;
            }
        }
        if (dots != 3 || digits == 0) {
            return -1L;
        }
        return (acc << 8) | octet;
    }

    /**
     * Detects non-canonical WHATWG URL &sect;3.5 / POSIX {@code inet_aton} IPv4 numeric aliases
     * (leading-zero octal {@code 0177.0.0.1}, {@code 012.0.0.1}, hex {@code 0x7f.0.0.1},
     * 32-bit dword/hex {@code 2130706433}, {@code 0x7f000001}, or shorthand {@code 127.1})
     * as well as out-of-range numeric dotted quads that fail strict {@link #parseIpv4ToLong(CharSequence)},
     * ensuring they never masquerade as DNS hostnames or reach WHATWG {@code url::Url::parse}.
     */
    public static boolean isNonCanonicalWhatwgIpv4Alias(@Nullable String rawHost) {
        String clean = stripBracketsAndZone(rawHost);
        if (clean == null || clean.indexOf(':') >= 0) {
            return false;
        }
        clean = stripTrailingDots(clean);
        if (clean.isEmpty() || parseIpv4ToLong(clean) >= 0L) {
            return false;
        }
        int parts = 1;
        int partStart = 0;
        int len = clean.length();
        for (int i = 0; i <= len; i++) {
            if (i == len || clean.charAt(i) == '.') {
                if (i == partStart || parts > 4 || !isDecimalOrHexWhatwgToken(clean, partStart, i)) {
                    return false;
                }
                if (i < len) {
                    parts++;
                    partStart = i + 1;
                }
            }
        }
        return true;
    }

    private static boolean isDecimalOrHexWhatwgToken(@NonNull String s, int start, int end) {
        int tokenLen = end - start;
        if (tokenLen >= 2 && s.charAt(start) == '0'
                && (s.charAt(start + 1) == 'x' || s.charAt(start + 1) == 'X')) {
            for (int i = start + 2; i < end; i++) {
                if (Character.digit(s.charAt(i), 16) < 0) {
                    return false;
                }
            }
            return true;
        }
        for (int i = start; i < end; i++) {
            char c = s.charAt(i);
            if (c < '0' || c > '9') {
                return false;
            }
        }
        return true;
    }

    public static boolean isLinkLocalIpv4Long(long ipv4) {
        if (ipv4 < 0L || ipv4 > 0xFFFFFFFFL) {
            return false;
        }
        int a = (int) ((ipv4 >>> 24) & 0xFF);
        int b = (int) ((ipv4 >>> 16) & 0xFF);
        return a == 169 && b == 254;
    }

    public static boolean isUnicastIpv4Long(long ipv4) {
        if (ipv4 < 0L || ipv4 > 0xFFFFFFFFL) {
            return false;
        }
        int firstOctet = (int) ((ipv4 >>> 24) & 0xFF);
        return firstOctet != 0
                && firstOctet != 127
                && firstOctet < 224
                && !isLinkLocalIpv4Long(ipv4)
                && ipv4 != 0xFFFFFFFFL;
    }

    @NonNull
    public static String formatIpv4FromLong(long ipv4) {
        return ((ipv4 >>> 24) & 0xFF) + "."
                + ((ipv4 >>> 16) & 0xFF) + "."
                + ((ipv4 >>> 8) & 0xFF) + "."
                + (ipv4 & 0xFF);
    }

    @Nullable
    public static String normalizeUnicastIpv4(@Nullable CharSequence raw) {
        if (raw == null) {
            return null;
        }
        String s = raw.toString().trim();
        if (s.isEmpty()) {
            return null;
        }
        int slashIdx = s.indexOf('/');
        if (slashIdx == 0) {
            return null;
        }
        CharSequence ipSlice = slashIdx > 0 ? s.subSequence(0, slashIdx) : s;
        long parsed = parseIpv4ToLong(ipSlice);
        if (!isUnicastIpv4Long(parsed)) {
            return null;
        }
        return formatIpv4FromLong(parsed);
    }

    /**
     * Zero-DNS pure RFC 4291 IPv6 literal parser (supports {@code ::} compression and IPv4-embedded suffix).
     */
    @Nullable
    public static byte[] parseIpv6To16Bytes(@Nullable String rawHost) {
        String s = stripBracketsAndZone(rawHost);
        if (s == null || s.length() < 2 || s.indexOf(':') < 0) {
            return null;
        }
        byte[] out = new byte[16];
        int len = s.length();
        int i = 0;
        int headBytes = 0;
        int compressAt = -1;

        if (s.charAt(0) == ':') {
            if (len < 2 || s.charAt(1) != ':') {
                return null;
            }
            compressAt = 0;
            i = 2;
        }

        byte[] tailBuf = new byte[16];
        int tailBytes = 0;

        while (i < len) {
            int tokenStart = i;
            boolean sawDot = false;
            while (i < len) {
                char c = s.charAt(i);
                if (c == ':') {
                    break;
                }
                if (c == '.') {
                    sawDot = true;
                }
                i++;
            }
            int tokenLen = i - tokenStart;
            if (sawDot) {
                if (i != len) {
                    return null;
                }
                long v4 = parseIpv4ToLong(s.subSequence(tokenStart, i));
                if (v4 < 0L) {
                    return null;
                }
                if (compressAt < 0) {
                    if (headBytes + 4 > 16) return null;
                    writeIpv4BigEndian(out, headBytes, v4);
                    headBytes += 4;
                } else {
                    if (headBytes + tailBytes + 4 > 14) return null;
                    writeIpv4BigEndian(tailBuf, tailBytes, v4);
                    tailBytes += 4;
                }
                break;
            }

            if (tokenLen == 0 || tokenLen > 4) {
                return null;
            }
            int word = 0;
            for (int k = tokenStart; k < i; k++) {
                int hex = Character.digit(s.charAt(k), 16);
                if (hex < 0) {
                    return null;
                }
                word = (word << 4) | hex;
            }
            if (compressAt < 0) {
                if (headBytes + 2 > 16) return null;
                out[headBytes++] = (byte) ((word >>> 8) & 0xFF);
                out[headBytes++] = (byte) (word & 0xFF);
            } else {
                if (headBytes + tailBytes + 2 > 14) return null;
                tailBuf[tailBytes++] = (byte) ((word >>> 8) & 0xFF);
                tailBuf[tailBytes++] = (byte) (word & 0xFF);
            }

            if (i < len) {
                i++;
                if (i < len && s.charAt(i) == ':') {
                    if (compressAt >= 0) {
                        return null;
                    }
                    compressAt = headBytes;
                    i++;
                } else if (i == len) {
                    return null;
                }
            }
        }

        if (compressAt < 0) {
            return headBytes == 16 ? out : null;
        }
        if (headBytes + tailBytes >= 16) {
            return null;
        }
        System.arraycopy(tailBuf, 0, out, 16 - tailBytes, tailBytes);
        return out;
    }

    private static void writeIpv4BigEndian(@NonNull byte[] dst, int offset, long ipv4) {
        dst[offset] = (byte) ((ipv4 >>> 24) & 0xFF);
        dst[offset + 1] = (byte) ((ipv4 >>> 16) & 0xFF);
        dst[offset + 2] = (byte) ((ipv4 >>> 8) & 0xFF);
        dst[offset + 3] = (byte) (ipv4 & 0xFF);
    }

    @Nullable
    public static String stripBracketsAndZone(@Nullable String rawHost) {
        if (rawHost == null) {
            return null;
        }
        String s = rawHost.trim();
        if (s.isEmpty()) {
            return null;
        }
        if (s.startsWith("[") && s.endsWith("]") && s.length() > 2) {
            s = s.substring(1, s.length() - 1).trim();
        }
        int pct = s.indexOf('%');
        if (pct > 0) {
            s = s.substring(0, pct);
        } else if (pct == 0) {
            return null;
        }
        return s.isEmpty() ? null : s;
    }

    /**
     * Extracts canonical dotted-quad IPv4 from plain IPv4, IPv4-mapped IPv6 ({@code ::ffff:a.b.c.d}),
     * well-known NAT64 ({@code 64:ff9b::a.b.c.d}), or deprecated IPv4-compatible IPv6 ({@code ::a.b.c.d}).
     */
    @Nullable
    public static String extractCanonicalIpv4FromHost(@Nullable String rawHost) {
        String clean = stripBracketsAndZone(rawHost);
        if (clean == null) {
            return null;
        }
        long directV4 = parseIpv4ToLong(clean);
        if (directV4 >= 0L) {
            return formatIpv4FromLong(directV4);
        }
        byte[] v6 = parseIpv6To16Bytes(clean);
        if (v6 == null) {
            return null;
        }
        boolean first10Zero = true;
        for (int i = 0; i < 10; i++) {
            if (v6[i] != 0) {
                first10Zero = false;
                break;
            }
        }
        if (first10Zero) {
            if ((v6[10] & 0xFF) == 0xFF && (v6[11] & 0xFF) == 0xFF) {
                return formatIpv4BytesAt(v6, 12);
            }
            if (v6[10] == 0 && v6[11] == 0) {
                long tail = unsignedIpv4At(v6, 12);
                if (tail > 1L) {
                    return formatIpv4FromLong(tail);
                }
            }
        }
        if ((v6[0] & 0xFF) == 0x00 && (v6[1] & 0xFF) == 0x64
                && (v6[2] & 0xFF) == 0xFF && (v6[3] & 0xFF) == 0x9B) {
            boolean midZero = true;
            for (int i = 4; i < 12; i++) {
                if (v6[i] != 0) {
                    midZero = false;
                    break;
                }
            }
            if (midZero) {
                return formatIpv4BytesAt(v6, 12);
            }
        }
        return null;
    }

    /**
     * Canonicalizes an IPv4/IPv6 literal (optionally carrying brackets, {@code %zone}, trailing
     * root-zone dots on IPv4, {@code /prefix} CIDR suffix, or IPv4-mapped / NAT64 embedding) into a
     * unique zero-DNS comparison key ({@code "a.b.c.d"} for IPv4, 32-char lowercase hex for IPv6,
     * or {@code null} for non-IP hostnames).
     */
    @Nullable
    public static String canonicalizeIpLiteralKey(@Nullable String rawHostOrCidr) {
        if (rawHostOrCidr == null) {
            return null;
        }
        String trimmed = rawHostOrCidr.trim();
        int slash = trimmed.indexOf('/');
        if (slash == 0) {
            return null;
        }
        String hostPart = slash > 0 ? trimmed.substring(0, slash).trim() : trimmed;
        String clean = stripBracketsAndZone(hostPart);
        if (clean == null) {
            return null;
        }
        String target = clean.indexOf(':') < 0 ? stripTrailingDots(clean) : clean;
        if (target.isEmpty()) {
            return null;
        }
        String v4 = extractCanonicalIpv4FromHost(target);
        if (v4 != null) {
            return v4;
        }
        byte[] v6 = parseIpv6To16Bytes(target);
        return v6 != null ? bytesToHex(v6, false) : null;
    }

    private static long unsignedIpv4At(@NonNull byte[] b, int offset) {
        return ((long) (b[offset] & 0xFF) << 24)
                | ((long) (b[offset + 1] & 0xFF) << 16)
                | ((long) (b[offset + 2] & 0xFF) << 8)
                | (long) (b[offset + 3] & 0xFF);
    }

    @NonNull
    private static String formatIpv4BytesAt(@NonNull byte[] b, int offset) {
        return formatIpv4FromLong(unsignedIpv4At(b, offset));
    }

    public static boolean isNumericIpLiteral(@Nullable String host) {
        String clean = stripBracketsAndZone(host);
        if (clean == null) {
            return false;
        }
        return parseIpv4ToLong(clean) >= 0L || parseIpv6To16Bytes(clean) != null;
    }

    /**
     * Zero-DNS check returning {@code true} for {@code localhost}, {@code .localhost}, trailing-dot
     * IPv4/hostname variants (e.g. {@code 127.0.0.1.}, {@code localhost.}), IPv4/IPv6 loopback
     * ({@code 127.0.0.0/8}, {@code ::1}), unspecified ({@code 0.0.0.0/8}, {@code ::}), link-local
     * ({@code 169.254.0.0/16}, {@code fe80::/10}), multicast/Class-E ({@code >= 224.0.0.0},
     * {@code ff00::/8}), NAT64/IPv4-mapped encodings of any non-unicast IPv4 address, malformed
     * colon-bearing hosts, and non-canonical WHATWG/POSIX octal/hex/dword IPv4 aliases.
     */
    public static boolean isLoopbackOrUnspecifiedOrMulticastHost(@Nullable String rawHost) {
        String clean = stripBracketsAndZone(rawHost);
        if (clean == null) {
            return true;
        }
        String lower = stripTrailingDots(clean.toLowerCase(Locale.US));
        if (lower.isEmpty() || "localhost".equals(lower) || lower.endsWith(".localhost")) {
            return true;
        }
        if (isNonCanonicalWhatwgIpv4Alias(lower)) {
            return true;
        }
        String canonicalV4 = extractCanonicalIpv4FromHost(lower);
        if (canonicalV4 != null) {
            long v4 = parseIpv4ToLong(canonicalV4);
            return !isUnicastIpv4Long(v4);
        }
        byte[] v6 = parseIpv6To16Bytes(lower);
        if (v6 != null) {
            int b0 = v6[0] & 0xFF;
            int b1 = v6[1] & 0xFF;
            if (b0 == 0xFF) {
                return true; // ff00::/8 multicast
            }
            if (b0 == 0xFE && (b1 & 0xC0) == 0x80) {
                return true; // fe80::/10 link-local
            }
            boolean first15Zero = true;
            for (int i = 0; i < 15; i++) {
                if (v6[i] != 0) {
                    first15Zero = false;
                    break;
                }
            }
            if (first15Zero) {
                int b15 = v6[15] & 0xFF;
                if (b15 == 0 || b15 == 1) {
                    return true;
                }
            }
            return false;
        }
        return lower.indexOf(':') >= 0;
    }

    public static boolean isPrivateOrCgnatIpv4(@Nullable String ipv4) {
        long ip = parseIpv4ToLong(ipv4);
        if (ip < 0L) {
            return false;
        }
        int a = (int) ((ip >>> 24) & 0xFF);
        int b = (int) ((ip >>> 16) & 0xFF);
        return a == 10
                || (a == 100 && b >= 64 && b <= 127)
                || (a == 172 && b >= 16 && b <= 31)
                || (a == 192 && b == 168);
    }

    public static boolean isSiteLocalIpv4Long(long ip) {
        if (ip < 0L) {
            return false;
        }
        int a = (int) ((ip >>> 24) & 0xFF);
        int b = (int) ((ip >>> 16) & 0xFF);
        return a == 10
                || (a == 172 && b >= 16 && b <= 31)
                || (a == 192 && b == 168);
    }

    public static int ipv4PrefixMask(int prefixLen) {
        if (prefixLen <= 0) {
            return 0;
        }
        if (prefixLen >= 32) {
            return -1;
        }
        return ~0 << (32 - prefixLen);
    }

    public static int ipv4BytesToInt(@NonNull byte[] b) {
        return ((b[0] & 0xFF) << 24)
                | ((b[1] & 0xFF) << 16)
                | ((b[2] & 0xFF) << 8)
                | (b[3] & 0xFF);
    }

    public static boolean isIpv4OnActiveLocalSubnet(@Nullable String rawAddress) {
        long parsed = parseIpv4ToLong(rawAddress);
        if (!isUnicastIpv4Long(parsed)) {
            return false;
        }
        int targetInt = (int) parsed;
        try {
            java.util.Enumeration<NetworkInterface> ifaces = NetworkInterface.getNetworkInterfaces();
            if (ifaces == null) {
                return false;
            }
            for (NetworkInterface iface : Collections.list(ifaces)) {
                if (!iface.isUp() || iface.isLoopback()) {
                    continue;
                }
                for (InterfaceAddress ifAddr : iface.getInterfaceAddresses()) {
                    InetAddress addr = ifAddr.getAddress();
                    if (!(addr instanceof Inet4Address)) {
                        continue;
                    }
                    short prefixLen = ifAddr.getNetworkPrefixLength();
                    if (prefixLen <= 0 || prefixLen > 32) {
                        continue;
                    }
                    int mask = ipv4PrefixMask(prefixLen);
                    int ifInt = ipv4BytesToInt(addr.getAddress());
                    if ((targetInt & mask) == (ifInt & mask)) {
                        return true;
                    }
                }
            }
        } catch (Throwable ignored) {
        }
        return false;
    }

    public static boolean isWrongSubnetSiteLocalIpv4(@Nullable String rawAddress) {
        long parsed = parseIpv4ToLong(rawAddress);
        if (!isSiteLocalIpv4Long(parsed)) {
            return false;
        }
        int targetInt = (int) parsed;
        try {
            java.util.Enumeration<NetworkInterface> ifaces = NetworkInterface.getNetworkInterfaces();
            if (ifaces == null) {
                return false;
            }
            boolean sawAnySiteLocalIface = false;
            for (NetworkInterface iface : Collections.list(ifaces)) {
                if (!iface.isUp() || iface.isLoopback()) {
                    continue;
                }
                for (InterfaceAddress ifAddr : iface.getInterfaceAddresses()) {
                    InetAddress addr = ifAddr.getAddress();
                    if (!(addr instanceof Inet4Address) || !addr.isSiteLocalAddress()) {
                        continue;
                    }
                    short prefixLen = ifAddr.getNetworkPrefixLength();
                    if (prefixLen <= 0 || prefixLen > 32) {
                        continue;
                    }
                    sawAnySiteLocalIface = true;
                    int mask = ipv4PrefixMask(prefixLen);
                    int ifInt = ipv4BytesToInt(addr.getAddress());
                    if ((targetInt & mask) == (ifInt & mask)) {
                        return false;
                    }
                }
            }
            return sawAnySiteLocalIface;
        } catch (Throwable ignored) {
            return false;
        }
    }

    @NonNull
    public static String formatUriHost(@Nullable String host) {
        if (host == null) {
            return "";
        }
        String trimmed = host.trim();
        if (trimmed.indexOf(':') >= 0 && !trimmed.startsWith("[")) {
            return "[" + trimmed + "]";
        }
        return trimmed;
    }

    @NonNull
    public static String bytesToHex(@NonNull byte[] bytes, boolean upperCase) {
        char[] alphabet = upperCase ? HEX_UPPER : HEX_LOWER;
        char[] out = new char[bytes.length * 2];
        for (int i = 0; i < bytes.length; i++) {
            int v = bytes[i] & 0xFF;
            out[i * 2] = alphabet[v >>> 4];
            out[i * 2 + 1] = alphabet[v & 0x0F];
        }
        return new String(out);
    }

    @NonNull
    public static byte[] hexToBytes(@NonNull CharSequence hex) {
        int len = hex.length();
        if ((len & 1) != 0) {
            throw new IllegalArgumentException("Odd hex string length: " + len);
        }
        byte[] out = new byte[len >>> 1];
        for (int i = 0; i < len; i += 2) {
            int hi = Character.digit(hex.charAt(i), 16);
            int lo = Character.digit(hex.charAt(i + 1), 16);
            if (hi < 0 || lo < 0) {
                throw new IllegalArgumentException("Invalid hex digit at index " + i);
            }
            out[i >>> 1] = (byte) ((hi << 4) | lo);
        }
        return out;
    }

    @NonNull
    public static String fastSha256Hex(@NonNull String text) {
        try {
            MessageDigest md = MessageDigest.getInstance("SHA-256");
            byte[] digest = md.digest(text.getBytes(StandardCharsets.UTF_8));
            return bytesToHex(digest, false);
        } catch (NoSuchAlgorithmException e) {
            return Integer.toHexString(text.hashCode());
        }
    }

    @NonNull
    public static String fastSha256HexUpper(@NonNull byte[] data) {
        try {
            MessageDigest md = MessageDigest.getInstance("SHA-256");
            return bytesToHex(md.digest(data), true);
        } catch (NoSuchAlgorithmException e) {
            throw new RuntimeException(e);
        }
    }
}

package com.limelight.easytier;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.utils.NetHelper;

import java.util.ArrayList;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Set;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/**
 * Mobile-IME-hardened URI, IPv4/CIDR, IPv6, hostname, and manual-PC endpoint parser/normalizer for
 * EasyTier bootstrap peer lists and {@code AddComputerManually} host inputs.
 *
 * <p>Strips zero-width invisible characters ({@code U+FEFF}, {@code U+200B..U+200D}, {@code U+2060}),
 * folds CJK full-width ASCII digits/letters/punctuation ({@code ：}, {@code 。}, {@code 【】},
 * {@code ？}, {@code ＝}) and non-breaking spaces into canonical ASCII, compacts OCR-inserted
 * spaces around dotted-quad IPv4 separators, normalizes EasyTier transport schemes
 * ({@code udp/tcp:11010}, {@code wg:11011}, {@code quic:11012}, {@code ws/wss}, {@code txt/srv})
 * with canonical lowercase authorities and zone-stripped bracketed IPv6 literals, and parses
 * {@code et://} / {@code art://} / {@code moonlight://} host endpoints.</p>
 */
public final class EasyTierInputNormalizer {
    private static final Pattern EXPLICIT_SCHEME_PATTERN =
            Pattern.compile("^([A-Za-z][A-Za-z0-9+.-]*)://(.*)$");

    private EasyTierInputNormalizer() {
    }

    /** Structured representation of a user-entered manual host endpoint and optional query tokens. */
    public static final class ParsedHostEndpoint {
        public final String host;
        public final int port;
        public final boolean explicitEtScheme;
        public final Map<String, String> queryParams;

        ParsedHostEndpoint(
                @NonNull String host,
                int port,
                boolean explicitEtScheme,
                @NonNull Map<String, String> queryParams
        ) {
            this.host = host;
            this.port = port;
            this.explicitEtScheme = explicitEtScheme;
            this.queryParams = Collections.unmodifiableMap(queryParams);
        }

        @Nullable
        public String getQueryParam(@NonNull String name) {
            return queryParams.get(name);
        }
    }

    /** Strips zero-width Unicode markers and folds full-width CJK punctuation/alphanumerics to ASCII. */
    @NonNull
    public static String stripInvisibleAndFullWidth(@Nullable String raw) {
        if (raw == null || raw.isEmpty()) {
            return "";
        }
        StringBuilder sb = new StringBuilder(raw.length());
        for (int i = 0; i < raw.length(); i++) {
            char c = raw.charAt(i);
            if (c == '\uFEFF' || c == '\u200B' || c == '\u200C' || c == '\u200D' || c == '\u2060') {
                continue;
            }
            if (c == '\u3000' || c == '\u00A0' || c == '\u2007' || c == '\u202F') {
                sb.append(' ');
            } else if (c >= '\uFF10' && c <= '\uFF19') {
                sb.append((char) ('0' + (c - '\uFF10')));
            } else if (c >= '\uFF21' && c <= '\uFF3A') {
                sb.append((char) ('A' + (c - '\uFF21')));
            } else if (c >= '\uFF41' && c <= '\uFF5A') {
                sb.append((char) ('a' + (c - '\uFF41')));
            } else {
                switch (c) {
                    case '\uFF1A':
                        sb.append(':');
                        break;
                    case '\uFF0C':
                    case '\u3001':
                        sb.append(',');
                        break;
                    case '\uFF1B':
                        sb.append(';');
                        break;
                    case '\u3002':
                    case '\uFF0E':
                    case '\uFF61':
                        sb.append('.');
                        break;
                    case '\uFF0F':
                        sb.append('/');
                        break;
                    case '\uFF3B':
                    case '\u3010':
                        sb.append('[');
                        break;
                    case '\uFF3D':
                    case '\u3011':
                        sb.append(']');
                        break;
                    case '\uFF1F':
                        sb.append('?');
                        break;
                    case '\uFF06':
                        sb.append('&');
                        break;
                    case '\uFF1D':
                        sb.append('=');
                        break;
                    default:
                        sb.append(c);
                        break;
                }
            }
        }
        return sb.toString();
    }

    /**
     * Compacts mobile-IME / OCR spaces inserted around dots in dotted-quad IPv4 inputs
     * (e.g. {@code "10. 144 . 144 . 1"} -> {@code "10.144.144.1"}) without altering hostnames.
     */
    @NonNull
    private static String compactSpacedIpv4Dots(@NonNull String candidate) {
        if (candidate.indexOf(' ') < 0 || candidate.indexOf('.') < 0) {
            return candidate;
        }
        StringBuilder sb = new StringBuilder(candidate.length());
        for (int i = 0; i < candidate.length(); i++) {
            char c = candidate.charAt(i);
            if (c != ' ' && c != '\t') {
                if ((c < '0' || c > '9') && c != '.' && c != '/') {
                    return candidate;
                }
                sb.append(c);
            }
        }
        return sb.toString();
    }

    @NonNull
    public static String normalizeProtocol(@Nullable String raw) {
        String cleaned = stripInvisibleAndFullWidth(raw).trim().toLowerCase(Locale.US);
        switch (cleaned) {
            case "tcp":
            case "udp":
            case "wg":
            case "ws":
            case "wss":
            case "quic":
                return cleaned;
            case "wireguard":
                return "wg";
            case "websocket":
                return "ws";
            default:
                return EasyTierConfig.DEFAULT_PROTOCOL;
        }
    }

    public static int defaultPortForScheme(@NonNull String scheme) {
        switch (scheme) {
            case "tcp":
            case "udp":
                return EasyTierConfig.DEFAULT_PEER_PORT_TCP_UDP;
            case "wg":
                return EasyTierConfig.DEFAULT_PEER_PORT_WG;
            case "quic":
                return EasyTierConfig.DEFAULT_PEER_PORT_QUIC;
            default:
                return -1;
        }
    }

    /**
     * Normalizes a single EasyTier bootstrap peer URI, rejecting unsupported kernel-raw schemes
     * ({@code faketcp}, {@code unix}), bracketed non-IPv6 authorities ({@code txt://[mesh.example.com]}),
     * and ambiguous unbracketed IPv6 on {@code ws/wss/http/https}, lowercasing authority hosts,
     * stripping valid IPv6 {@code %zone} suffixes and single-trailing-dot canonical IPv4 suffixes,
     * bracketing IPv6 hosts (including {@code txt/srv}), and filling scheme-default ports.
     */
    @Nullable
    public static String normalizeSinglePeerUri(@Nullable String rawToken, @NonNull String defaultScheme) {
        String cleaned = stripInvisibleAndFullWidth(rawToken).trim();
        if (cleaned.isEmpty()) {
            return null;
        }
        if ((cleaned.startsWith("\"") && cleaned.endsWith("\"") && cleaned.length() > 2)
                || (cleaned.startsWith("'") && cleaned.endsWith("'") && cleaned.length() > 2)) {
            cleaned = cleaned.substring(1, cleaned.length() - 1).trim();
        }
        if (cleaned.isEmpty()) {
            return null;
        }

        String fallbackScheme = normalizeProtocol(defaultScheme);
        String scheme;
        String rest;
        Matcher m = EXPLICIT_SCHEME_PATTERN.matcher(cleaned);
        if (m.matches()) {
            scheme = m.group(1).toLowerCase(Locale.US);
            rest = m.group(2).trim();
            if ("et".equals(scheme)) {
                scheme = fallbackScheme;
            } else if ("wireguard".equals(scheme)) {
                scheme = "wg";
            }
        } else {
            scheme = fallbackScheme;
            rest = cleaned;
        }

        if ("faketcp".equals(scheme) || "unix".equals(scheme)) {
            return null;
        }
        if (!isSupportedPeerScheme(scheme) || rest.isEmpty()) {
            return null;
        }

        if ("txt".equals(scheme) || "srv".equals(scheme)) {
            String domain = stripTrailingSlashes(rest);
            if (domain.isEmpty() || domain.contains(" ") || domain.contains("/")
                    || domain.contains("?") || domain.contains("#") || domain.contains("@")) {
                return null;
            }
            int pct = domain.indexOf('%');
            if (pct == 0 || (pct > 0 && (pct + 1 >= domain.length() || domain.charAt(pct + 1) == ']'))) {
                return null;
            }
            boolean wasBracketed = domain.startsWith("[");
            if (wasBracketed) {
                if (!domain.endsWith("]") || domain.length() <= 2) {
                    return null;
                }
            } else if (domain.contains("[") || domain.contains("]")) {
                return null;
            }
            if (pct > 0) {
                int colon = domain.indexOf(':');
                if (colon < 0 || colon > pct) {
                    return null;
                }
            }
            String cleanHost = NetHelper.stripBracketsAndZone(domain);
            if (cleanHost == null || cleanHost.isEmpty()
                    || (wasBracketed && cleanHost.indexOf(':') < 0)) {
                return null;
            }
            String lowerHost = cleanHost.toLowerCase(Locale.ROOT);
            if (lowerHost.indexOf(':') >= 0) {
                if (NetHelper.parseIpv6To16Bytes(lowerHost) == null) {
                    return null;
                }
                return scheme + "://" + NetHelper.formatUriHost(lowerHost);
            }
            return scheme + "://" + canonicalizeSingleTrailingDotIpv4(lowerHost);
        }

        int suffixIdx = findAuthorityEnd(rest);
        String authority = rest.substring(0, suffixIdx).trim();
        String suffix = rest.substring(suffixIdx);
        if (authority.isEmpty()) {
            return null;
        }

        String userInfo = "";
        int atIdx = authority.lastIndexOf('@');
        String hostPort = atIdx >= 0 ? authority.substring(atIdx + 1) : authority;
        if (atIdx >= 0) {
            userInfo = authority.substring(0, atIdx + 1);
        }

        boolean isHttpOrWsScheme = "ws".equals(scheme) || "wss".equals(scheme)
                || "http".equals(scheme) || "https".equals(scheme);
        HostPort hp = splitHostAndOptionalPort(hostPort);
        if (hp == null || hp.host.isEmpty()) {
            return null;
        }
        if (hp.isIpv6 && !hostPort.startsWith("[") && isHttpOrWsScheme) {
            return null;
        }

        final String formattedHost;
        if (hp.isIpv6) {
            int pct = hp.host.indexOf('%');
            if (pct == 0 || (pct > 0 && pct + 1 >= hp.host.length())) {
                return null;
            }
            String cleanV6 = NetHelper.stripBracketsAndZone(hp.host);
            if (cleanV6 == null || NetHelper.parseIpv6To16Bytes(cleanV6) == null) {
                return null;
            }
            formattedHost = NetHelper.formatUriHost(cleanV6.toLowerCase(Locale.ROOT));
        } else {
            if (hp.host.indexOf('%') >= 0 || hp.host.indexOf('[') >= 0 || hp.host.indexOf(']') >= 0) {
                return null;
            }
            formattedHost = canonicalizeSingleTrailingDotIpv4(hp.host.toLowerCase(Locale.ROOT));
        }

        int port = hp.port;
        if (port == -1) {
            int defPort = defaultPortForScheme(scheme);
            if (defPort > 0) {
                port = defPort;
            }
        }

        StringBuilder uri = new StringBuilder(cleaned.length() + 16);
        uri.append(scheme).append("://").append(userInfo).append(formattedHost);
        if (port > 0) {
            uri.append(':').append(port);
        }
        if (isHttpOrWsScheme) {
            uri.append(suffix);
        }
        return uri.toString();
    }

    @NonNull
    private static String canonicalizeSingleTrailingDotIpv4(@NonNull String lowerHost) {
        if (lowerHost.endsWith(".") && !lowerHost.endsWith("..")) {
            String stripped = lowerHost.substring(0, lowerHost.length() - 1);
            if (NetHelper.parseIpv4ToLong(stripped) >= 0L) {
                return stripped;
            }
        }
        return lowerHost;
    }

    /** Splits multi-delimiter user input into an insertion-ordered deduplicated list of peer URIs. */
    @NonNull
    public static List<String> normalizePeerUriList(@Nullable String rawText, @NonNull String defaultScheme) {
        String cleaned = stripInvisibleAndFullWidth(rawText).trim();
        if (cleaned.isEmpty()) {
            return Collections.emptyList();
        }
        String[] tokens = cleaned.split("[\\r\\n,;\\s]+");
        Set<String> unique = new LinkedHashSet<>();
        for (String token : tokens) {
            String uri = normalizeSinglePeerUri(token, defaultScheme);
            if (uri != null) {
                unique.add(uri);
            }
        }
        return new ArrayList<>(unique);
    }

    @NonNull
    public static List<String> normalizePeerCollection(
            @Nullable List<String> rawUrls,
            @NonNull String defaultScheme
    ) {
        if (rawUrls == null || rawUrls.isEmpty()) {
            return Collections.emptyList();
        }
        Set<String> unique = new LinkedHashSet<>();
        for (String item : rawUrls) {
            unique.addAll(normalizePeerUriList(item, defaultScheme));
        }
        return new ArrayList<>(unique);
    }

    @NonNull
    public static String normalizePublicServerUri(@Nullable String rawUrl) {
        String cleaned = stripInvisibleAndFullWidth(rawUrl).trim();
        if (cleaned.isEmpty()) {
            return EasyTierConfig.DEFAULT_PUBLIC_SERVER;
        }
        String normalized = normalizeSinglePeerUri(cleaned, "tcp");
        return normalized != null ? normalized : EasyTierConfig.DEFAULT_PUBLIC_SERVER;
    }

    @Nullable
    public static String normalizeUnicastIpv4(@Nullable String raw) {
        String cleaned = compactSpacedIpv4Dots(stripInvisibleAndFullWidth(raw).trim());
        if (cleaned.isEmpty()) {
            return null;
        }
        return NetHelper.normalizeUnicastIpv4(cleaned);
    }

    @Nullable
    public static String normalizeStaticVirtualIpv4Cidr(@Nullable String raw) {
        String cleaned = compactSpacedIpv4Dots(stripInvisibleAndFullWidth(raw).trim());
        if (cleaned.isEmpty()) {
            return null;
        }
        int slash = cleaned.indexOf('/');
        String ipPart = slash >= 0 ? cleaned.substring(0, slash).trim() : cleaned;
        String cleanIp = NetHelper.normalizeUnicastIpv4(ipPart);
        if (cleanIp == null) {
            return null;
        }
        int prefix = 24;
        if (slash >= 0) {
            String prefixStr = cleaned.substring(slash + 1).trim();
            if (!prefixStr.isEmpty()) {
                try {
                    int parsed = Integer.parseInt(prefixStr);
                    if (parsed < 1 || parsed > 32) {
                        return null;
                    }
                    prefix = parsed;
                } catch (NumberFormatException e) {
                    return null;
                }
            }
        }
        return cleanIp + "/" + prefix;
    }

    @Nullable
    public static String extractEndpointHost(@Nullable String rawEndpoint) {
        if (rawEndpoint == null) {
            return null;
        }
        HostPort hp = splitHostAndOptionalPort(stripInvisibleAndFullWidth(rawEndpoint).trim());
        return (hp != null && !hp.host.isEmpty()) ? hp.host : null;
    }

    public static int extractEndpointPort(@Nullable String rawEndpoint) {
        if (rawEndpoint == null) {
            return -1;
        }
        HostPort hp = splitHostAndOptionalPort(stripInvisibleAndFullWidth(rawEndpoint).trim());
        return hp != null ? hp.port : -1;
    }

    /**
     * Parses a manual host entry (e.g. {@code 10.144.144.1/24:48989}, {@code et://10.144.144.1},
     * {@code [2001:db8::1]:47989}, or {@code art://host?pin=1234&passphrase=...}).
     */
    @Nullable
    public static ParsedHostEndpoint parseHostEndpoint(@Nullable String rawUserInput, int defaultPort) {
        String cleaned = stripInvisibleAndFullWidth(rawUserInput).trim();
        if (cleaned.isEmpty()) {
            return null;
        }

        boolean explicitEt = false;
        String body = cleaned;
        Matcher m = EXPLICIT_SCHEME_PATTERN.matcher(cleaned);
        if (m.matches()) {
            String scheme = m.group(1).toLowerCase(Locale.US);
            body = m.group(2).trim();
            if ("et".equals(scheme)) {
                explicitEt = true;
            } else if (!"art".equals(scheme) && !"moonlight".equals(scheme)
                    && !"http".equals(scheme) && !"https".equals(scheme)) {
                return null;
            }
        }
        if (body.isEmpty()) {
            return null;
        }

        Map<String, String> queryParams = new LinkedHashMap<>();
        int qIdx = body.indexOf('?');
        if (qIdx >= 0) {
            String queryPart = body.substring(qIdx + 1);
            int hashIdx = queryPart.indexOf('#');
            if (hashIdx >= 0) {
                queryPart = queryPart.substring(0, hashIdx);
            }
            parseQueryParameters(queryPart, queryParams);
            body = body.substring(0, qIdx).trim();
        } else {
            int hashIdx = body.indexOf('#');
            if (hashIdx >= 0) {
                body = body.substring(0, hashIdx).trim();
            }
        }

        int atIdx = body.lastIndexOf('@');
        if (atIdx >= 0) {
            body = body.substring(atIdx + 1).trim();
        }

        int slashIdx = body.indexOf('/');
        if (slashIdx >= 0) {
            String afterSlash = body.substring(slashIdx + 1).trim();
            body = body.substring(0, slashIdx).trim();
            int colonAfterPrefix = afterSlash.indexOf(':');
            if (colonAfterPrefix > 0 && body.indexOf(':') < 0) {
                String maybePrefix = afterSlash.substring(0, colonAfterPrefix).trim();
                String maybePort = afterSlash.substring(colonAfterPrefix + 1).trim();
                int trailingSlash = maybePort.indexOf('/');
                if (trailingSlash >= 0) {
                    maybePort = maybePort.substring(0, trailingSlash).trim();
                }
                if (isDigitsOnly(maybePrefix) && isDigitsOnly(maybePort)) {
                    body = body + ":" + maybePort;
                }
            }
        }
        if (body.isEmpty()) {
            return null;
        }

        HostPort hp = splitHostAndOptionalPort(body);
        if (hp == null || hp.host.isEmpty()) {
            return null;
        }
        String normalizedIpv4 = !hp.isIpv6 ? NetHelper.normalizeUnicastIpv4(compactSpacedIpv4Dots(hp.host)) : null;
        String effectiveHost = normalizedIpv4 != null ? normalizedIpv4 : hp.host;
        int resolvedPort = hp.port > 0 ? hp.port : defaultPort;
        if (resolvedPort <= 0 || resolvedPort > 65535) {
            return null;
        }
        return new ParsedHostEndpoint(effectiveHost, resolvedPort, explicitEt, queryParams);
    }

    private static boolean isDigitsOnly(@Nullable String s) {
        if (s == null || s.isEmpty()) {
            return false;
        }
        for (int i = 0; i < s.length(); i++) {
            char c = s.charAt(i);
            if (c < '0' || c > '9') {
                return false;
            }
        }
        return true;
    }

    @NonNull
    public static String sanitizeHostname(@Nullable String raw, @NonNull String fallback) {
        String cleaned = stripInvisibleAndFullWidth(raw).trim();
        if (cleaned.isEmpty()) {
            return fallback;
        }
        StringBuilder sb = new StringBuilder(cleaned.length());
        boolean prevHyphen = false;
        for (int i = 0; i < cleaned.length() && sb.length() < 63; i++) {
            char c = cleaned.charAt(i);
            boolean alnum = (c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z')
                    || (c >= '0' && c <= '9') || c == '_';
            if (alnum) {
                sb.append(c);
                prevHyphen = false;
            } else if (!prevHyphen && sb.length() > 0) {
                sb.append('-');
                prevHyphen = true;
            }
        }
        while (sb.length() > 0 && sb.charAt(sb.length() - 1) == '-') {
            sb.setLength(sb.length() - 1);
        }
        return sb.length() == 0 ? fallback : sb.toString();
    }

    private static boolean isSupportedPeerScheme(String scheme) {
        switch (scheme) {
            case "tcp":
            case "udp":
            case "wg":
            case "ws":
            case "wss":
            case "quic":
            case "http":
            case "https":
            case "txt":
            case "srv":
                return true;
            default:
                return false;
        }
    }

    private static int findAuthorityEnd(String rest) {
        for (int i = 0; i < rest.length(); i++) {
            char c = rest.charAt(i);
            if (c == '/' || c == '?' || c == '#') {
                return i;
            }
        }
        return rest.length();
    }

    private static String stripTrailingSlashes(String s) {
        int end = s.length();
        while (end > 0 && s.charAt(end - 1) == '/') {
            end--;
        }
        return s.substring(0, end).trim();
    }

    private static void parseQueryParameters(String query, Map<String, String> out) {
        if (query == null || query.isEmpty()) {
            return;
        }
        String[] pairs = query.split("&");
        for (String pair : pairs) {
            if (pair.isEmpty()) continue;
            int eq = pair.indexOf('=');
            if (eq > 0) {
                String k = urlDecodeSafe(pair.substring(0, eq).trim());
                String v = urlDecodeSafe(pair.substring(eq + 1).trim());
                if (!k.isEmpty()) {
                    out.put(k, v);
                }
            }
        }
    }

    private static String urlDecodeSafe(String s) {
        try {
            return java.net.URLDecoder.decode(s, "UTF-8");
        } catch (Exception e) {
            return s;
        }
    }

    private static final class HostPort {
        final String host;
        final int port;
        final boolean isIpv6;

        HostPort(String host, int port, boolean isIpv6) {
            this.host = host;
            this.port = port;
            this.isIpv6 = isIpv6;
        }
    }

    @Nullable
    private static HostPort splitHostAndOptionalPort(String hostPort) {
        if (hostPort == null || hostPort.isEmpty()) {
            return null;
        }
        if (hostPort.startsWith("[")) {
            int closeIdx = hostPort.indexOf(']');
            if (closeIdx <= 1) {
                return null;
            }
            String ipv6Host = hostPort.substring(1, closeIdx).trim();
            if (ipv6Host.isEmpty() || !ipv6Host.contains(":") || ipv6Host.contains(" ")) {
                return null;
            }
            String remainder = hostPort.substring(closeIdx + 1).trim();
            if (remainder.isEmpty()) {
                return new HostPort(ipv6Host, -1, true);
            }
            if (!remainder.startsWith(":")) {
                return null;
            }
            int port = parseStrictPort(remainder.substring(1).trim());
            return port > 0 ? new HostPort(ipv6Host, port, true) : null;
        }

        int firstColon = hostPort.indexOf(':');
        int lastColon = hostPort.lastIndexOf(':');
        if (firstColon >= 0 && firstColon != lastColon) {
            if (hostPort.contains(" ")) {
                return null;
            }
            return new HostPort(hostPort, -1, true);
        }
        if (lastColon >= 0) {
            String host = compactSpacedIpv4Dots(hostPort.substring(0, lastColon).trim());
            String portStr = hostPort.substring(lastColon + 1).trim();
            if (host.isEmpty()) {
                return null;
            }
            if (host.contains(" ") && NetHelper.normalizeUnicastIpv4(host) == null) {
                return null;
            }
            int port = parseStrictPort(portStr);
            return port > 0 ? new HostPort(host, port, false) : null;
        }
        String compacted = compactSpacedIpv4Dots(hostPort);
        if (compacted.contains(" ") && NetHelper.normalizeUnicastIpv4(compacted) == null) {
            return null;
        }
        return new HostPort(compacted, -1, false);
    }

    static int parseStrictPort(@Nullable String rawPort) {
        if (rawPort == null || rawPort.isEmpty()) {
            return -1;
        }
        int acc = 0;
        for (int i = 0; i < rawPort.length(); i++) {
            char c = rawPort.charAt(i);
            if (c < '0' || c > '9') {
                return -1;
            }
            acc = acc * 10 + (c - '0');
            if (acc > 65535) {
                return -1;
            }
        }
        return acc >= 1 ? acc : -1;
    }
}

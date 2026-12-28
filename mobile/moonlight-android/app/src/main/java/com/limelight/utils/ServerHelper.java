package com.limelight.utils;

import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.hardware.display.DisplayManager;
import android.os.Build;
import android.view.Display;
import android.widget.Toast;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;
import androidx.annotation.RequiresApi;

import com.limelight.AppView;
import com.limelight.Game;
import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.ShortcutTrampoline;
import com.limelight.binding.PlatformBinding;
import com.limelight.computers.ComputerManagerService;
import com.limelight.easytier.EasyTierController;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.HostHttpResponseException;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.nvstream.http.PairingManager;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.vibe.VibeEd25519IdentityManager;
import com.limelight.vibe.VibeNetworkPolicy;

import org.xmlpull.v1.XmlPullParserException;

import java.io.FileNotFoundException;
import java.io.IOException;
import java.net.UnknownHostException;
import java.security.cert.CertificateEncodingException;
import java.util.ArrayList;
import java.util.LinkedHashSet;
import java.util.Locale;
import java.util.Set;

/**
 * Host session launch, Direct-First VSP/1 candidate hint extraction, shortcut creation, quit
 * dispatch, and WAN port-connectivity diagnostic helpers. Delegates IP literal and
 * synthetic/Fake-IP TUN classification to {@link NetHelper} and {@link VibeNetworkPolicy} so
 * private LAN, EasyTier virtual-IP, VSP/1 synthetic ULA, and Clash/Mihomo {@code 198.18.0.0/15}
 * Fake-IP endpoints skip blocking WAN {@code conntest} probes.
 */
public class ServerHelper {
    public static final String CONNECTION_TEST_SERVER = "android.conntest.moonlight-stream.org";

    /**
     * Returns {@code true} when {@code rawHost} is a private RFC1918/CGNAT/link-local LAN address,
     * loopback address, IPv6 ULA/link-local address, VSP/1 synthetic endpoint
     * ({@code fd56:5350:0100::/48}, {@code 198.19.254.0/24}), Clash/Mihomo {@code 198.18.0.0/15}
     * Fake-IP TUN address, local mDNS/single-label LAN hostname, or managed EasyTier peer — for
     * which probing {@link #CONNECTION_TEST_SERVER} is meaningless and causes multi-second hangs.
     */
    public static boolean shouldSkipPublicConnectivityTest(
            @Nullable Context context,
            @Nullable String rawHost,
            boolean isEasyTierTarget
    ) {
        if (isEasyTierTarget) {
            return true;
        }
        if (rawHost == null) {
            return false;
        }
        String trimmed = rawHost.trim();
        if (trimmed.isEmpty()) {
            return false;
        }
        String lowerRaw = trimmed.toLowerCase(Locale.ROOT);
        if (lowerRaw.startsWith("et://") || lowerRaw.startsWith("easytier://") || lowerRaw.startsWith("vsp://")) {
            return true;
        }
        String lower = VibeNetworkPolicy.extractBareHostFromEndpoint(trimmed);
        if (lower.isEmpty()) {
            return false;
        }
        if ("localhost".equals(lower)
                || lower.endsWith(".local")
                || lower.endsWith(".lan")
                || lower.endsWith(".home.arpa")) {
            return true;
        }
        if (context != null) {
            try {
                EasyTierController et = EasyTierController.getInstance(context);
                if (et.isActiveManagedTunnelHost(lower) || et.isLocalEasyTierVirtualIp(lower)) {
                    return true;
                }
            } catch (Throwable ignored) {
            }
        }
        if (NetHelper.isLoopbackOrUnspecifiedOrMulticastHost(lower)
                || VibeNetworkPolicy.isOsForbiddenSyntheticEndpoint(lower)
                || VibeNetworkPolicy.isClashFakeIpTunCompatIpv4(lower)) {
            return true;
        }
        String ipv4 = NetHelper.extractCanonicalIpv4FromHost(lower);
        if (ipv4 != null) {
            return NetHelper.isPrivateOrCgnatIpv4(ipv4);
        }
        byte[] v6 = NetHelper.parseIpv6To16Bytes(lower);
        if (v6 != null) {
            return (v6[0] & 0xFE) == 0xFC;
        }
        if (lower.contains(":")) {
            return false;
        }
        return !lower.contains(".");
    }

    public static int runPortConnectivityTestIfPublicWan(
            @Nullable Context context,
            @Nullable String targetHost,
            boolean isEasyTierTarget,
            int portFlags
    ) {
        if (portFlags == 0 || shouldSkipPublicConnectivityTest(context, targetHost, isEasyTierTarget)) {
            return MoonBridge.ML_TEST_RESULT_INCONCLUSIVE;
        }
        return MoonBridge.testClientConnectivity(CONNECTION_TEST_SERVER, 443, portFlags);
    }

    /**
     * Extracts non-tunnel physical Direct-First VSP/1 candidate endpoints ({@code 47999 + portDelta})
     * from {@code computer}'s known LAN, IPv6, manual, and WAN tuples into {@code gameIntent} so
     * {@code VibeSessionCoordinator} can bypass EasyTier tunnel hops whenever a physical LAN,
     * public IPv6, local mDNS hostname, or gateway-mapped WAN IPv4/FQDN route is directly reachable.
     */
    public static void populateDirectCandidateExtras(
            @Nullable Context context,
            @Nullable ComputerDetails computer,
            @NonNull Intent gameIntent
    ) {
        if (computer == null) {
            return;
        }
        EasyTierController et = null;
        if (context != null) {
            try {
                et = EasyTierController.getInstance(context);
            } catch (Throwable ignored) {
            }
        }
        ComputerDetails.AddressTuple mesh = computer.easyTierAddress;
        if (mesh != null && et != null && et.getConfig().enabled
                && (et.isActiveManagedTunnelHost(mesh.address)
                    || (mesh.address != null && mesh.address.startsWith("10.144.")))
                && !et.isLocalEasyTierVirtualIp(mesh.address)) {
            gameIntent.putExtra(Game.EXTRA_MESH_ENDPOINT,
                    VibeNetworkPolicy.resolveVspQuicEndpoint(mesh.address, mesh.port, null));
        }
        ComputerDetails.AddressTuple[] tuples = new ComputerDetails.AddressTuple[]{
                computer.localAddress,
                computer.ipv6Address,
                computer.manualAddress,
                computer.remoteAddress,
                computer.activeAddress
        };
        Set<String> lanOrIpv6 = new LinkedHashSet<>(4);
        Set<String> wan = new LinkedHashSet<>(2);
        for (ComputerDetails.AddressTuple tuple : tuples) {
            if (tuple == null || tuple.address == null || tuple.equals(computer.easyTierAddress)) {
                continue;
            }
            String bare = VibeNetworkPolicy.extractBareHostFromEndpoint(tuple.address);
            if (bare.isEmpty() || NetHelper.isLoopbackOrUnspecifiedOrMulticastHost(bare)) {
                continue;
            }
            if (et != null && (et.isActiveManagedTunnelHost(bare) || et.isLocalEasyTierVirtualIp(bare))) {
                continue;
            }
            String vspEp = VibeNetworkPolicy.resolveVspQuicEndpoint(tuple.address, tuple.port, null);
            if (vspEp.isEmpty()) {
                continue;
            }
            if (VibeNetworkPolicy.isValidWanDirectCandidate(vspEp)) {
                wan.add(vspEp);
            } else if (VibeNetworkPolicy.isValidLanOrPublicIpv6DirectCandidate(vspEp)) {
                lanOrIpv6.add(vspEp);
            }
        }
        if (!lanOrIpv6.isEmpty()) {
            gameIntent.putStringArrayListExtra(
                    Game.EXTRA_DIRECT_LAN_IPV6_HOSTS, new ArrayList<>(lanOrIpv6));
        }
        if (!wan.isEmpty()) {
            gameIntent.putStringArrayListExtra(
                    Game.EXTRA_DIRECT_WAN_HOSTS, new ArrayList<>(wan));
        }
    }

    public static ComputerDetails.AddressTuple getCurrentAddressFromComputer(ComputerDetails computer) throws IOException {
        if (computer.activeAddress == null) {
            throw new IOException("No active address for " + computer.name);
        }
        return computer.activeAddress;
    }

    public static Intent createPcShortcutIntent(Activity parent, ComputerDetails computer) {
        Intent i = new Intent(parent, ShortcutTrampoline.class);
        i.putExtra(AppView.NAME_EXTRA, computer.name);
        i.putExtra(AppView.UUID_EXTRA, computer.uuid);
        i.setAction(Intent.ACTION_DEFAULT);
        return i;
    }

    public static Intent createAppShortcutIntent(Activity parent, ComputerDetails computer, NvApp app) {
        Intent i = new Intent(parent, ShortcutTrampoline.class);
        i.putExtra(AppView.NAME_EXTRA, computer.name);
        i.putExtra(AppView.UUID_EXTRA, computer.uuid);
        i.putExtra(Game.EXTRA_APP_NAME, app.getAppName());
        i.putExtra(Game.EXTRA_APP_UUID, app.getAppUUID());
        i.putExtra(Game.EXTRA_APP_ID, "" + app.getAppId());
        i.putExtra(Game.EXTRA_APP_HDR, app.isHdrSupported());
        i.setAction(Intent.ACTION_DEFAULT);
        return i;
    }

    public static Display getActiveDisplay(Context context, PreferenceConfiguration prefs) {
        Display secondary = getSecondaryDisplay(context);
        if (secondary != null && prefs.enableFullExDisplay) {
            return secondary;
        } else {
            return ((DisplayManager) context.getSystemService(Context.DISPLAY_SERVICE)).getDisplay(Display.DEFAULT_DISPLAY);
        }
    }

    public static Display getSecondaryDisplay(Context context) {
        DisplayManager displayManager = (DisplayManager) context.getSystemService(Context.DISPLAY_SERVICE);
        if (displayManager == null) return null;
        for (Display display : displayManager.getDisplays(DisplayManager.DISPLAY_CATEGORY_PRESENTATION)) {
            if (display.getDisplayId() != Display.DEFAULT_DISPLAY && display.isValid()
                    && (display.getFlags() & Display.FLAG_PRIVATE) == 0) return display;
        }
        return null;
    }

    public static Intent createStartIntent(
            Activity parent,
            NvApp app,
            ComputerDetails computer,
            ComputerManagerService.ComputerManagerBinder managerBinder,
            boolean withVDisplay
    ) {
        Intent gameIntent = null;
        PreferenceConfiguration prefConfig = com.limelight.profiles.DeviceStreamSettings.read(parent, computer.uuid);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && prefConfig.enableFullExDisplay && getSecondaryDisplay(parent) != null) {
            Context displayContext = parent.createDisplayContext(getSecondaryDisplay(parent));
            gameIntent = new Intent(displayContext, Game.class);
            gameIntent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        }
        if (gameIntent == null) {
            gameIntent = new Intent(parent, Game.class);
        }
        gameIntent.putExtra(Game.EXTRA_HOST, computer.activeAddress.address);
        gameIntent.putExtra(Game.EXTRA_PORT, computer.activeAddress.port);
        gameIntent.putExtra(Game.EXTRA_HTTPS_PORT, computer.httpsPort);
        gameIntent.putExtra(Game.EXTRA_APP_NAME, app.getAppName());
        gameIntent.putExtra(Game.EXTRA_APP_UUID, app.getAppUUID());
        gameIntent.putExtra(Game.EXTRA_APP_ID, app.getAppId());
        gameIntent.putExtra(Game.EXTRA_APP_HDR, app.isHdrSupported());
        gameIntent.putExtra(Game.EXTRA_UNIQUEID, managerBinder.getUniqueId());
        gameIntent.putExtra(Game.EXTRA_PC_UUID, computer.uuid);
        gameIntent.putExtra(Game.EXTRA_PC_NAME, computer.name);
        gameIntent.putExtra(Game.EXTRA_VDISPLAY, withVDisplay);
        gameIntent.putExtra(Game.EXTRA_SERVER_COMMANDS, (ArrayList<String>) computer.serverCommands);
        populateDirectCandidateExtras(parent, computer, gameIntent);

        try {
            if (computer.serverCert != null) {
                gameIntent.putExtra(Game.EXTRA_SERVER_CERT, computer.serverCert.getEncoded());
            }
        } catch (CertificateEncodingException e) {
            LimeLog.warning("Certificate encoding failed: " + e.getMessage());
        }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && prefConfig.enableFullExDisplay) {
            Display secondaryDisplay = getSecondaryDisplay(parent);
            if (secondaryDisplay != null) {
                int secondaryDisplayId = secondaryDisplay.getDisplayId();
                gameIntent.putExtra(Game.EXTRA_DISPLAY_ID, secondaryDisplayId);
                Intent touchpadIntent = new Intent(parent, ExternalDisplayControlActivity.class);
                touchpadIntent.putExtra(ExternalDisplayControlActivity.EXTRA_LAUNCH_INTENT, gameIntent);
                return touchpadIntent;
            }
        }

        return gameIntent;
    }

    @RequiresApi(api = Build.VERSION_CODES.O)
    public static void doStart(
            Activity parent,
            NvApp app,
            ComputerDetails computer,
            ComputerManagerService.ComputerManagerBinder managerBinder,
            boolean withVDisplay
    ) {
        if (computer.state == ComputerDetails.State.OFFLINE || computer.activeAddress == null) {
            Toast.makeText(parent, parent.getString(R.string.pair_pc_offline), Toast.LENGTH_SHORT).show();
            return;
        }

        Intent intent = createStartIntent(parent, app, computer, managerBinder, withVDisplay);
        parent.startActivity(intent);
    }

    public static void doNetworkTest(final Activity parent) {
        new Thread(() -> {
            VibeProgressDialog spinnerDialog = VibeProgressDialog.show(parent,
                    parent.getResources().getString(R.string.nettest_title_waiting),
                    parent.getResources().getString(R.string.nettest_text_waiting),
                    false);

            int ret = MoonBridge.testClientConnectivity(CONNECTION_TEST_SERVER, 443, MoonBridge.ML_PORT_FLAG_ALL);
            spinnerDialog.dismiss();

            String dialogSummary;
            if (ret == MoonBridge.ML_TEST_RESULT_INCONCLUSIVE) {
                dialogSummary = parent.getResources().getString(R.string.nettest_text_inconclusive);
            } else if (ret == 0) {
                dialogSummary = parent.getResources().getString(R.string.nettest_text_success);
            } else {
                dialogSummary = parent.getResources().getString(R.string.nettest_text_failure);
                dialogSummary += MoonBridge.stringifyPortFlags(ret, "\n");
            }

            Dialog.displayDialog(parent,
                    parent.getResources().getString(R.string.nettest_title_done),
                    dialogSummary,
                    false);
        }).start();
    }

    public static void doQuit(
            final Activity parent,
            final NvHTTP httpConn,
            final String appName,
            final Runnable onComplete,
            final Runnable onFail
    ) {
        parent.runOnUiThread(() -> Toast.makeText(
                parent,
                parent.getResources().getString(R.string.applist_quit_app) + " " + appName + "...",
                Toast.LENGTH_SHORT).show());
        new Thread(() -> {
            String message;
            boolean success = false;
            try {
                success = httpConn.quitApp();
                message = parent.getString(success ? R.string.applist_quit_success : R.string.applist_quit_fail)
                        + " " + appName;
            } catch (HostHttpResponseException e) {
                if (e.getErrorCode() == 599) {
                    message = parent.getString(R.string.vv_apps_quit_other_device, e.getErrorCode());
                } else {
                    message = e.getMessage();
                }
            } catch (UnknownHostException e) {
                message = parent.getResources().getString(R.string.error_unknown_host);
            } catch (FileNotFoundException e) {
                message = parent.getResources().getString(R.string.error_404);
            } catch (IOException | XmlPullParserException | RuntimeException e) {
                message = e.getMessage();
            }
            finishQuit(parent, success ? onComplete : onFail, message);
        }, "AppQuit").start();
    }

    private static void finishQuit(Activity parent, @Nullable Runnable callback, @Nullable String message) {
        parent.runOnUiThread(() -> {
            if (callback != null) callback.run();
            if (!parent.isFinishing() && !parent.isDestroyed()) {
                String text = message == null || message.isEmpty() ? parent.getString(R.string.applist_quit_fail) : message;
                Toast.makeText(parent, text, Toast.LENGTH_LONG).show();
            }
        });
    }

    public static void doQuit(
            final Activity parent,
            final ComputerDetails computer,
            final NvApp app,
            @Nullable final ComputerManagerService.ComputerManagerBinder managerBinder,
            @Nullable final Runnable onSettled
    ) {
        if (managerBinder == null) {
            finishQuit(parent, onSettled, parent.getString(R.string.error_manager_not_running));
            return;
        }
        if (computer == null || computer.state != ComputerDetails.State.ONLINE || computer.activeAddress == null) {
            finishQuit(parent, onSettled, parent.getString(R.string.pair_pc_offline));
            return;
        }
        if (computer.pairState != PairingManager.PairState.PAIRED
                || VibeEd25519IdentityManager.requiresPairing(parent, computer.uuid)) {
            finishQuit(parent, onSettled, parent.getString(R.string.vv_pair_again));
            return;
        }
        try {
            NvHTTP httpConn = new NvHTTP(
                    ServerHelper.getCurrentAddressFromComputer(computer),
                    computer.httpsPort,
                    managerBinder.getUniqueId(),
                    computer.serverCert,
                    PlatformBinding.getCryptoProvider(parent)
            );
            doQuit(parent, httpConn, app.getAppName(), onSettled, onSettled);
        } catch (IOException | RuntimeException e) {
            finishQuit(parent, onSettled, e.getMessage());
        }
    }
}

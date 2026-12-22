package com.limelight.easytier;

import android.content.Context;
import android.content.SharedPreferences;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.LimeLog;
import com.limelight.diagnostics.LogSubsystem;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.utils.NetHelper;

import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.function.Consumer;
import java.util.function.Predicate;

/**
 * Persistence and address-resolution store mapping discovered/paired {@link ComputerDetails#uuid}
 * hosts to their EasyTier peer virtual IPv4 bindings and {@link EasyTierLoopbackRegistry} metadata.
 *
 * <p>Enforces two critical routing invariants:</p>
 * <ul>
 *     <li><b>Zero Self-VIP Loopback</b>: Rejects any attempt to bind a remote host UUID to this
 *         Android node's own EasyTier virtual IPv4 ({@code isLocalSelfVip}).</li>
 *     <li><b>Explicit Unbind Tombstones</b>: Preserves {@link HostBindingRecord#clearedTombstone()}
 *         when a user clears a host's EasyTier IP so background {@link EasyTierPollHelper} scans do
 *         not silently re-attach the cleared tunnel binding unless the host is deleted completely.</li>
 * </ul>
 */
final class EasyTierHostBindingStore {
    private static final String HOST_BINDINGS_PREFS = "easytier_host_bindings";

    private final Context appContext;
    private final EasyTierLoopbackRegistry loopbackRegistry;
    private final Map<String, HostBindingRecord> hostBindingCache = new ConcurrentHashMap<>();
    private final AtomicBoolean bindingsPreloaded = new AtomicBoolean(false);

    EasyTierHostBindingStore(@NonNull Context appContext, @NonNull EasyTierLoopbackRegistry loopbackRegistry) {
        this.appContext = appContext;
        this.loopbackRegistry = loopbackRegistry;
    }

    /** Lazily hydrates persisted per-UUID bindings into memory and preloads {@link EasyTierLoopbackRegistry}. */
    void ensurePreloaded() {
        if (bindingsPreloaded.compareAndSet(false, true)) {
            SharedPreferences prefs = appContext.getSharedPreferences(HOST_BINDINGS_PREFS, Context.MODE_PRIVATE);
            hostBindingCache.clear();
            for (Map.Entry<String, ?> entry : prefs.getAll().entrySet()) {
                if (entry.getKey() != null && entry.getValue() instanceof String) {
                    HostBindingRecord record = HostBindingRecord.decode((String) entry.getValue());
                    if (record != null) {
                        hostBindingCache.put(entry.getKey(), record);
                        if (record.isActive()) {
                            loopbackRegistry.preloadHostMetadata(
                                    record.virtualIp, record.baseHttpPort, record.httpsPort);
                        }
                    }
                }
            }
        }
    }

    /**
     * Persists, updates, tombstones, or deletes the EasyTier peer virtual IPv4 binding for
     * {@code computerUuid}.
     *
     * @return {@code true} if the binding changed and the EasyTier controller should reconcile
     */
    boolean bindComputerVirtualIp(
            @NonNull String computerUuid,
            @Nullable String rawVirtualIp,
            int basePort,
            int httpsPort,
            boolean removeEntryCompletely,
            @NonNull Predicate<String> isLocalSelfVip,
            @NonNull Consumer<String> onRemovedActiveVip
    ) {
        ensurePreloaded();
        SharedPreferences prefs = appContext.getSharedPreferences(HOST_BINDINGS_PREFS, Context.MODE_PRIVATE);
        HostBindingRecord previous = hostBindingCache.get(computerUuid);
        String cleanIp = EasyTierLoopbackRegistry.normalizeIpv4Literal(rawVirtualIp);
        if (cleanIp != null && isLocalSelfVip.test(cleanIp)) {
            LimeLog.warn(LogSubsystem.EASYTIER, "ET_BIND_SELF_VIP_REJECTED",
                    "Refusing to bind host " + computerUuid + " to local EasyTier peer IP " + cleanIp);
            return false;
        }
        if (cleanIp == null) {
            if (removeEntryCompletely) {
                hostBindingCache.remove(computerUuid);
                prefs.edit().remove(computerUuid).apply();
            } else {
                HostBindingRecord tombstone = HostBindingRecord.clearedTombstone();
                hostBindingCache.put(computerUuid, tombstone);
                prefs.edit().putString(computerUuid, tombstone.encodeJson()).apply();
            }
            if (previous != null && previous.isActive()) {
                loopbackRegistry.unregisterHost(previous.virtualIp);
                onRemovedActiveVip.accept(previous.virtualIp);
            }
        } else {
            int port = basePort > 0 ? basePort : EasyTierLoopbackRegistry.DEFAULT_HTTP_PORT;
            int effectiveHttps = httpsPort > 0 ? httpsPort : (previous != null ? previous.httpsPort : 0);
            if (previous != null && previous.isActive() && cleanIp.equals(previous.virtualIp)
                    && port == previous.baseHttpPort && effectiveHttps == previous.httpsPort) {
                loopbackRegistry.registerHost(cleanIp, port, effectiveHttps);
                return false;
            }
            HostBindingRecord record = HostBindingRecord.active(cleanIp, port, effectiveHttps);
            hostBindingCache.put(computerUuid, record);
            prefs.edit().putString(computerUuid, record.encodeJson()).apply();
            if (previous != null && previous.isActive() && !cleanIp.equals(previous.virtualIp)
                    && !isPersistedActiveVirtualIp(previous.virtualIp)) {
                loopbackRegistry.unregisterHost(previous.virtualIp);
                onRemovedActiveVip.accept(previous.virtualIp);
            }
            loopbackRegistry.registerHost(cleanIp, port, effectiveHttps);
        }
        return true;
    }

    @Nullable
    HostBindingRecord getRecord(@Nullable String computerUuid) {
        if (computerUuid == null || computerUuid.isEmpty()) {
            return null;
        }
        ensurePreloaded();
        return hostBindingCache.get(computerUuid);
    }

    boolean isPersistedActiveVirtualIp(@NonNull String cleanIp) {
        ensurePreloaded();
        for (HostBindingRecord rec : hostBindingCache.values()) {
            if (rec != null && rec.isActive() && cleanIp.equals(rec.virtualIp)) {
                return true;
            }
        }
        return false;
    }

    /**
     * Resolves the Route A+ tunnel target address for {@code details}, registering its port family
     * in {@link EasyTierLoopbackRegistry} and ensuring the capability pipe is running.
     */
    @Nullable
    ComputerDetails.AddressTuple resolveTunnelAddress(
            @NonNull ComputerDetails details,
            @NonNull EasyTierConfig config,
            @NonNull Predicate<String> isLocalSelfVip,
            @NonNull Runnable ensureInstanceReconciled
    ) {
        ensurePreloaded();
        if (!config.isReadyToStart()) {
            return null;
        }
        HostBindingRecord persisted = details.uuid != null ? hostBindingCache.get(details.uuid) : null;
        if (persisted != null && persisted.cleared) {
            details.easyTierAddress = null;
            return null;
        }

        ComputerDetails.AddressTuple virtualTarget = details.easyTierAddress;
        if (virtualTarget == null && persisted != null && persisted.isActive()) {
            virtualTarget = persisted.toAddressTuple();
            details.easyTierAddress = virtualTarget;
        }
        if (virtualTarget == null || isLocalSelfVip.test(virtualTarget.address)) {
            if (virtualTarget != null) {
                details.easyTierAddress = null;
            }
            return null;
        }

        int effectiveHttps = details.httpsPort > 0
                ? details.httpsPort
                : (persisted != null ? persisted.httpsPort : 0);

        if (details.uuid != null && details.httpsPort > 0
                && (persisted == null || (persisted.isActive() && persisted.httpsPort != details.httpsPort))) {
            HostBindingRecord updated = HostBindingRecord.active(
                    virtualTarget.address, virtualTarget.port, details.httpsPort);
            hostBindingCache.put(details.uuid, updated);
            appContext.getSharedPreferences(HOST_BINDINGS_PREFS, Context.MODE_PRIVATE)
                    .edit()
                    .putString(details.uuid, updated.encodeJson())
                    .apply();
        }

        EasyTierLoopbackRegistry.HostBinding binding = loopbackRegistry.registerHost(
                virtualTarget.address,
                virtualTarget.port,
                effectiveHttps
        );
        if (binding == null) {
            return null;
        }
        ensureInstanceReconciled.run();
        return new ComputerDetails.AddressTuple(virtualTarget.address, virtualTarget.port);
    }

    /**
     * Attaches an EasyTier virtual-IP candidate during manual PC entry whenever an explicit
     * {@code et://} scheme is given or {@code rawHost} is an off-subnet RFC1918/CGNAT IPv4 while
     * EasyTier is configured and ready.
     */
    void prepareManualComputer(
            @NonNull ComputerDetails details,
            @NonNull String rawHost,
            int port,
            boolean explicitEtScheme,
            @NonNull EasyTierConfig config,
            @NonNull Predicate<String> isLocalSelfVip,
            @NonNull Runnable reconcileBlocking
    ) {
        ensurePreloaded();
        String cleanIp = EasyTierLoopbackRegistry.normalizeIpv4Literal(rawHost);
        if (cleanIp == null || isLocalSelfVip.test(cleanIp)) {
            return;
        }
        boolean shouldAttachTunnel = explicitEtScheme
                || (config.isReadyToStart()
                && NetHelper.isPrivateOrCgnatIpv4(cleanIp)
                && !NetHelper.isIpv4OnActiveLocalSubnet(cleanIp));

        if (shouldAttachTunnel) {
            int normalizedPort = port > 0 ? port : EasyTierLoopbackRegistry.DEFAULT_HTTP_PORT;
            details.easyTierAddress = new ComputerDetails.AddressTuple(cleanIp, normalizedPort);
            loopbackRegistry.registerHost(cleanIp, normalizedPort, 0);
            loopbackRegistry.promoteActiveHost(cleanIp);
            if (explicitEtScheme) {
                details.manualAddress = null;
            }
            reconcileBlocking.run();
        }
    }
}

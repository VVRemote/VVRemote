package com.limelight.vibe;

import android.text.Editable;
import android.widget.EditText;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import java.util.Arrays;
import java.util.Collections;
import java.util.HashSet;
import java.util.Locale;
import java.util.Set;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * Enforces the VSP/1 v1.2 Client Short-PIN Non-Retry Iron Rule ({@code [P1-4]}):
 * whenever pairing <b>without</b> a pre-pinned {@code server_ed25519_pubkey} ({@code fp}) using a
 * short manual PIN ({@code < 16} characters), any failure (timeout, network error, bad MAC/confirm,
 * or invalid host public key) immediately zeroes the PIN buffer in memory, clears any bound UI
 * {@link Editable}, and permanently quarantines that attempt so the client NEVER automatically
 * retries in the background with the same PIN (zero MITM online brute-force oracle).
 */
public final class VibeManualPinPairingGuard {

    public interface NativePairTransport {
        @Nullable
        String pairOnce(
                @NonNull String serverAddr,
                long identityHandle,
                @NonNull String deviceUuid,
                @NonNull String secretPinOrToken
        ) throws Exception;
    }

    /**
     * Single-use mutable credential container whose underlying {@code char[]} is zero-scrubbed
     * immediately after a single unpinned short-PIN pairing attempt (or on any failure).
     */
    public static final class ShortPinCredential {
        private final char[] secretChars;
        @Nullable
        private Editable boundUiEditable;
        private final AtomicBoolean consumedOrScrubbed = new AtomicBoolean(false);

        private ShortPinCredential(@NonNull char[] chars, @Nullable Editable uiEditable) {
            this.secretChars = Arrays.copyOf(chars, chars.length);
            Arrays.fill(chars, '\0');
            this.boundUiEditable = uiEditable;
        }

        @NonNull
        public static ShortPinCredential fromCharArray(@NonNull char[] pinChars) {
            return new ShortPinCredential(pinChars, null);
        }

        @NonNull
        public static ShortPinCredential captureAndClearEditText(@NonNull EditText pinInput) {
            Editable editable = pinInput.getText();
            int len = editable != null ? editable.length() : 0;
            char[] extracted = new char[len];
            if (editable != null && len > 0) {
                editable.getChars(0, len, extracted, 0);
            }
            return new ShortPinCredential(extracted, editable);
        }

        public int length() {
            return consumedOrScrubbed.get() ? 0 : secretChars.length;
        }

        public boolean isScrubbed() {
            return consumedOrScrubbed.get();
        }

        public boolean isAllZeroedInMemoryForTest() {
            for (char c : secretChars) {
                if (c != '\0') {
                    return false;
                }
            }
            return true;
        }

        public void scrubNow() {
            consumedOrScrubbed.set(true);
            Arrays.fill(secretChars, '\0');
            Editable ed = boundUiEditable;
            boundUiEditable = null;
            if (ed != null) {
                for (int i = 0; i < ed.length(); i++) {
                    ed.replace(i, i + 1, "0");
                }
                ed.clear();
            }
        }

        @NonNull
        String consumeSingleUseSecret(boolean alwaysInvalidateForShortUnpinned) {
            if (consumedOrScrubbed.get() || secretChars.length == 0) {
                scrubNow();
                throw new IllegalStateException(
                        "Short manual PIN is scrubbed/consumed; fresh user PIN input is required");
            }
            if (alwaysInvalidateForShortUnpinned && !consumedOrScrubbed.compareAndSet(false, true)) {
                scrubNow();
                throw new IllegalStateException(
                        "Short manual PIN single-attempt lock tripped; automatic retry is forbidden");
            }
            return new String(secretChars);
        }
    }

    private final Set<String> awaitingFreshUserPinEndpoints =
            Collections.synchronizedSet(new HashSet<>());

    public static boolean isUnpinnedShortPin(
            @Nullable String prePinnedServerPubKeyHex,
            int secretLength
    ) {
        boolean hasPrePinnedFp = VibeEd25519IdentityManager.isValidHex64(
                prePinnedServerPubKeyHex != null ? prePinnedServerPubKeyHex.trim() : null);
        return !hasPrePinnedFp && secretLength < VibeProtocolConstants.MIN_ENROLLMENT_TOKEN_LENGTH;
    }

    public boolean requiresFreshUserPinInput(@NonNull String serverAddr) {
        return awaitingFreshUserPinEndpoints.contains(normalizeEndpoint(serverAddr));
    }

    public void clearFreshInputRequirementOnNewUserEntry(@NonNull String serverAddr) {
        awaitingFreshUserPinEndpoints.remove(normalizeEndpoint(serverAddr));
    }

    /**
     * Executes at most ONE pairing handshake and enforces immediate PIN zeroization + zero
     * background retry whenever an unpinned short manual PIN ({@code < 16} chars) fails.
     *
     * @return verified 64-char lowercase hex server Ed25519 public key on success
     */
    @NonNull
    public String executeSingleAttemptPair(
            @NonNull VibeEd25519IdentityManager identityManager,
            @NonNull String serverAddr,
            @Nullable String prePinnedServerPubKeyHex,
            @NonNull ShortPinCredential credential,
            int defaultPermissionsMask,
            @NonNull NativePairTransport transport
    ) {
        String cleanEndpoint = VibeNetworkPolicy.normalizeSocketEndpoint(
                serverAddr, VibeProtocolConstants.DEFAULT_VSP_QUIC_UDP_PORT);
        if (cleanEndpoint.isEmpty()) {
            credential.scrubNow();
            throw new IllegalArgumentException("serverAddr must not be empty");
        }
        if (credential.isScrubbed() || credential.length() == 0) {
            credential.scrubNow();
            throw new IllegalStateException(
                    "Short manual PIN is empty or already scrubbed; fresh user input is required");
        }

        final int rawLen = credential.length();
        final boolean unpinnedShortPin = isUnpinnedShortPin(prePinnedServerPubKeyHex, rawLen);
        final String normKey = normalizeEndpoint(cleanEndpoint);

        try {
            String oneShotSecret = credential.consumeSingleUseSecret(unpinnedShortPin);
            long idHandle = identityManager.getActiveNativeIdentityHandle();
            String deviceUuid = identityManager.getOrCreateDeviceUuid();
            String returnedPubHex = transport.pairOnce(cleanEndpoint, idHandle, deviceUuid, oneShotSecret);
            if (returnedPubHex == null || !VibeEd25519IdentityManager.isValidHex64(returnedPubHex.trim())) {
                throw new IllegalStateException("VSP/1 PAKE pairing failed or returned invalid host key");
            }
            String cleanServerHex = returnedPubHex.trim().toLowerCase(Locale.ROOT);
            if (prePinnedServerPubKeyHex != null && !prePinnedServerPubKeyHex.trim().isEmpty()) {
                if (!cleanServerHex.equalsIgnoreCase(prePinnedServerPubKeyHex.trim())) {
                    throw new SecurityException("Pre-pinned server Ed25519 fingerprint mismatch during PAKE");
                }
            }
            identityManager.acceptManualPin(cleanEndpoint, cleanServerHex, defaultPermissionsMask);
            awaitingFreshUserPinEndpoints.remove(normKey);
            return cleanServerHex;
        } catch (RuntimeException e) {
            if (unpinnedShortPin) {
                awaitingFreshUserPinEndpoints.add(normKey);
            }
            throw e;
        } catch (Exception e) {
            if (unpinnedShortPin) {
                awaitingFreshUserPinEndpoints.add(normKey);
            }
            throw new IllegalStateException("VSP/1 pairing failed without retry: " + e.getMessage(), e);
        } finally {
            credential.scrubNow();
        }
    }

    @NonNull
    private static String normalizeEndpoint(@NonNull String addr) {
        return VibeNetworkPolicy.normalizeSocketEndpoint(
                addr, VibeProtocolConstants.DEFAULT_VSP_QUIC_UDP_PORT).toLowerCase(Locale.ROOT);
    }
}

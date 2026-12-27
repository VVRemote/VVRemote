package com.limelight.preferences;

import static org.junit.Assert.*;

import android.content.Intent;
import android.content.pm.PackageManager;
import android.net.Uri;
import android.os.Bundle;
import android.os.Looper;
import android.widget.TextView;

import androidx.appcompat.app.AlertDialog;

import com.limelight.R;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.utils.SafeServiceBinder;
import com.limelight.vibe.ExternalPairingLink;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowDialog;
import org.robolectric.shadows.ShadowLog;
import org.robolectric.util.ReflectionHelpers;

import java.util.concurrent.BlockingQueue;

/** Robolectric leaves the device service disconnected. No test performs real enrollment. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, application = android.app.Application.class, shadows = ShadowMoonBridge.class)
public class ExternalPairingConsentTest {
    private static final String TOKEN = "b3".repeat(16);
    private static final String KEY = "a2".repeat(28) + "d4".repeat(4);
    private static final String LINK = "vsp://pair?host=192.0.2.10%3A47999&fp=" + KEY + "&token=" + TOKEN;
    private static final String MESH = LINK + "&room=example&secret=synthetic-room-secret&mesh=10.144.8.5"
            + "&peers=" + Uri.encode("udp://mesh.invalid:11010");

    private static Intent view(String link) {
        return new Intent(Intent.ACTION_VIEW, Uri.parse(link));
    }

    private static void idle() {
        Shadows.shadowOf(Looper.getMainLooper()).idle();
    }

    private static AlertDialog prompt() {
        AlertDialog dialog = (AlertDialog) ShadowDialog.getLatestDialog();
        assertNotNull(dialog);
        assertTrue(dialog.isShowing());
        assertEquals(dialog.getContext().getString(R.string.vv_external_pair_accept),
                dialog.getButton(AlertDialog.BUTTON_POSITIVE).getText().toString());
        return dialog;
    }

    private static String message(AlertDialog dialog) {
        TextView text = dialog.findViewById(android.R.id.message);
        assertNotNull(text);
        return text.getText().toString();
    }

    private static BlockingQueue<String> queue(AddComputerManually owner) {
        return ReflectionHelpers.getField(owner, "computersToAdd");
    }

    private static boolean binding(AddComputerManually owner) {
        SafeServiceBinder<?> service = ReflectionHelpers.getField(owner, "serviceBinder");
        return service.isBindRequested();
    }

    private static void untouched(AddComputerManually owner) {
        assertFalse(binding(owner));
        assertTrue(queue(owner).isEmpty());
        assertNull(owner.findViewById(R.id.hostTextView));
        assertNull(owner.getIntent().getData());
        assertNull(Shadows.shadowOf(owner).getNextStartedActivity());
    }

    @Test public void browsableRoutesKeepPairingSeparateFromLegacyShortcuts() {
        var app = RuntimeEnvironment.getApplication();
        var pm = app.getPackageManager();
        for (String path : new String[] { "vsp://pair", "art://launch", "art://pc.invalid" }) {
            Intent link = view(path).addCategory(Intent.CATEGORY_BROWSABLE).setPackage(app.getPackageName());
            var result = pm.resolveActivity(link, PackageManager.MATCH_DEFAULT_ONLY);
            assertNotNull(result);
            assertEquals(AddComputerManually.class.getName(), result.activityInfo.name);
        }
        Intent unknown = view("vsp://launch").addCategory(Intent.CATEGORY_BROWSABLE)
                .setPackage(app.getPackageName());
        assertNull(pm.resolveActivity(unknown, PackageManager.MATCH_DEFAULT_ONLY));
    }

    @Test public void outsideLinkCannotSubmitBeforeConsentOrAfterRefusal() {
        try (var controller = Robolectric.buildActivity(AddComputerManually.class, view(LINK)).setup()) {
            var owner = controller.get();
            idle();
            untouched(owner);
            AlertDialog dialog = prompt();
            String text = message(dialog);
            assertTrue(text.contains("192.0.2.10:47999"));
            assertTrue(text.contains("a2a2a2a2 · a2a2a2a2 … d4d4d4d4"));
            assertFalse(text.contains(KEY));
            assertFalse(text.contains(TOKEN));
            assertFalse(text.contains("vsp://"));
            var accept = dialog.getButton(AlertDialog.BUTTON_POSITIVE);
            dialog.getButton(AlertDialog.BUTTON_NEGATIVE).performClick();
            idle();
            accept.performClick();
            assertTrue(owner.isFinishing());
            untouched(owner);
            for (var item : ShadowLog.getLogs()) {
                if (item.msg != null) assertFalse(item.msg.contains(TOKEN));
            }
        }
    }

    @Test @Config(qualifiers = "zh-rCN")
    public void meshPreviewShowsTheActualEndpointAndBackCancelsBeforeImport() {
        try (var controller = Robolectric.buildActivity(AddComputerManually.class, view(MESH)).setup()) {
            var owner = controller.get();
            AlertDialog dialog = prompt();
            String text = message(dialog);
            assertTrue(text.contains("组网"));
            assertTrue(text.contains("10.144.8.5:47999"));
            assertFalse(text.contains("192.0.2.10"));
            assertFalse(text.contains("synthetic-room-secret"));
            assertFalse(text.contains("mesh.invalid"));
            assertFalse(text.contains(TOKEN));
            dialog.cancel();
            idle();
            assertTrue(owner.isFinishing());
            untouched(owner);
        }
    }

    @Test public void approvalSubmitsTheOriginalDirectLinkOnceWithoutClosingTheWorker() {
        try (var controller = Robolectric.buildActivity(AddComputerManually.class, view(LINK)).setup()) {
            var owner = controller.get();
            var accept = prompt().getButton(AlertDialog.BUTTON_POSITIVE);
            assertTrue(accept.getFilterTouchesWhenObscured());
            accept.performClick();
            accept.performClick();
            idle();
            assertFalse(owner.isFinishing());
            assertTrue(binding(owner));
            assertEquals(1, queue(owner).size());
            assertTrue(LINK.equals(queue(owner).poll()));
        }
    }

    @Test public void onlyTheCurrentVisiblePromptCanSubmitExactlyOnce() {
        try (var controller = Robolectric.buildActivity(AddComputerManually.class, view(LINK)).setup()) {
            var owner = controller.get();
            var stale = prompt().getButton(AlertDialog.BUTTON_POSITIVE);
            controller.newIntent(view(MESH));
            idle();
            stale.performClick();
            untouched(owner);
            var accept = prompt().getButton(AlertDialog.BUTTON_POSITIVE);
            controller.pause();
            accept.performClick();
            untouched(owner);
            controller.resume();
            accept.performClick();
            accept.performClick();
            assertTrue(binding(owner));
            assertEquals(1, queue(owner).size());
            assertTrue(MESH.equals(queue(owner).poll()));
            assertFalse(owner.isFinishing());
            controller.recreate();
            idle();
            assertTrue(controller.get().isFinishing());
            untouched(controller.get());
        }
    }

    @Test public void recreationKeepsOnlyAnUnapprovedPromptAndProcessDeathDropsTheLink() {
        Bundle saved = new Bundle();
        try (var controller = Robolectric.buildActivity(AddComputerManually.class, view(LINK)).setup()) {
            var stale = prompt().getButton(AlertDialog.BUTTON_POSITIVE);
            controller.recreate();
            idle();
            stale.performClick();
            untouched(controller.get());
            assertTrue(message(prompt()).contains("192.0.2.10:47999"));
            controller.pause().saveInstanceState(saved);
            assertFalse(saved.toString().contains(TOKEN));
        }
        try (var restored = Robolectric.buildActivity(AddComputerManually.class, view(LINK)).create(saved)) {
            assertTrue(restored.get().isFinishing());
            untouched(restored.get());
        }
    }

    @Test public void invalidOrUnrelatedRequestsCannotReachLegacyRouting() {
        var link = new ExternalPairingLink();
        for (String invalid : new String[] { "vsp:invalid", LINK + "#fragment", LINK + "&host=other",
                LINK.replace("pair?", "pair/path?"), LINK.replace("pair?", "other?"),
                LINK.replace("47999", "99999"), LINK.replace("192.0.2.10", "bad%0Aname"),
                LINK + "&mesh=10.144.8.5", LINK.replace(TOKEN, "short") }) {
            assertFalse(link.prepare(Uri.parse(invalid)));
            assertFalse(link.isPending());
        }
        for (Intent intent : new Intent[] { view(LINK.replace("pair?", "launch?")),
                view(LINK).setAction(Intent.ACTION_SEND), view("vsp://pair") }) {
            try (var controller = Robolectric.buildActivity(AddComputerManually.class, intent).create()) {
                assertTrue(controller.get().isFinishing());
                untouched(controller.get());
            }
        }
    }

    @Test @Config(sdk = 28)
    public void userPastedInvitationStillRequiresOnlyTheManualAddButton() {
        try (var controller = Robolectric.buildActivity(AddComputerManually.class).setup()) {
            var owner = controller.get();
            TextView input = owner.findViewById(R.id.hostTextView);
            input.setText(LINK);
            assertTrue(queue(owner).isEmpty());
            owner.findViewById(R.id.addPcButton).performClick();
            assertEquals(1, queue(owner).size());
            assertTrue(LINK.equals(queue(owner).poll()));
        }
    }
}

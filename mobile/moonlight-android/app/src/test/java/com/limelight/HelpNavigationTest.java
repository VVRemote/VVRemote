package com.limelight;

import android.content.Intent;
import android.net.Uri;
import android.view.ViewGroup;
import android.webkit.WebView;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = {28, 33})
public class HelpNavigationTest {
    @Test public void backUsesHistoryBeforeReturningToTheCaller() {
        Intent page = new Intent(Intent.ACTION_VIEW, Uri.parse("about:blank"));
        try (var owner = Robolectric.buildActivity(HelpActivity.class, page).setup()) {
            HelpActivity help = owner.get();
            ViewGroup root = help.findViewById(android.R.id.content);
            WebView browser = (WebView) root.getChildAt(0);
            var web = shadowOf(browser);
            web.setCanGoBack(true);
            browser.getWebViewClient().doUpdateVisitedHistory(browser, "about:blank#details", false);
            help.getOnBackPressedDispatcher().onBackPressed();
            assertEquals(1, web.getGoBackInvocations());
            assertFalse(help.isFinishing());

            web.setCanGoBack(false);
            browser.getWebViewClient().onPageFinished(browser, "about:blank");
            help.getOnBackPressedDispatcher().onBackPressed();
            assertTrue(help.isFinishing());
        }
    }
}

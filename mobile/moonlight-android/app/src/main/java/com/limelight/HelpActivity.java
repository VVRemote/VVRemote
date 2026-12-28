package com.limelight;

import android.graphics.Bitmap;
import android.os.Bundle;
import android.webkit.WebView;
import android.webkit.WebViewClient;

import androidx.activity.OnBackPressedCallback;
import androidx.appcompat.app.AppCompatActivity;

import com.limelight.utils.VibeProgressDialog;

public class HelpActivity extends AppCompatActivity {

    private VibeProgressDialog loadingDialog;
    private WebView webView;

    private final OnBackPressedCallback backInHistory = new OnBackPressedCallback(false) {
        @Override public void handleOnBackPressed() {
            if (webView.canGoBack()) {
                webView.goBack();
            } else {
                setEnabled(false);
                getOnBackPressedDispatcher().onBackPressed();
            }
        }
    };

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);

        webView = new WebView(this);
        setContentView(webView);
        getOnBackPressedDispatcher().addCallback(this, backInHistory);

        // These allow the user to zoom the page
        webView.getSettings().setBuiltInZoomControls(true);
        webView.getSettings().setDisplayZoomControls(false);

        // This sets the view to display the whole page by default
        webView.getSettings().setUseWideViewPort(true);
        webView.getSettings().setLoadWithOverviewMode(true);

        // This allows the links to places on the same page to work
        webView.getSettings().setJavaScriptEnabled(true);

        webView.setWebViewClient(new WebViewClient() {
            @Override
            public void onPageStarted(WebView view, String url, Bitmap favicon) {
                if (loadingDialog == null) {
                    loadingDialog = VibeProgressDialog.show(HelpActivity.this,
                            getResources().getString(R.string.help_loading_title),
                            getResources().getString(R.string.help_loading_msg), false);
                }

                backInHistory.setEnabled(view.canGoBack());
            }

            @Override
            public void onPageFinished(WebView view, String url) {
                if (loadingDialog != null) {
                    loadingDialog.dismiss();
                    loadingDialog = null;
                }

                backInHistory.setEnabled(view.canGoBack());
            }

            @Override
            public void doUpdateVisitedHistory(WebView view, String url, boolean isReload) {
                backInHistory.setEnabled(view.canGoBack());
            }
        });

        webView.loadUrl(getIntent().getData().toString());
    }

}

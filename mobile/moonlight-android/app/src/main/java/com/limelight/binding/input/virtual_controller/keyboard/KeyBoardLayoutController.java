package com.limelight.binding.input.virtual_controller.keyboard;

import android.content.Context;
import android.view.Gravity;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.inputmethod.InputMethodManager;
import android.widget.FrameLayout;

import androidx.annotation.Nullable;
import androidx.core.graphics.Insets;
import androidx.core.view.ViewCompat;
import androidx.core.view.WindowInsetsCompat;

import com.limelight.Game;
import com.limelight.preferences.PreferenceConfiguration;

import java.util.Collections;
import java.util.HashSet;
import java.util.Set;

/** One keyboard surface for the system IME and the PC keyboard on either display. */
public class KeyBoardLayoutController implements PcKeyboardDeck.Listener {
    public static final Set<Integer> SPECIAL_KEY_CODES;
    private final PreferenceConfiguration prefConfig;
    @Nullable private final Game gameHost;
    private ViewCallbacks viewCallbacks;
    private final FrameLayout parent;
    private final PcKeyboardDeck deck;
    private View inputTarget;
    private final InputMethodManager ime;
    public boolean shown;
    private boolean system, sawIme, preferFull, special, preferSpecial;
    private java.util.function.Supplier<KeyBoardController> specialProvider;
    private KeyBoardController specialKeyboard;
    private SpecialKeyActions specialActions;
    private final Runnable openIme = this::showImeWhenFocused;

    static {
        Set<Integer> specials = new HashSet<>();
        specials.add(KeyEvent.KEYCODE_TAB);
        specials.add(KeyEvent.KEYCODE_ENTER);
        specials.add(KeyEvent.KEYCODE_NUMPAD_ENTER);
        specials.add(KeyEvent.KEYCODE_SYSRQ);
        specials.add(KeyEvent.KEYCODE_SPACE);
        specials.add(KeyEvent.KEYCODE_DEL);
        specials.add(KeyEvent.KEYCODE_FORWARD_DEL);
        specials.add(KeyEvent.KEYCODE_ESCAPE);
        specials.add(KeyEvent.KEYCODE_CAPS_LOCK);
        specials.add(KeyEvent.KEYCODE_INSERT);
        specials.add(KeyEvent.KEYCODE_DPAD_UP);
        specials.add(KeyEvent.KEYCODE_DPAD_DOWN);
        specials.add(KeyEvent.KEYCODE_DPAD_LEFT);
        specials.add(KeyEvent.KEYCODE_DPAD_RIGHT);
        specials.add(KeyEvent.KEYCODE_PAGE_UP);
        specials.add(KeyEvent.KEYCODE_PAGE_DOWN);
        specials.add(KeyEvent.KEYCODE_MOVE_HOME);
        specials.add(KeyEvent.KEYCODE_MOVE_END);
        SPECIAL_KEY_CODES = Collections.unmodifiableSet(specials);
    }

    public static boolean containsSpecialKeyCode(int keyCode) {
        return SPECIAL_KEY_CODES.contains(keyCode);
    }

    public KeyBoardLayoutController(FrameLayout layout, Context context, PreferenceConfiguration prefConfig) {
        this(layout, context, prefConfig, (context instanceof Game) ? (Game) context : null);
    }

    public KeyBoardLayoutController(
            FrameLayout layout, Context context, PreferenceConfiguration prefConfig, @Nullable Game gameHost
    ) {
        parent = layout;
        this.gameHost = gameHost;
        this.prefConfig = prefConfig != null
                ? prefConfig
                : ((gameHost != null && gameHost.getPrefConfig() != null)
                ? gameHost.getPrefConfig()
                : PreferenceConfiguration.readPreferences(context));
        ime = (InputMethodManager) context.getSystemService(Context.INPUT_METHOD_SERVICE);
        inputTarget = layout;
        deck = new PcKeyboardDeck(context, this.prefConfig, this);
        deck.setVisibility(View.GONE);
        deck.addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) -> notifyTop());
        ViewCompat.setOnApplyWindowInsetsListener(deck, (v, insets) -> {
            updateInsets(insets);
            return insets;
        });
        parent.addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) -> {
            if (isKeyboardVisible() && (b - t != ob - ot || r - l != or - ol)) {
                updateInsets(ViewCompat.getRootWindowInsets(parent));
            }
        });
    }

    public void setInputTarget(View view) { inputTarget = view == null ? parent : view; }
    @Nullable public Game getGameHost() { return gameHost; }
    public PreferenceConfiguration getPrefConfig() { return prefConfig; }
    public void setViewCallbacks(ViewCallbacks callbacks) { viewCallbacks = callbacks; }
    public boolean isModifierKeyPressed(int keyCode) { return deck.isLatched(keyCode); }
    public boolean isKeyboardVisible() { return shown || system; }
    public boolean isSystemKeyboardOpen() { return system; }

    private void notifyTop() {
        if (viewCallbacks != null) {
            viewCallbacks.onKeyboardTopChanged(deck.getVisibility() == View.VISIBLE ? deck.getTop() : 0);
        }
    }

    public void releaseAllStickyAndPressedKeys(boolean emitRelease) {
        deck.releaseAll(emitRelease);
        if (specialKeyboard != null) specialKeyboard.drainAndReleaseAllElements(emitRelease);
    }

    public void setSpecialProvider(java.util.function.Supplier<KeyBoardController> create) {
        specialProvider = create;
    }

    public boolean isPickingLayout() { return specialActions != null && specialActions.picking(); }
    public boolean isSpecialOpen() { return shown && special; }
    public boolean isFullOpen() { return shown && !special; }

    @Override public void sendKey(int code, boolean down) {
        if (gameHost != null) gameHost.sendOnScreenKey(code, down);
    }

    public void hide(boolean temporary) {
        deck.releaseAll(true);
        inputTarget.removeCallbacks(openIme);
        if (system && ime != null) ime.hideSoftInputFromWindow(inputTarget.getWindowToken(), 0);
        system = sawIme = false;
        if (special && specialActions != null) specialActions.hide();
        deck.setVisibility(View.GONE);
        notifyTop();
        if (!temporary) shown = false;
        if (viewCallbacks != null) viewCallbacks.onKeyboardControllerVisibilityChange(false);
    }

    @Override public void hide() { hide(false); }
    public void show() { switchMode(true); }
    public void showPreferred() { if (preferSpecial) switchSpecial(); else switchMode(preferFull); }
    public void toggleVisibility() { if (isFullOpen()) hide(); else show(); }
    public void toggleSpecial() { if (isSpecialOpen()) hide(); else switchSpecial(); }

    @Override public void switchSpecial() { change(false, true); }
    @Override public void switchMode(boolean useFull) { change(useFull, false); }

    private void change(boolean useFull, boolean useSpecial) {
        boolean open = isKeyboardVisible();
        inputTarget.removeCallbacks(openIme);
        deck.releaseAll(true);
        if (special && specialActions != null) specialActions.hide();
        if (system && (useFull || useSpecial) && ime != null)
            ime.hideSoftInputFromWindow(inputTarget.getWindowToken(), 0);
        special = preferSpecial = useSpecial;
        system = !useFull && !special;
        shown = useFull || special;
        preferFull = useFull;
        sawIme = false;
        if (special) {
            if (specialActions == null) {
                specialKeyboard = specialProvider != null ? specialProvider.get()
                        : new KeyBoardController(null, parent, deck.getContext(), prefConfig, gameHost);
                specialActions = new SpecialKeyActions(deck.getContext(), specialKeyboard, deck,
                        () -> gameHost == null ? null : gameHost.createLayoutGamepad(parent));
            }
            specialActions.show();
        } else deck.updateKeys(useFull);
        deck.setVisibility(View.VISIBLE);
        layout(false);
        notifyTop();
        if (system) {
            inputTarget.setFocusableInTouchMode(true);
            inputTarget.requestFocus();
            inputTarget.post(openIme);
        }
        if (viewCallbacks != null && !open) viewCallbacks.onKeyboardControllerVisibilityChange(true);
    }

    private void showImeWhenFocused() {
        if (!system || ime == null || !ViewCompat.isAttachedToWindow(inputTarget)) return;
        ime.restartInput(inputTarget);
        ime.showSoftInput(inputTarget, 0);
        // Even with a hardware keyboard suppressing the IME, keep the switcher available.
    }

    private int px(int value) {
        return Math.round(value * parent.getResources().getDisplayMetrics().density);
    }

    private void updateInsets(@Nullable WindowInsetsCompat insets) {
        if (insets == null || !isKeyboardVisible() || deck.getParent() == null) return;
        boolean visible = insets.isVisible(WindowInsetsCompat.Type.ime());
        if (system && sawIme && !visible) {
            // The system Back gesture can close the IME without calling the activity.
            system = false;
            hide();
            return;
        }
        if (system && visible) sawIme = true;
        int types = WindowInsetsCompat.Type.navigationBars() | WindowInsetsCompat.Type.displayCutout()
                | WindowInsetsCompat.Type.mandatorySystemGestures();
        if (system) types |= WindowInsetsCompat.Type.ime();
        Insets safe = insets.getInsets(types);
        int[] pos = new int[2];
        parent.getLocationInWindow(pos);
        int covered = parent.getHeight() > 0
                ? Math.max(0, parent.getRootView().getHeight() - pos[1] - parent.getHeight()) : 0;
        int bottom = Math.max(0, safe.bottom - covered);
        FrameLayout.LayoutParams lp = (FrameLayout.LayoutParams) deck.getLayoutParams();
        if (lp.bottomMargin != bottom || lp.leftMargin != safe.left || lp.rightMargin != safe.right) {
            lp.setMargins(safe.left, 0, safe.right, bottom);
            deck.setLayoutParams(lp);
        }
    }

    public void refreshLayout() {
        layout(true);
    }

    private void layout(boolean reload) {
        deck.releaseAll(true);
        if (reload && special && shown && specialActions != null) specialActions.refresh();
        boolean fixed = !system && !special && prefConfig.onscreenKeyboardAutoFitDisabled;
        int width = fixed && prefConfig.onscreenKeyboardWidth != 1000
                ? px(prefConfig.onscreenKeyboardWidth) : ViewGroup.LayoutParams.MATCH_PARENT;
        int screenWidth = parent.getResources().getConfiguration().screenWidthDp;
        deck.configureWidth(width < 0 ? screenWidth : Math.min(prefConfig.onscreenKeyboardWidth, screenWidth));
        int displayHeight = parent.getResources().getDisplayMetrics().heightPixels;
        int height = (system || special) ? ViewGroup.LayoutParams.WRAP_CONTENT
                : fixed ? px(prefConfig.onscreenKeyboardHeight)
                : Math.min(Math.round(displayHeight * 0.65f), Math.max(px(270), displayHeight / 2));
        FrameLayout.LayoutParams params = new FrameLayout.LayoutParams(width, height);
        params.gravity = Gravity.BOTTOM;
        if ("left".equals(prefConfig.onscreenKeyboardAlignMode)) params.gravity |= Gravity.START;
        else if ("right".equals(prefConfig.onscreenKeyboardAlignMode)) params.gravity |= Gravity.END;
        else params.gravity |= Gravity.CENTER_HORIZONTAL;
        deck.setAlpha(system || special ? 1f : prefConfig.oscKeyboardOpacity / 100f);
        if (deck.getParent() == null) parent.addView(deck, params);
        else deck.setLayoutParams(params);
        if (special) deck.bringToFront();
        updateInsets(ViewCompat.getRootWindowInsets(parent));
        ViewCompat.requestApplyInsets(deck);
    }

    public interface ViewCallbacks {
        void onKeyboardControllerVisibilityChange(boolean visible);
        default void onKeyboardTopChanged(int top) {}
    }
}

package com.limelight;

import android.content.Context;

import androidx.annotation.Nullable;

import com.limelight.binding.input.GameInputDevice;
import com.limelight.ui.sidebar.QuickSidebarDrawer;

public class GameMenu implements Game.GameMenuCallbacks {

    public static final long KEY_UP_DELAY = 25;
    public static final String PREF_NAME = "specialPrefs";
    public static final String KEY_NAME = "special_key";

    public static class MenuOption {
        private final String label;
        private final boolean withGameFocus;
        private final Runnable runnable;

        public MenuOption(String label, boolean withGameFocus, Runnable runnable) {
            this.label = label;
            this.withGameFocus = withGameFocus;
            this.runnable = runnable;
        }

        public MenuOption(String label, Runnable runnable) {
            this(label, false, runnable);
        }

        public String getLabel() {
            return label;
        }

        public boolean isWithGameFocus() {
            return withGameFocus;
        }

        @Nullable
        public Runnable getRunnable() {
            return runnable;
        }
    }

    private final QuickSidebarDrawer sidebarDrawer;

    public GameMenu(Game game, Context dialogScreenContext) {
        this.sidebarDrawer = new QuickSidebarDrawer(game, dialogScreenContext);
    }

    public GameMenu(Game game) {
        this(game, game);
    }

    @Override
    public void showMenu(GameInputDevice device) {
        if (sidebarDrawer.isOpen()) {
            sidebarDrawer.hide(true);
        } else {
            sidebarDrawer.show(device);
        }
    }

    @Override
    public void hideMenu() {
        sidebarDrawer.hide(true);
    }

    @Override
    public void hideMenuImmediate() {
        sidebarDrawer.hide(false);
    }

    @Override
    public void refreshStateIfOpen() {
        sidebarDrawer.refreshStateIfOpen();
    }

    @Override
    public boolean isMenuOpen() {
        return sidebarDrawer.isBlockingStreamInput();
    }

    public void onConfigurationChanged() {
        sidebarDrawer.onConfigurationChanged();
    }

    public void destroy() {
        sidebarDrawer.destroy();
    }
}

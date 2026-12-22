package com.limelight;

import android.content.Context;
import android.graphics.drawable.Drawable;
import android.text.TextUtils;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.Menu;
import android.view.MenuItem;
import android.view.View;
import android.view.ViewGroup;
import android.widget.BaseAdapter;
import android.widget.TextView;

import androidx.appcompat.widget.ListPopupWindow;
import androidx.core.content.ContextCompat;

import java.util.function.Consumer;

/** Keep the three-dot actions anchored to the selected device, even if discovery reshuffles the grid. */
final class VibeDeviceMenu {
    private VibeDeviceMenu() {}

    static void show(View anchor, String name, Menu menu, int deleteId, Consumer<MenuItem> action) {
        Context context = anchor.getContext();
        float density = context.getResources().getDisplayMetrics().density;
        int horizontal = Math.round(16 * density);
        int iconSize = Math.round(20 * density);
        ListPopupWindow popup = new ListPopupWindow(context);
        popup.setAnchorView(anchor);
        popup.setModal(true);
        popup.setDropDownGravity(Gravity.END);
        popup.setBackgroundDrawable(ContextCompat.getDrawable(context, R.drawable.vibe_bg_card_static));
        popup.setWidth(Math.min(Math.round(264 * density), anchor.getRootView().getWidth() - 2 * horizontal));
        TextView heading = new TextView(context);
        heading.setText(name);
        heading.setSingleLine();
        heading.setEllipsize(TextUtils.TruncateAt.END);
        heading.setPaddingRelative(horizontal, horizontal, horizontal, horizontal / 2);
        heading.setTextSize(TypedValue.COMPLEX_UNIT_PX, context.getResources().getDimension(R.dimen.stream_settings_summary));
        heading.setTextColor(ContextCompat.getColor(context, R.color.vibe_on_surface_variant));
        popup.setPromptView(heading);
        popup.setAdapter(new BaseAdapter() {
            @Override public int getCount() { return menu.size(); }
            @Override public MenuItem getItem(int position) { return menu.getItem(position); }
            @Override public long getItemId(int position) { return getItem(position).getItemId(); }

            @Override public View getView(int position, View recycled, ViewGroup parent) {
                TextView row = recycled instanceof TextView ? (TextView) recycled : new TextView(context);
                MenuItem item = getItem(position);
                boolean danger = item.getItemId() == deleteId;
                row.setMinHeight(Math.round(48 * density));
                row.setGravity(Gravity.CENTER_VERTICAL);
                row.setPaddingRelative(horizontal, horizontal / 2, horizontal, horizontal / 2);
                row.setText(item.getTitle());
                row.setTextSize(TypedValue.COMPLEX_UNIT_PX, context.getResources().getDimension(R.dimen.stream_settings_option));
                row.setTextColor(ContextCompat.getColor(context, danger ? R.color.vibe_error : R.color.vibe_on_surface));
                Drawable icon = item.getIcon().mutate();
                icon.setTint(ContextCompat.getColor(context, danger ? R.color.vibe_error : R.color.vibe_primary));
                icon.setBounds(0, 0, iconSize, iconSize);
                row.setCompoundDrawablesRelative(icon, null, null, null);
                row.setCompoundDrawablePadding(Math.round(12 * density));
                return row;
            }
        });
        popup.setOnItemClickListener((parent, view, position, id) -> {
            popup.dismiss();
            action.accept(menu.getItem(position));
        });
        popup.show();
    }
}

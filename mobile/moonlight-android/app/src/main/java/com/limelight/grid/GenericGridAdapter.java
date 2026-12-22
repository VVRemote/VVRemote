package com.limelight.grid;

import android.content.Context;
import android.view.LayoutInflater;
import android.view.View;
import android.view.ViewGroup;
import android.widget.BaseAdapter;
import android.widget.ImageView;
import android.widget.ProgressBar;
import android.widget.RelativeLayout;
import android.widget.TextView;

import com.limelight.R;

import java.util.ArrayList;

public abstract class GenericGridAdapter<T> extends BaseAdapter {
    protected final Context context;
    private int layoutId;
    final ArrayList<T> itemList = new ArrayList<>();
    private final LayoutInflater inflater;

    private static final class GridViewHolder {
        final int inflatedLayoutId;
        final ImageView imgView;
        final RelativeLayout gridMask;
        final ImageView overlayView;
        final TextView txtView;
        final ProgressBar prgView;

        GridViewHolder(View root, int inflatedLayoutId) {
            this.inflatedLayoutId = inflatedLayoutId;
            this.imgView = root.findViewById(R.id.grid_image);
            this.gridMask = root.findViewById(R.id.grid_mask);
            this.overlayView = root.findViewById(R.id.grid_overlay);
            this.txtView = root.findViewById(R.id.grid_text);
            this.prgView = root.findViewById(R.id.grid_spinner);
        }
    }

    GenericGridAdapter(Context context, int layoutId) {
        this.context = context;
        this.layoutId = layoutId;
        this.inflater = (LayoutInflater) context.getSystemService(Context.LAYOUT_INFLATER_SERVICE);
    }

    void setLayoutId(int layoutId) {
        if (layoutId != this.layoutId) {
            this.layoutId = layoutId;
            notifyDataSetInvalidated();
        }
    }

    public void clear() {
        itemList.clear();
    }

    @Override
    public int getCount() {
        return itemList.size();
    }

    @Override
    public Object getItem(int i) {
        return itemList.get(i);
    }

    @Override
    public boolean hasStableIds() {
        return true;
    }

    @Override
    public long getItemId(int i) {
        if (i < 0 || i >= itemList.size()) {
            return -1L;
        }
        T item = itemList.get(i);
        return item != null ? (item.hashCode() & 0xFFFFFFFFL) : i;
    }

    public abstract void populateView(View parentView, ImageView imgView, RelativeLayout gridMask, ProgressBar prgView, TextView txtView, ImageView overlayView, T obj);

    @Override
    public View getView(int i, View convertView, ViewGroup viewGroup) {
        GridViewHolder holder = convertView != null && (convertView.getTag() instanceof GridViewHolder)
                ? (GridViewHolder) convertView.getTag()
                : null;
        if (convertView == null || holder == null || holder.inflatedLayoutId != layoutId) {
            convertView = inflater.inflate(layoutId, viewGroup, false);
            holder = new GridViewHolder(convertView, layoutId);
            convertView.setTag(holder);
        }

        populateView(
                convertView,
                holder.imgView,
                holder.gridMask,
                holder.prgView,
                holder.txtView,
                holder.overlayView,
                itemList.get(i)
        );

        return convertView;
    }
}

package com.limelight.binding.video;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.text.SpannableStringBuilder;
import android.text.Spanned;
import android.text.TextUtils;
import android.text.style.LineHeightSpan;
import android.text.style.ReplacementSpan;
import android.widget.TextView;

import androidx.annotation.Nullable;
import androidx.annotation.StringRes;

import com.limelight.R;
import com.limelight.binding.video.VideoPerfHudFormatter.PerfHudSnapshot;
import com.limelight.utils.Stereo3DRenderer;

import java.util.Locale;

import static com.limelight.binding.video.VideoPerfHudFormatter.appendStereo3DMetrics;
import static com.limelight.binding.video.VideoPerfHudFormatter.formatBandwidthRate;
import static com.limelight.binding.video.VideoPerfHudFormatter.formatMicros;
import static com.limelight.binding.video.VideoPerfHudFormatter.gapRate;
import static com.limelight.binding.video.VideoPerfHudFormatter.jitter;
import static com.limelight.binding.video.VideoPerfHudFormatter.roundTrip;
import static com.limelight.binding.video.VideoPerfHudFormatter.sanitizeFinite;

/** A label and its value wrap together. The numeric slot stays right aligned
 * even when a font ignores tabular figures, or the sample is unavailable. */
public final class CompactHudText {
    private static final String MS = "888.88 ms", LOSS = "888.88%", RATE = "888.8/s";
    private final Context context;
    private final SpannableStringBuilder text = new SpannableStringBuilder();

    private CompactHudText(Context context) {
        this.context = context;
    }

    static final class Cell extends ReplacementSpan {
        private final String label, value, reserve;

        Cell(String label, String value, String reserve) {
            this.label = label;
            this.value = value;
            this.reserve = reserve;
        }

        @Override public int getSize(Paint paint, CharSequence text, int start, int end,
                                     @Nullable Paint.FontMetricsInt metrics) {
            if (metrics != null) paint.getFontMetricsInt(metrics);
            float number = Math.max(paint.measureText(reserve), paint.measureText(value));
            return (int) Math.ceil(paint.measureText(label) + number + paint.getTextSize());
        }

        @Override public void draw(Canvas canvas, CharSequence text, int start, int end,
                                   float x, int top, int baseline, int bottom, Paint paint) {
            float inset = paint.getTextSize() * .3f;
            canvas.drawText(label, x + inset, baseline, paint);
            float right = x + getSize(paint, text, start, end, null) - inset;
            canvas.drawText(value, right - paint.measureText(value), baseline, paint);
        }
    }

    private void add(@StringRes int id, String value, String reserve) {
        String label = context.getString(id);
        if (text.length() > 0 && text.charAt(text.length() - 1) != '\n') text.append(' ');
        int start = text.length();
        text.append(label).append(' ').append(value);
        text.setSpan(new Cell(label, value, reserve), start, text.length(), Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
    }

    private void timing(long info, boolean quic) {
        add(R.string.hud_compact_rtt, roundTrip(context, info, quic), MS);
        if (quic) add(R.string.hud_compact_jitter, jitter(info), MS);
    }

    public static CharSequence networkSummary(Context context, long timing) {
        CompactHudText row = new CompactHudText(context);
        row.timing(timing, true);
        return row.text;
    }

    private void primary(PerfHudSnapshot s) {
        String bandwidth = formatBandwidthRate(s.previousNetBytes, s.currentNetBytes);
        add(R.string.perf_overlay_lite_bandwidth, bandwidth == null ? "—" : bandwidth, "888.88M/s");
        timing(s.rttInfo, s.quic);
        add(R.string.hud_compact_decode, s.decoderSamples > 0 ? formatMicros(s.meanDecodeUs) : "—", MS);
        if (s.quic) {
            add(R.string.hud_compact_datagrams, s.mediaLoss < 0 ? "—" :
                    gapRate(s.mediaLoss >>> 32, s.mediaLoss & 0xffffffffL), LOSS);
        }
        add(s.quic ? R.string.hud_compact_gaps : R.string.perf_overlay_lite_packet_loss,
                gapRate(s.framesLost, s.totalFrames), LOSS);
        float fps = sanitizeFinite(s.quic ? s.renderedFps : s.totalFps);
        add(R.string.hud_compact_render, String.format(Locale.US, "%.2f FPS", fps), "888.88 FPS");
    }

    private static String interval(long micros) {
        return micros > 0 ? formatMicros(micros) : "—";
    }

    private void secondary(PerfHudSnapshot s) {
        float submitted = sanitizeFinite(s.submittedPerSecond);
        float received = sanitizeFinite(s.updatesPerSecond);
        boolean patches = submitted > 0 || received > 0;
        boolean swipe = s.quic && (s.swipeInputUs > 0 || s.swipeReceiveUs > 0 || s.swipeSubmitUs > 0);
        if (patches || swipe) {
            add(R.string.hud_compact_sent_updates, patches ? String.format(Locale.US, "%.1f/s", submitted) : "—", RATE);
            add(R.string.hud_compact_received_updates, patches ? String.format(Locale.US, "%.1f/s", received) : "—", RATE);
            if (s.quic) {
                add(R.string.hud_compact_swipe_touch, interval(s.swipeInputUs), MS);
                add(R.string.hud_compact_swipe_receive, interval(s.swipeReceiveUs), MS);
                add(R.string.hud_compact_swipe_submit, interval(s.swipeSubmitUs), MS);
            }
        }
        if (Stereo3DRenderer.isActive) {
            StringBuilder stereo = new StringBuilder();
            appendStereo3DMetrics(context, stereo);
            text.append(stereo);
        }
    }

    public static CharSequence format(TextView target, PerfHudSnapshot snapshot, boolean bottom,
                                      @Nullable String probe) {
        Context context = target.getContext();
        CompactHudText main = new CompactHudText(context);
        CompactHudText more = new CompactHudText(context);
        main.primary(snapshot);
        more.secondary(snapshot);
        // Keep the main row against the selected screen edge. The other rows
        // grow into the picture, including the optional network debug line.
        if (more.text.length() > 0) {
            if (bottom) main.text.insert(0, more.text.append('\n'));
            else main.text.append('\n').append(more.text);
        }
        if (!TextUtils.isEmpty(probe)) {
            if (bottom) main.text.insert(0, probe + "\n");
            else main.text.append('\n').append(probe);
        }
        // Android can select different font metrics for a single line and
        // a paragraph with fallback glyphs. Anchor both to the same baseline.
        Paint paint = target.getPaint();
        int ascent = Math.min((int) Math.floor(paint.ascent()), -(int) Math.ceil(paint.getTextSize()));
        int descent = Math.max((int) Math.ceil(paint.descent()), (int) Math.ceil(paint.getTextSize() * .3f));
        LineHeightSpan metrics = (text, start, end, spanStart, lineTop, fm) -> {
            fm.top = fm.ascent = ascent;
            fm.bottom = fm.descent = descent;
        };
        main.text.setSpan(metrics, 0, main.text.length(), Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        return main.text;
    }
}

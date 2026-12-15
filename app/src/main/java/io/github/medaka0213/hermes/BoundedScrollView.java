package io.github.medaka0213.hermes;

import android.content.Context;
import android.widget.ScrollView;

/** A panel outside the transcript may only take part of the screen; the rest scrolls inside it. */
final class BoundedScrollView extends ScrollView {
    BoundedScrollView(Context context) { super(context); }

    @Override protected void onMeasure(int width, int height) {
        var screen = getResources().getDisplayMetrics();
        int max = Math.min(Math.round(200 * screen.density), Math.round(screen.heightPixels * 0.28f));
        if (MeasureSpec.getMode(height) != MeasureSpec.UNSPECIFIED) max = Math.min(max, MeasureSpec.getSize(height));
        super.onMeasure(width, MeasureSpec.makeMeasureSpec(max, MeasureSpec.AT_MOST));
    }
}

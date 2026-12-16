package io.github.medaka0213.hermes;

import android.content.Context;
import android.util.AttributeSet;
import android.widget.ScrollView;

/** A panel outside the transcript may only take part of the screen; the rest scrolls inside it. */
public final class BoundedScrollView extends ScrollView {
    private final int maxDp;
    private final float maxFraction;

    /** A status panel that sits beside the conversation. */
    public BoundedScrollView(Context context) {
        super(context);
        maxDp = 200;
        maxFraction = 0.28f;
        // Inside the scrolling panel area a drag moves this first, then the area around it.
        setNestedScrollingEnabled(true);
    }

    /** A card in the layout that waits for the user's answer, so it may be taller. */
    public BoundedScrollView(Context context, AttributeSet attributes) {
        super(context, attributes);
        maxDp = 320;
        maxFraction = 0.38f;
        setNestedScrollingEnabled(true);
    }

    @Override protected void onMeasure(int width, int height) {
        var screen = getResources().getDisplayMetrics();
        int max = Math.min(Math.round(maxDp * screen.density), Math.round(screen.heightPixels * maxFraction));
        if (MeasureSpec.getMode(height) != MeasureSpec.UNSPECIFIED) max = Math.min(max, MeasureSpec.getSize(height));
        super.onMeasure(width, MeasureSpec.makeMeasureSpec(max, MeasureSpec.AT_MOST));
    }
}

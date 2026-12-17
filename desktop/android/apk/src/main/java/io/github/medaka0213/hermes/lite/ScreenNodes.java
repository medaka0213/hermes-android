package io.github.medaka0213.hermes.lite;

import android.graphics.Rect;
import android.os.Bundle;
import android.view.View;

import androidx.core.view.accessibility.AccessibilityNodeInfoCompat;
import androidx.customview.widget.ExploreByTouchHelper;

import java.util.List;

/**
 * The screen reader's view of the surface the native code draws on: one virtual view for each
 * text or button on it (desktop/src/access.rs reads them from the widgets). Pressing one taps its
 * middle, so it does what a finger there would.
 */
final class ScreenNodes extends ExploreByTouchHelper {
    interface Tap {
        void at(float x, float y);
    }

    /** As the native code numbers them. */
    private static final int PRESSED = 1, TYPED_IN = 2, CHOSEN = 4, DEAD = 8;

    private final Tap tap;
    private String[] labels = new String[0];
    private Rect[] places = new Rect[0];
    private int[] kinds = new int[0];

    ScreenNodes(View surface, Tap tap) {
        super(surface);
        this.tap = tap;
    }

    /** Five numbers for each label: left, top, width, height (in dp) and what it is. */
    void show(String[] said, float[] numbers, float density) {
        int count = Math.min(said.length, numbers.length / 5);
        labels = said;
        places = new Rect[count];
        kinds = new int[count];
        for (int i = 0; i < count; i++) {
            float x = numbers[i * 5] * density, y = numbers[i * 5 + 1] * density;
            places[i] = new Rect((int) x, (int) y, (int) (x + numbers[i * 5 + 2] * density),
                    (int) (y + numbers[i * 5 + 3] * density));
            kinds[i] = (int) numbers[i * 5 + 4];
        }
        invalidateRoot();
    }

    @Override
    protected int getVirtualViewAt(float x, float y) {
        // The later of two that overlap is drawn over the earlier.
        for (int i = places.length - 1; i >= 0; i--) {
            if (places[i].contains((int) x, (int) y)) {
                return i;
            }
        }
        return INVALID_ID;
    }

    @Override
    protected void getVisibleVirtualViews(List<Integer> ids) {
        for (int i = 0; i < places.length; i++) {
            ids.add(i);
        }
    }

    @Override
    @SuppressWarnings("deprecation") // ExploreByTouchHelper wants the bounds in the parent.
    protected void onPopulateNodeForVirtualView(int id, AccessibilityNodeInfoCompat node) {
        if (id >= places.length) {
            // Gone since it was asked about.
            node.setContentDescription("");
            node.setBoundsInParent(new Rect(0, 0, 1, 1));
            return;
        }
        node.setContentDescription(labels[id]);
        node.setBoundsInParent(places[id]);
        if ((kinds[id] & (PRESSED | TYPED_IN)) == 0) {
            return;
        }
        node.setClassName((kinds[id] & TYPED_IN) != 0 ? "android.widget.EditText" : "android.widget.Button");
        node.setSelected((kinds[id] & CHOSEN) != 0);
        if ((kinds[id] & DEAD) != 0) {
            node.setEnabled(false);
        } else {
            node.addAction(AccessibilityNodeInfoCompat.ACTION_CLICK);
            node.setClickable(true);
        }
    }

    @Override
    protected boolean onPerformActionForVirtualView(int id, int action, Bundle arguments) {
        if (action != AccessibilityNodeInfoCompat.ACTION_CLICK || id >= places.length) {
            return false;
        }
        tap.at(places[id].exactCenterX(), places[id].exactCenterY());
        return true;
    }
}

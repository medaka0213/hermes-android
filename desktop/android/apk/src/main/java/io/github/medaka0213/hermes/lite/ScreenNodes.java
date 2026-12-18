package io.github.medaka0213.hermes.lite;

import android.graphics.Rect;
import android.os.Bundle;
import android.view.View;

import androidx.core.view.accessibility.AccessibilityNodeInfoCompat;
import androidx.customview.widget.ExploreByTouchHelper;

import java.util.ArrayList;
import java.util.Collections;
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
    /** In reading order. */
    private List<Item> items = new ArrayList<>();
    private int nextId;

    /** One text or button, under the same id for as long as it is on screen. */
    private static final class Item {
        final String label;
        final Rect place;
        final int kind;
        int id = INVALID_ID;

        Item(String label, Rect place, int kind) {
            this.label = label;
            this.place = place;
            this.kind = kind;
        }
    }

    ScreenNodes(View surface, Tap tap) {
        super(surface);
        this.tap = tap;
    }

    /** Five numbers for each label: left, top, width, height (in dp) and what it is. */
    void show(String[] said, float[] numbers, float density) {
        int count = Math.min(said.length, numbers.length / 5);
        List<Item> now = new ArrayList<>(count);
        for (int i = 0; i < count; i++) {
            float x = numbers[i * 5] * density, y = numbers[i * 5 + 1] * density;
            Rect place = new Rect((int) x, (int) y, (int) (x + numbers[i * 5 + 2] * density),
                    (int) (y + numbers[i * 5 + 3] * density));
            now.add(new Item(said[i], place, (int) numbers[i * 5 + 4]));
        }
        keepIds(items, now);
        for (Item item : now) {
            if (item.id == INVALID_ID) {
                item.id = nextId++;
            }
        }
        items = now;
        invalidateRoot();
    }

    /**
     * Gives what was on screen before its id again, so that the reader's focus stays on it when
     * the list scrolls, changes order, or a reply grows.
     */
    private static void keepIds(List<Item> before, List<Item> now) {
        List<Item> old = new ArrayList<>(before);
        // What is said once on both screens is the same thing; how far it moved is how far the
        // screen scrolled.
        List<Integer> moves = new ArrayList<>();
        for (Item item : now) {
            Item same = once(old, item.label);
            if (same != null && once(now, item.label) != null) {
                moves.add(item.place.top - same.place.top);
                item.id = same.id;
                old.remove(same);
            }
        }
        Collections.sort(moves);
        int moved = moves.isEmpty() ? 0 : moves.get(moves.size() / 2);
        // Said in several places (the buttons of each message): the one nearest after that move.
        for (Item item : now) {
            if (item.id != INVALID_ID) {
                continue;
            }
            Item nearest = null;
            for (Item candidate : old) {
                if (candidate.label.equals(item.label) && (nearest == null
                        || far(item, candidate, moved) < far(item, nearest, moved))) {
                    nearest = candidate;
                }
            }
            if (nearest != null) {
                item.id = nearest.id;
                old.remove(nearest);
            }
        }
        // Other words in the same place: a reply that is still being written, a count.
        for (Item item : now) {
            if (item.id != INVALID_ID) {
                continue;
            }
            for (Item candidate : old) {
                if (candidate.kind == item.kind && candidate.place.left == item.place.left
                        && Math.abs(item.place.top - candidate.place.top - moved) <= 2) {
                    item.id = candidate.id;
                    old.remove(candidate);
                    break;
                }
            }
        }
    }

    private static Item once(List<Item> items, String label) {
        Item found = null;
        for (Item item : items) {
            if (item.label.equals(label)) {
                if (found != null) {
                    return null;
                }
                found = item;
            }
        }
        return found;
    }

    private static int far(Item now, Item before, int moved) {
        return Math.abs(now.place.top - before.place.top - moved) + Math.abs(now.place.left - before.place.left);
    }

    private Item find(int id) {
        for (Item item : items) {
            if (item.id == id) {
                return item;
            }
        }
        return null;
    }

    @Override
    protected int getVirtualViewAt(float x, float y) {
        // The later of two that overlap is drawn over the earlier.
        for (int i = items.size() - 1; i >= 0; i--) {
            if (items.get(i).place.contains((int) x, (int) y)) {
                return items.get(i).id;
            }
        }
        return INVALID_ID;
    }

    @Override
    protected void getVisibleVirtualViews(List<Integer> ids) {
        for (Item item : items) {
            ids.add(item.id);
        }
    }

    @Override
    @SuppressWarnings("deprecation") // ExploreByTouchHelper wants the bounds in the parent.
    protected void onPopulateNodeForVirtualView(int id, AccessibilityNodeInfoCompat node) {
        Item item = find(id);
        if (item == null) {
            // Gone since it was asked about.
            node.setContentDescription("");
            node.setBoundsInParent(new Rect(0, 0, 1, 1));
            return;
        }
        node.setContentDescription(item.label);
        node.setBoundsInParent(item.place);
        if ((item.kind & (PRESSED | TYPED_IN)) == 0) {
            return;
        }
        node.setClassName((item.kind & TYPED_IN) != 0 ? "android.widget.EditText" : "android.widget.Button");
        node.setSelected((item.kind & CHOSEN) != 0);
        if ((item.kind & DEAD) != 0) {
            node.setEnabled(false);
        } else {
            node.addAction(AccessibilityNodeInfoCompat.ACTION_CLICK);
            node.setClickable(true);
        }
    }

    @Override
    protected boolean onPerformActionForVirtualView(int id, int action, Bundle arguments) {
        Item item = find(id);
        if (action != AccessibilityNodeInfoCompat.ACTION_CLICK || item == null) {
            return false;
        }
        tap.at(item.place.exactCenterX(), item.place.exactCenterY());
        return true;
    }
}

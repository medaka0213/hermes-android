package io.github.medaka0213.hermes.lite;

import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.Matrix;
import android.graphics.RectF;
import android.view.GestureDetector;
import android.view.MotionEvent;
import android.view.ScaleGestureDetector;
import android.widget.ImageView;

/**
 * An image fitted to the screen, pinched or double-tapped to zoom and dragged while zoomed in.
 */
final class ZoomImageView extends ImageView {
    /** The longest side an image is decoded at: what a phone can hold and draw. */
    private static final int LONGEST = 4096;
    /** How far past the fitted size it zooms, and what a double tap goes to. */
    private static final float MOST = 8f, TAPPED = 2.5f;

    private final Matrix fitted = new Matrix(), zoom = new Matrix();
    private final ScaleGestureDetector pinch;
    private final GestureDetector taps;
    private float scale = 1f;

    static Bitmap decode(byte[] data) {
        BitmapFactory.Options options = new BitmapFactory.Options();
        options.inJustDecodeBounds = true;
        BitmapFactory.decodeByteArray(data, 0, data.length, options);
        int side = Math.max(options.outWidth, options.outHeight);
        if (side <= 0 || side > 24000) {
            return null;
        }
        options.inJustDecodeBounds = false;
        options.inSampleSize = 1;
        while (side / options.inSampleSize > LONGEST) {
            options.inSampleSize *= 2;
        }
        return BitmapFactory.decodeByteArray(data, 0, data.length, options);
    }

    ZoomImageView(Context context) {
        super(context);
        setScaleType(ScaleType.MATRIX);
        pinch = new ScaleGestureDetector(context, new ScaleGestureDetector.SimpleOnScaleGestureListener() {
            @Override
            public boolean onScale(ScaleGestureDetector detector) {
                zoomBy(detector.getScaleFactor(), detector.getFocusX(), detector.getFocusY());
                return true;
            }
        });
        taps = new GestureDetector(context, new GestureDetector.SimpleOnGestureListener() {
            @Override
            public boolean onDown(MotionEvent event) {
                return true;
            }

            @Override
            public boolean onDoubleTap(MotionEvent event) {
                zoomBy(scale > 1.01f ? 1f / scale : TAPPED, event.getX(), event.getY());
                return true;
            }

            @Override
            public boolean onScroll(MotionEvent first, MotionEvent now, float dx, float dy) {
                if (!pinch.isInProgress()) {
                    zoom.postTranslate(-dx, -dy);
                    apply();
                }
                return true;
            }
        });
    }

    @Override
    public boolean onTouchEvent(MotionEvent event) {
        pinch.onTouchEvent(event);
        taps.onTouchEvent(event);
        return true;
    }

    /** Fitted anew when the screen turns. */
    @Override
    protected void onSizeChanged(int width, int height, int oldWidth, int oldHeight) {
        super.onSizeChanged(width, height, oldWidth, oldHeight);
        if (getDrawable() == null) {
            return;
        }
        fitted.setRectToRect(new RectF(0, 0, getDrawable().getIntrinsicWidth(), getDrawable().getIntrinsicHeight()),
                new RectF(0, 0, width, height), Matrix.ScaleToFit.CENTER);
        zoom.reset();
        scale = 1f;
        apply();
    }

    private void zoomBy(float factor, float x, float y) {
        float next = Math.max(1f, Math.min(MOST, scale * factor));
        zoom.postScale(next / scale, next / scale, x, y);
        scale = next;
        apply();
    }

    /** Draws the fitted image zoomed, kept on the screen: centred while it is smaller than it. */
    private void apply() {
        if (getDrawable() == null) {
            return;
        }
        Matrix drawn = new Matrix(fitted);
        drawn.postConcat(zoom);
        RectF at = new RectF(0, 0, getDrawable().getIntrinsicWidth(), getDrawable().getIntrinsicHeight());
        drawn.mapRect(at);
        float dx = back(at.left, at.right, getWidth()), dy = back(at.top, at.bottom, getHeight());
        zoom.postTranslate(dx, dy);
        drawn.postTranslate(dx, dy);
        setImageMatrix(drawn);
    }

    /** How far to move a span that lies from {@code start} to {@code end} in a view this long. */
    private static float back(float start, float end, float length) {
        if (end - start <= length) {
            return (length - (end - start)) / 2 - start;
        }
        return start > 0 ? -start : end < length ? length - end : 0;
    }
}

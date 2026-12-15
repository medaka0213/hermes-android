package io.github.medaka0213.hermes;

import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.util.Base64;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.util.regex.Pattern;

/** Explicit assistant attachments, not Markdown links, HTML or external URLs. */
final class ReplyImage {
    static final Pattern MARKER = Pattern.compile(
            "(?m)^MEDIA:(/[^/\\s\\p{Cntrl}][^\\r\\n\\p{Cntrl}]{0,1022}\\.(?i:png|jpe?g|webp|gif))\\r?$");
    private static final Pattern INLINE = Pattern.compile("data:image/(?:png|jpeg|webp|gif);base64,");
    private static final int MAX_UPLOAD_INPUT = 12_000_000;
    private static final int MAX_UPLOAD_EDGE = 1600;
    private static final int MAX_UPLOAD_ENCODED = 2_000_000;

    static Bitmap decode(String data) {
        var prefix = INLINE.matcher(data);
        if (!prefix.lookingAt() || data.length() > 8000000) return null;
        byte[] encoded = Base64.decode(data.substring(prefix.end()), Base64.DEFAULT);
        return decodeBytes(encoded);
    }

    static Bitmap decodeBytes(byte[] encoded) {
        BitmapFactory.Options opts = new BitmapFactory.Options();
        opts.inJustDecodeBounds = true;
        BitmapFactory.decodeByteArray(encoded, 0, encoded.length, opts);
        int side = Math.max(opts.outWidth, opts.outHeight);
        if (side <= 0 || side > 24000) return null;
        opts.inJustDecodeBounds = false;
        opts.inSampleSize = 1;
        while (side / opts.inSampleSize > MAX_UPLOAD_EDGE) opts.inSampleSize *= 2;
        return BitmapFactory.decodeByteArray(encoded, 0, encoded.length, opts);
    }

    static Bitmap decodeThumbnailFromBase64(String contentBase64) {
        if (contentBase64 == null || contentBase64.isEmpty()) return null;
        try {
            byte[] raw = Base64.decode(contentBase64, Base64.DEFAULT);
            if (raw == null || raw.length == 0) return null;
            BitmapFactory.Options opts = new BitmapFactory.Options();
            opts.inJustDecodeBounds = true;
            BitmapFactory.decodeByteArray(raw, 0, raw.length, opts);
            int side = Math.max(opts.outWidth, opts.outHeight);
            if (side <= 0 || side > 24000) return null;
            opts.inJustDecodeBounds = false;
            opts.inSampleSize = 1;
            while (side / opts.inSampleSize > 160) opts.inSampleSize *= 2;
            return BitmapFactory.decodeByteArray(raw, 0, raw.length, opts);
        } catch (RuntimeException ignored) {
            return null;
        }
    }

    static String encodeForUpload(InputStream in) throws IOException {
        if (in == null) return null;
        ByteArrayOutputStream raw = new ByteArrayOutputStream();
        byte[] buf = new byte[16384];
        int n;
        while ((n = in.read(buf)) >= 0) {
            if (raw.size() + n > MAX_UPLOAD_INPUT) return null;
            raw.write(buf, 0, n);
        }
        return encodeForUpload(raw.toByteArray());
    }

    static String encodeForUpload(byte[] raw) {
        if (raw == null || raw.length == 0 || raw.length > MAX_UPLOAD_INPUT) return null;
        Bitmap bitmap = decodeBytes(raw);
        if (bitmap == null) return null;
        Bitmap scaled = bitmap;
        try {
            int w = bitmap.getWidth(), h = bitmap.getHeight();
            int side = Math.max(w, h);
            if (side > MAX_UPLOAD_EDGE) {
                float ratio = (float) MAX_UPLOAD_EDGE / side;
                scaled = Bitmap.createScaledBitmap(bitmap, Math.max(1, Math.round(w * ratio)),
                        Math.max(1, Math.round(h * ratio)), true);
            }
            ByteArrayOutputStream out = new ByteArrayOutputStream();
            if (!scaled.compress(Bitmap.CompressFormat.JPEG, 86, out)) return null;
            byte[] jpeg = out.toByteArray();
            if (jpeg.length == 0 || jpeg.length > MAX_UPLOAD_ENCODED) return null;
            return Base64.encodeToString(jpeg, Base64.NO_WRAP);
        } finally {
            if (scaled != bitmap) scaled.recycle();
            bitmap.recycle();
        }
    }
}

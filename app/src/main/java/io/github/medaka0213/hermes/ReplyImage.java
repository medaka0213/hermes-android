package io.github.medaka0213.hermes;

import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.util.Base64;
import java.util.regex.Pattern;

/** Explicit assistant attachments, not Markdown links, HTML or external URLs. */
final class ReplyImage {
    static final Pattern MARKER = Pattern.compile(
            "(?m)^MEDIA:(/[^/\\s\\p{Cntrl}][^\\r\\n\\p{Cntrl}]{0,1022}\\.(?i:png|jpe?g|webp|gif))\\r?$");
    private static final Pattern INLINE = Pattern.compile("data:image/(?:png|jpeg|webp|gif);base64,");

    static Bitmap decode(String data) {
        var prefix = INLINE.matcher(data);
        if (!prefix.lookingAt() || data.length() > 8000000) return null;
        byte[] encoded = Base64.decode(data.substring(prefix.end()), Base64.DEFAULT);
        BitmapFactory.Options opts = new BitmapFactory.Options();
        opts.inJustDecodeBounds = true;
        BitmapFactory.decodeByteArray(encoded, 0, encoded.length, opts);
        int side = Math.max(opts.outWidth, opts.outHeight);
        if (side <= 0 || side > 24000) return null;
        opts.inJustDecodeBounds = false;
        opts.inSampleSize = 1;
        while (side / opts.inSampleSize > 1600) opts.inSampleSize *= 2;
        return BitmapFactory.decodeByteArray(encoded, 0, encoded.length, opts);
    }
}

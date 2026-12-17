package io.github.medaka0213.hermes.lite;

import android.content.ClipData;
import android.content.ClipboardManager;
import android.os.Build;
import android.view.HapticFeedbackConstants;
import android.view.View;
import android.widget.Toast;

import androidx.core.graphics.Insets;
import androidx.core.view.WindowInsetsCompat;

import com.google.androidgamesdk.GameActivity;

/**
 * The Rust client's activity (libhermes_android.so, started by GameActivity): GameActivity gives
 * it the soft keyboard. This class only passes on what the native code cannot read itself.
 */
public final class HermesActivity extends GameActivity {
    /**
     * Where the system bars, the display cutout and the keyboard cover the window. The app draws
     * under all of them (GameActivity does not fit the window to the bars), so it leaves their
     * room empty itself.
     */
    @Override
    public WindowInsetsCompat onApplyWindowInsets(View view, WindowInsetsCompat insets) {
        Insets covered = insets.getInsets(WindowInsetsCompat.Type.systemBars()
                | WindowInsetsCompat.Type.displayCutout() | WindowInsetsCompat.Type.ime());
        onInsets(covered.left, covered.top, covered.right, covered.bottom);
        return super.onApplyWindowInsets(view, insets);
    }

    /** Puts {@code text} on the clipboard: called by the native code on a long press. */
    public void copyText(String text) {
        runOnUiThread(() -> {
            getWindow().getDecorView().performHapticFeedback(HapticFeedbackConstants.LONG_PRESS);
            ClipboardManager clipboard = getSystemService(ClipboardManager.class);
            clipboard.setPrimaryClip(ClipData.newPlainText("Hermes", text));
            // Android 13 and later show what was copied themselves.
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) {
                Toast.makeText(this, "コピーしました", Toast.LENGTH_SHORT).show();
            }
        });
    }

    /** In pixels. Implemented in desktop/android/src/lib.rs. */
    private static native void onInsets(int left, int top, int right, int bottom);
}

package io.github.medaka0213.hermes.lite;

import android.content.ActivityNotFoundException;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Intent;
import android.net.Uri;
import android.os.Build;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import android.view.HapticFeedbackConstants;
import android.view.View;
import android.widget.Toast;

import androidx.core.graphics.Insets;
import androidx.core.view.WindowInsetsCompat;

import com.google.androidgamesdk.GameActivity;

import java.io.IOException;
import java.security.GeneralSecurityException;
import java.security.KeyStore;

import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;

/**
 * The Rust client's activity (libhermes_android.so, started by GameActivity): GameActivity gives
 * it the soft keyboard. This class only does what the native code cannot do itself: the insets,
 * the clipboard, opening links and the Keystore.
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

    /** Opens a web or mail address in another app: called by the native code on a tapped link. */
    public void openLink(String url) {
        runOnUiThread(() -> {
            try {
                startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(url)).addCategory(Intent.CATEGORY_BROWSABLE));
            } catch (ActivityNotFoundException e) {
                Toast.makeText(this, "開けるアプリがありません", Toast.LENGTH_SHORT).show();
            }
        });
    }

    private static final String KEY_ALIAS = "hermes-lite-login";

    /** The key that seals the saved sign-in: made in the Android Keystore, never leaves it. */
    private static SecretKey loginKey() throws GeneralSecurityException, IOException {
        KeyStore store = KeyStore.getInstance("AndroidKeyStore");
        store.load(null);
        if (store.containsAlias(KEY_ALIAS)) {
            return (SecretKey) store.getKey(KEY_ALIAS, null);
        }
        KeyGenerator generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore");
        generator.init(new KeyGenParameterSpec.Builder(KEY_ALIAS,
                KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build());
        return generator.generateKey();
    }

    /** Encrypts {@code plain}; the IV's length and the IV come first. Null when it cannot. */
    public byte[] seal(byte[] plain) {
        try {
            Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
            cipher.init(Cipher.ENCRYPT_MODE, loginKey());
            byte[] sealed = cipher.doFinal(plain);
            byte[] iv = cipher.getIV();
            byte[] out = new byte[1 + iv.length + sealed.length];
            out[0] = (byte) iv.length;
            System.arraycopy(iv, 0, out, 1, iv.length);
            System.arraycopy(sealed, 0, out, 1 + iv.length, sealed.length);
            return out;
        } catch (GeneralSecurityException | IOException e) {
            return null; // Never kept in the clear instead.
        }
    }

    /** What {@link #seal} was given, or null when the data or the key is not as it left them. */
    public byte[] unseal(byte[] sealed) {
        if (sealed.length < 1 || sealed.length < 1 + (sealed[0] & 0xff)) {
            return null;
        }
        try {
            int iv = sealed[0] & 0xff;
            Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
            cipher.init(Cipher.DECRYPT_MODE, loginKey(), new GCMParameterSpec(128, sealed, 1, iv));
            return cipher.doFinal(sealed, 1 + iv, sealed.length - 1 - iv);
        } catch (GeneralSecurityException | IOException | IllegalArgumentException e) {
            return null;
        }
    }

    /** In pixels. Implemented in desktop/android/src/lib.rs. */
    private static native void onInsets(int left, int top, int right, int bottom);
}

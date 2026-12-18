package io.github.medaka0213.hermes.lite;

import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;

import java.io.IOException;
import java.security.GeneralSecurityException;
import java.security.KeyStore;

import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;

/**
 * Sealing the saved sign-in with a key made in the Android Keystore, which never leaves it. The app
 * and its receiving service (another process) both use it.
 */
final class Keys {
    private static final String KEY_ALIAS = "hermes-lite-login";

    private Keys() {}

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
    static byte[] seal(byte[] plain) {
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
    static byte[] unseal(byte[] sealed) {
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
}

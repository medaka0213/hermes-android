package io.github.medaka0213.hermes;

import android.content.Context;
import android.content.SharedPreferences;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import android.util.Base64;
import java.nio.charset.StandardCharsets;
import java.security.KeyStore;
import java.util.ArrayList;
import java.util.UUID;
import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;
import okhttp3.Cookie;
import okhttp3.HttpUrl;
import org.json.JSONArray;

/** App-private login for the foreground receiver. Disk storage is opt-in via notifications. */
final class ChatAccess {
    interface Keys { SecretKey get() throws Exception; }
    private final SharedPreferences prefs;
    private final Keys keys;
    private String server, user;
    private Gateway.Cookies live;

    ChatAccess(Context app, Keys keys) {
        this.keys = keys;
        prefs = app.getSharedPreferences("access", Context.MODE_PRIVATE);
    }

    static SecretKey deviceKey() throws Exception {
        String alias = "hermes-chat-v1";
        KeyStore store = KeyStore.getInstance("AndroidKeyStore");
        store.load(null);
        if (store.containsAlias(alias)) return (SecretKey)store.getKey(alias, null);
        KeyGenerator generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore");
        generator.init(new KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM).setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256).build());
        return generator.generateKey();
    }

    String binding() { return prefs.getString("binding", ""); }
    String user() { return user; }

    private static HttpUrl ticket(String origin) { return HttpUrl.get(origin + "/api/webapp/socket-ticket"); }

    String login(String origin, Gateway.Cookies authenticated, String username) {
        clear();
        String id = UUID.randomUUID().toString();
        prefs.edit().putString("binding", id).apply();
        live = new Gateway.Cookies(origin);
        live.saveFromResponse(ticket(origin), authenticated.loadForRequest(ticket(origin)));
        server = origin;
        user = username;
        return id;
    }

    private byte[] scope(String origin) { return (origin + "|" + binding()).getBytes(StandardCharsets.UTF_8); }

    boolean persist(String origin) {
        if (!origin.equals(server) || live == null || binding().isEmpty()) return false;
        if (prefs.contains("sealed")) return true;
        try {
            var cookies = live.loadForRequest(ticket(origin));
            if (cookies.isEmpty()) return false;
            JSONArray data = new JSONArray().put(user);
            for (Cookie cookie : cookies) data.put(cookie.toString());
            Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
            cipher.init(Cipher.ENCRYPT_MODE, keys.get());
            cipher.updateAAD(scope(origin));
            byte[] sealed = cipher.doFinal(data.toString().getBytes(StandardCharsets.UTF_8));
            prefs.edit().putString("iv", Base64.encodeToString(cipher.getIV(), Base64.NO_WRAP))
                    .putString("sealed", Base64.encodeToString(sealed, Base64.NO_WRAP)).apply();
            return true;
        } catch (Exception unavailable) { return false; } // Never fall back to plaintext.
    }

    Gateway.Cookies open(String origin) {
        if (binding().isEmpty()) return null;
        if (live == null && prefs.contains("sealed")) {
            try {
                byte[] iv = Base64.decode(prefs.getString("iv", ""), Base64.NO_WRAP);
                Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
                cipher.init(Cipher.DECRYPT_MODE, keys.get(), new GCMParameterSpec(128, iv));
                cipher.updateAAD(scope(origin));
                byte[] data = cipher.doFinal(Base64.decode(prefs.getString("sealed", ""), Base64.NO_WRAP));
                JSONArray items = new JSONArray(new String(data, StandardCharsets.UTF_8));
                ArrayList<Cookie> cookies = new ArrayList<>();
                for (int i = 1; i < items.length(); i++) {
                    Cookie c = Cookie.parse(ticket(origin), items.getString(i));
                    if (c != null) cookies.add(c);
                }
                user = items.getString(0);
                server = origin;
                live = new Gateway.Cookies(origin);
                live.saveFromResponse(ticket(origin), cookies);
            } catch (Exception unavailable) { return null; }
        }
        if (!origin.equals(server) || live == null || live.loadForRequest(ticket(origin)).isEmpty()) return null;
        return live;
    }

    void forgetDisk() { prefs.edit().remove("sealed").remove("iv").apply(); }

    void clear() {
        if (live != null) live.clear();
        live = null;
        server = user = null;
        prefs.edit().clear().apply();
    }
}

package io.github.medaka0213.hermes;

import android.os.Handler;
import android.os.Looper;
import java.io.IOException;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.UUID;
import java.util.concurrent.Executor;
import java.util.concurrent.TimeUnit;
import java.util.function.Consumer;
import javax.net.ssl.SSLException;
import okhttp3.Cookie;
import okhttp3.CookieJar;
import okhttp3.HttpUrl;
import okhttp3.MediaType;
import okhttp3.OkHttpClient;
import okhttp3.Request;
import okhttp3.RequestBody;
import okhttp3.Response;
import okhttp3.WebSocket;
import okhttp3.WebSocketListener;
import org.json.JSONException;
import org.json.JSONObject;

/** One origin, one sign-in, no disk cache. UI callbacks are serialized on the main thread. */
final class Gateway {
    interface Events {
        void ready();
        void event(JSONObject event);
        void disconnected(int message);
    }

    static final class Cookies implements CookieJar {
        private final HttpUrl origin;
        private final List<Cookie> values = new ArrayList<>();
        private boolean closed;
        Cookies(String origin) { this.origin = HttpUrl.get(origin); }
        private boolean same(HttpUrl url) {
            return origin.isHttps() && url.isHttps()
                    && origin.host().equals(url.host()) && origin.port() == url.port();
        }
        @Override public synchronized void saveFromResponse(HttpUrl url, List<Cookie> cookies) {
            if (closed || !same(url)) return;
            for (Cookie c : cookies) {
                if (!url.host().equals(c.domain())) continue;
                values.removeIf(old -> old.name().equals(c.name()) && old.path().equals(c.path()));
                if (values.size() < 24 && c.expiresAt() > System.currentTimeMillis()) values.add(c);
            }
        }
        @Override public synchronized List<Cookie> loadForRequest(HttpUrl url) {
            List<Cookie> active = new ArrayList<>();
            if (same(url)) for (Cookie c : values) {
                if (c.matches(url) && c.expiresAt() > System.currentTimeMillis()) active.add(c);
            }
            return active;
        }
        synchronized void clear() { closed = true; values.clear(); }
    }

    private static final String PROTOCOL = "hermes-gateway-v1";
    private static final MediaType JSON = MediaType.get("application/json");
    private final Handler ui = new Handler(Looper.getMainLooper());
    private final String origin;
    private final Executor io;
    private final OkHttpClient client;
    private final Cookies cookies;
    private final Events events;
    private final Map<String, Consumer<JSONObject>> pending = new HashMap<>();
    private WebSocket socket;
    private volatile int generation;
    private String lastError = "";
    private JSONObject lastErrorData;

    Gateway(String origin, Executor io, OkHttpClient.Builder builder, Events events) {
        this.origin = Webapp.address(origin);
        this.events = events;
        this.io = io;
        cookies = new Cookies(this.origin);
        client = builder.followRedirects(false).followSslRedirects(false).retryOnConnectionFailure(false)
                .cookieJar(cookies).pingInterval(25, TimeUnit.SECONDS).callTimeout(18, TimeUnit.SECONDS).build();
    }

    static JSONObject fields(Object... pairs) {
        JSONObject o = new JSONObject();
        try {
            for (int i = 0; i < pairs.length; i += 2) o.put((String)pairs[i], pairs[i + 1]);
        } catch (JSONException e) { throw new IllegalArgumentException(e); }
        return o;
    }

    Cookies session() { return cookies; }

    void reconnectWith(Cookies signedIn) {
        HttpUrl target = HttpUrl.get(origin + "/api/webapp/socket-ticket");
        cookies.saveFromResponse(target, signedIn.loadForRequest(target));
        connect(null, null);
    }

    private Request.Builder request(String path) {
        return new Request.Builder().url(origin + path).header("Origin", origin).header("Cache-Control", "no-store");
    }

    private static final class Refused extends IOException {
        final int message;
        Refused(int message) { this.message = message; }
    }

    private JSONObject post(String path, JSONObject body) throws IOException, JSONException {
        boolean login = body != null;
        RequestBody data = login ? RequestBody.create(body.toString(), JSON) : RequestBody.create(new byte[0], null);
        try (Response response = client.newCall(request(path).post(data).build()).execute()) {
            int code = response.code();
            if (code == 429) throw new Refused(R.string.limited);
            if (code == 401 || code == 403) throw new Refused(login ? R.string.invalid_login : R.string.expired);
            if (response.isRedirect()) throw new Refused(R.string.redirect);
            if (code != 200 || response.body() == null || response.body().source().request(65537))
                throw new Refused(R.string.server_error);
            return new JSONObject(response.body().string());
        }
    }

    // A reconnect obtains another single-use ticket; passwords are never replayed.
    void connect(String user, String password) {
        reset();
        int attempt = generation;
        io.execute(() -> {
            if (generation != attempt) return;
            try {
                if (user != null) {
                    JSONObject login = post("/auth/password-login", fields("provider", "basic", "username", user,
                            "password", password));
                    if (!login.optBoolean("ok")) throw new Refused(R.string.invalid_login);
                }
                if (generation != attempt) return;
                String ticket = post("/api/webapp/socket-ticket?socket=gateway", null).getString("ticket");
                if (!ticket.matches("[A-Za-z0-9_.~-]{1,4096}")) throw new Refused(R.string.socket_failed);
                Request req = request("/api/ws").header("Sec-WebSocket-Protocol",
                        PROTOCOL + ", hermes-gateway-ticket." + ticket).build();
                ui.post(() -> {
                    if (generation == attempt) socket = client.newBuilder().cookieJar(CookieJar.NO_COOKIES)
                            .build().newWebSocket(req, new Listener());
                });
            } catch (IOException | JSONException | RuntimeException e) {
                int reason = e instanceof Refused r ? r.message : e instanceof SSLException ? R.string.cert : R.string.socket_failed;
                ui.post(() -> { if (generation == attempt) fail(reason); });
            }
        });
    }

    private final class Listener extends WebSocketListener {
        @Override public void onOpen(WebSocket ws, Response response) {
            ui.post(() -> {
                if (socket != ws) return;
                if (!PROTOCOL.equals(response.header("Sec-WebSocket-Protocol"))) fail(R.string.socket_failed);
                else events.ready();
            });
        }
        @Override public void onMessage(WebSocket ws, String text) {
            try {
                if (text.length() > 16000000) throw new JSONException("frame");
                JSONObject packet = new JSONObject(text);
                ui.post(() -> { if (ws == socket) receive(packet); });
            } catch (JSONException | StackOverflowError badFrame) { lost(ws); }
        }
        @Override public void onClosing(WebSocket ws, int code, String reason) { lost(ws); }
        @Override public void onFailure(WebSocket ws, Throwable error, Response response) { lost(ws); }
        private void lost(WebSocket ws) { ui.post(() -> { if (ws == socket) fail(R.string.socket_failed); }); }
    }

    String lastError() { return lastError; }
    JSONObject lastErrorData() { return lastErrorData; }

    private void receive(JSONObject packet) {
        if ("event".equals(packet.optString("method"))) {
            JSONObject event = packet.optJSONObject("params");
            if (event != null) events.event(event);
        } else if (!packet.has("method")) {
            Consumer<JSONObject> done = pending.remove(packet.optString("id"));
            if (packet.has("error")) {
                JSONObject err = packet.optJSONObject("error");
                lastError = err != null ? err.optString("message", "") : "";
                lastErrorData = err != null ? err.optJSONObject("data") : null;
                if (done != null) done.accept(null);
            } else {
                lastError = "";
                lastErrorData = null;
                if (done != null) done.accept(packet.optJSONObject("result"));
            }
        }
    }

    void rpc(String method, JSONObject params, Consumer<JSONObject> done) {
        String id = UUID.randomUUID().toString();
        if (socket == null || !socket.send(fields("jsonrpc", "2.0", "id", id, "method", method, "params", params).toString())) {
            fail(R.string.socket_failed);
            return;
        }
        pending.put(id, done);
        // Only these reads/auxiliary controls can be dropped without losing a subscription or replay cursor.
        boolean localTimeout = "session.list".equals(method) || "session.transcript".equals(method)
                || "projects.list".equals(method) || "projects.project_sessions".equals(method)
                || "projects.set_active".equals(method) || "model.options".equals(method)
                || "config.get".equals(method) || "config.set".equals(method)
                || "image.attach_bytes".equals(method) || "image.detach".equals(method)
                || "session.interrupt".equals(method) || "session.steer".equals(method)
                || "session.cwd.set".equals(method)
                || "commands.catalog".equals(method) || "complete.slash".equals(method)
                || "complete.path".equals(method) || "session.mutate".equals(method)
                || "session.stats".equals(method)
                || "rollback.list".equals(method) || "rollback.diff".equals(method)
                || "rollback.restore".equals(method) || "slash.exec".equals(method)
                || "command.dispatch".equals(method)
                || "session.title".equals(method) || "session.archive".equals(method)
                || "session.delete".equals(method)
                || "profiles.list".equals(method) || "profiles.switch".equals(method);
        ui.postDelayed(() -> {
            Consumer<JSONObject> expired = pending.remove(id);
            if (expired == null) return;
            if (localTimeout) {
                lastError = "";
                lastErrorData = null;
                expired.accept(null);
            } else fail(R.string.timeout);
        }, 30000);
    }

    void image(String path, Consumer<android.graphics.Bitmap> done) {
        if (!ReplyImage.MARKER.matcher("MEDIA:" + path).matches()) { done.accept(null); return; }
        int attempt = generation;
        HttpUrl url = HttpUrl.get(origin + "/api/media").newBuilder().addQueryParameter("path", path).build();
        io.execute(() -> {
            if (generation != attempt) return;
            android.graphics.Bitmap loaded = null;
            try (Response response = client.newCall(request("/api/media").url(url).build()).execute()) {
                if (response.code() == 200 && response.body() != null && !response.body().source().request(8000001)) {
                    loaded = ReplyImage.decode(new JSONObject(response.body().string()).getString("data_url"));
                }
            } catch (IOException | JSONException | RuntimeException ignored) {
                // Do not log a private path or show the server response.
            }
            android.graphics.Bitmap result = loaded;
            ui.post(() -> { if (generation == attempt) done.accept(result); });
        });
    }

    private void fail(int reason) {
        reset();
        events.disconnected(reason);
    }

    private void reset() {
        generation++;
        ui.removeCallbacksAndMessages(null);
        pending.clear();
        if (socket != null) socket.cancel();
        socket = null;
        client.dispatcher().cancelAll();
    }

    void close() {
        reset();
        cookies.clear();
    }
}

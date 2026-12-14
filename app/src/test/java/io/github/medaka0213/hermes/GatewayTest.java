package io.github.medaka0213.hermes;

import android.os.Looper;
import java.time.Duration;
import java.util.ArrayList;
import java.util.List;
import okhttp3.Cookie;
import okhttp3.HttpUrl;
import okhttp3.OkHttpClient;
import okhttp3.WebSocket;
import org.json.JSONObject;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;
import static io.github.medaka0213.hermes.Gateway.fields;
import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34)
public class GatewayTest {
    private static final class Socket implements WebSocket, Gateway.Events {
        final Gateway gateway = new Gateway("https://example.org", Runnable::run, new OkHttpClient.Builder(), this);
        final List<Integer> disconnects = new ArrayList<>();
        boolean cancelled;
        String lastId;

        Socket() { ReflectionHelpers.setField(gateway, "socket", this); }

        @Override public boolean send(String frame) {
            try { lastId = new JSONObject(frame).getString("id"); }
            catch (org.json.JSONException e) { throw new AssertionError(e); }
            return !cancelled;
        }
        @Override public boolean send(okio.ByteString bytes) { throw new AssertionError(); }
        @Override public okhttp3.Request request() { throw new AssertionError(); }
        @Override public long queueSize() { return 0; }
        @Override public void cancel() { cancelled = true; }
        @Override public boolean close(int code, String reason) { throw new AssertionError(); }
        @Override public void ready() { throw new AssertionError(); }
        @Override public void event(JSONObject event) { throw new AssertionError(); }
        @Override public void disconnected(int reason) { disconnects.add(reason); }

        void reply(String id, JSONObject result) {
            ReflectionHelpers.callInstanceMethod(gateway, "receive",
                    ReflectionHelpers.ClassParameter.from(JSONObject.class, fields("id", id, "result", result)));
        }
    }

    @Test public void readTimeoutDiscardsLateReplyAndKeepsConcurrentReadAlive() {
        for (String method : List.of("session.list", "session.transcript")) {
            var socket = new Socket();
            var expired = new ArrayList<JSONObject>();
            var other = new ArrayList<JSONObject>();
            socket.gateway.rpc(method, fields(), expired::add);
            String first = socket.lastId;
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(5));
            String concurrent = method.equals("session.list") ? "session.transcript" : "session.list";
            socket.gateway.rpc(concurrent, fields(), other::add);
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(26));
            assertEquals(1, expired.size());
            assertNull(expired.get(0));
            assertTrue(other.isEmpty());
            socket.reply(first, fields());
            var result = fields("ok", true);
            socket.reply(socket.lastId, result);
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(5));
            assertEquals(1, expired.size());
            assertEquals(List.of(result), other);
            assertFalse(socket.cancelled);
            assertTrue(socket.disconnects.isEmpty());
        }
    }

    private static void assertTimeoutResets(String method) {
        var socket = new Socket();
        var replies = new ArrayList<JSONObject>();
        socket.gateway.rpc(method, fields(), replies::add);
        String first = socket.lastId;
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(5));
        socket.gateway.rpc("session.list", fields(), replies::add);
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(26));
        assertEquals(method, List.of(R.string.timeout), socket.disconnects);
        assertTrue(socket.cancelled);
        socket.reply(first, fields("subscription_id", "late"));
        socket.reply(socket.lastId, fields());
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(5));
        assertTrue(replies.isEmpty());
        assertEquals(1, socket.disconnects.size());
    }

    @Test public void resumeTimeoutDropsUnconfirmedSubscription() {
        assertTimeoutResets("session.resume");
    }

    @Test public void replayTimeoutDisconnectsInsteadOfCompletingWithNull() {
        assertTimeoutResets("session.events.since");
    }

    @Test public void otherRpcTimeoutsResetByDefault() {
        for (String method : List.of("session.create", "session.detach", "prompt.submit", "approval.respond",
                "clarify.respond", "runtime.describe", "future.method")) assertTimeoutResets(method);
    }

    @Test public void completedResumeDoesNotDisconnectAtItsDeadline() {
        var socket = new Socket();
        var replies = new ArrayList<JSONObject>();
        socket.gateway.rpc("session.resume", fields(), replies::add);
        var result = fields("subscription_id", "active");
        socket.reply(socket.lastId, result);
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(31));
        assertEquals(List.of(result), replies);
        assertFalse(socket.cancelled);
        assertTrue(socket.disconnects.isEmpty());
    }

    @Test public void expandedIpv6MatchesOnlyItsCanonicalHttpsOrigin() {
        String origin = Webapp.address("https://[2001:0db8:0000:0000:0000:0000:0000:0001]:9443");
        Gateway.Cookies cookies = new Gateway.Cookies(origin);
        HttpUrl login = HttpUrl.get(origin + "/auth/password-login");
        Cookie sample = Cookie.parse(login, "session=fixture; Path=/; HttpOnly");
        cookies.saveFromResponse(login, List.of(sample));
        HttpUrl ticket = HttpUrl.get("https://[2001:db8::1]:9443/api/webapp/socket-ticket?socket=gateway");
        assertEquals(List.of(sample), cookies.loadForRequest(ticket));
        for (String other : List.of("http://[2001:db8::1]:9443/", "https://[2001:db8::2]:9443/", "https://[2001:db8::1]/")) {
            HttpUrl url = HttpUrl.get(other);
            assertTrue(cookies.loadForRequest(url).isEmpty());
            cookies.saveFromResponse(url, List.of(Cookie.parse(url, "session=other; Path=/")));
        }
        assertEquals(List.of(sample), cookies.loadForRequest(ticket));
    }

    @Test public void signInIsIsolatedByOriginAndClearedOnExit() {
        Gateway.Cookies cookies = new Gateway.Cookies("https://example.org");
        HttpUrl url = HttpUrl.get("https://example.org/auth/password-login");
        Cookie sample = Cookie.parse(url, "session=fixture; Secure; Path=/; HttpOnly");
        cookies.saveFromResponse(url, List.of(sample));
        assertEquals(List.of(sample), cookies.loadForRequest(HttpUrl.get("https://example.org/api/webapp/socket-ticket?socket=gateway")));
        for (String other : List.of("http://example.org/", "https://sub.example.org/", "https://example.org:9443/")) {
            assertTrue(cookies.loadForRequest(HttpUrl.get(other)).isEmpty());
        }
        cookies.clear();
        cookies.saveFromResponse(url, List.of(sample)); // A cancelled response arrives after exit.
        assertTrue(cookies.loadForRequest(url).isEmpty());
    }
}

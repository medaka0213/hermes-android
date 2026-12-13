package io.github.medaka0213.hermes;

import android.content.Intent;
import android.widget.EditText;
import android.widget.TextView;
import java.util.ArrayDeque;
import java.util.List;
import okhttp3.Cookie;
import okhttp3.HttpUrl;
import okhttp3.WebSocket;
import org.json.JSONArray;
import org.json.JSONObject;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.android.util.concurrent.PausedExecutorService;
import org.robolectric.util.ReflectionHelpers;
import static io.github.medaka0213.hermes.Gateway.fields;
import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, qualifiers = "ja-rJP-w360dp-h760dp-port")
public class ChatTest {
    private static final String ORIGIN = "https://home.example.org";

    static ActivityController<ChatActivity> open(String origin) {
        var screen = Robolectric.buildActivity(ChatActivity.class, new Intent().putExtra("origin", origin));
        screen.get().getSharedPreferences("webapp", 0).edit().putString("origin", ORIGIN).apply();
        return screen.setup();
    }

    private static TrialApp savedLogin() {
        var app = (TrialApp)org.robolectric.RuntimeEnvironment.getApplication();
        // Keep ticket requests off the network. Drive the foreground socket explicitly below.
        ReflectionHelpers.setField(app, "io", new PausedExecutorService());
        shadowOf(app).grantPermissions(android.Manifest.permission.POST_NOTIFICATIONS);
        var url = HttpUrl.get(ORIGIN);
        var jar = new Gateway.Cookies(ORIGIN);
        jar.saveFromResponse(url, List.of(Cookie.parse(url, "session=test; Secure; Path=/")));
        app.access.login(ORIGIN, jar, "tester");
        return app;
    }

    private static Intent tap(TrialApp app, String id) {
        return new Intent().putExtra("binding", app.access.binding()).putExtra("conversation", id);
    }

    private static JSONObject snapshot(String id) {
        return fields("session_id", id, "subscription_id", "sub-" + id, "running", false, "prompts", new JSONArray());
    }

    private static final class ChatSocket implements WebSocket {
        final Gateway gateway;
        final ArrayDeque<JSONObject> requests = new ArrayDeque<>();

        ChatSocket(ChatActivity activity) throws Exception {
            gateway = ReflectionHelpers.getField(activity, "gateway");
            assertNotNull(gateway);
            ReflectionHelpers.setField(gateway, "socket", this);
            activity.ready();
            reply("runtime.describe", fields("session_create", true));
        }

        @Override public boolean send(String frame) {
            try { requests.add(new JSONObject(frame)); return true; }
            catch (org.json.JSONException e) { throw new AssertionError(e); }
        }
        @Override public boolean send(okio.ByteString bytes) { throw new AssertionError(); }
        @Override public okhttp3.Request request() { throw new AssertionError(); }
        @Override public long queueSize() { return 0; }
        @Override public void cancel() {}
        @Override public boolean close(int code, String reason) { return true; }

        JSONObject reply(String method, JSONObject result) throws Exception {
            JSONObject call = requests.poll();
            assertNotNull("Expected " + method, call);
            assertEquals(method, call.getString("method"));
            var packet = result == null ? fields("id", call.getString("id"), "error", fields("code", -32000))
                    : fields("id", call.getString("id"), "result", result);
            ReflectionHelpers.callInstanceMethod(gateway, "receive", ReflectionHelpers.ClassParameter.from(JSONObject.class, packet));
            return call.getJSONObject("params");
        }

        void list() throws Exception {
            reply("session.list", fields("sessions", new JSONArray().put(fields("session_id", "A", "title", "First"))
                    .put(fields("session_id", "B", "title", "Second"))));
            reply("session.list", fields("sessions", new JSONArray()));
        }
    }

    @Test public void offlineRoomKeepsReceiverAlertUntilSuccessfullySyncedAndVisible() throws Exception {
        var app = savedLogin();
        try (var screen = open(ORIGIN)) {
            ChatActivity a = screen.get();
            var socket = new ChatSocket(a);
            a.onNewIntent(tap(app, "A"));
            socket.list();
            socket.reply("session.resume", snapshot("A"));
            assertEquals("A", app.visibleChat);

            a.disconnected(R.string.socket_failed);
            new ChatAlerts(app, app.access.binding()).event(fields("type", "message.complete", "session_id", "A",
                    "payload", fields("status", "complete", "admission_id", "while-offline")));
            assertEquals(1, app.notifications.getActiveNotifications().length);
            assertNull(app.visibleChat);

            a.findViewById(R.id.refresh).performClick();
            var reconnect = new ChatSocket(a);
            screen.pause().resume();
            assertNull(app.visibleChat);
            reconnect.reply("session.resume", null);
            screen.pause().resume();
            assertNull(app.visibleChat);
            a.findViewById(R.id.refresh).performClick();
            screen.pause();
            reconnect.reply("session.resume", snapshot("A"));
            assertNull(app.visibleChat);
            assertEquals(1, app.notifications.getActiveNotifications().length);
            screen.resume();
            assertEquals("A", app.visibleChat);
            assertEquals(0, app.notifications.getActiveNotifications().length);
        }
    }

    @Test public void failedGapRecoveryDoesNotSuppressReceiverApproval() throws Exception {
        var app = savedLogin();
        try (var screen = open(ORIGIN)) {
            ChatActivity a = screen.get();
            var socket = new ChatSocket(a);
            a.onNewIntent(tap(app, "A"));
            socket.list();
            socket.reply("session.resume", snapshot("A"));
            assertEquals("A", app.visibleChat);
            EditText draft = a.findViewById(R.id.draft);
            draft.setText("unsent");

            a.event(fields("session_id", "A", "type", "session.replay_gap"));
            socket.reply("session.resume", null);
            JSONObject approval = fields("kind", "approval", "prompt_id", "approve", "execution_generation", 3,
                    "choices", new JSONArray().put("once").put("deny"), "command", "check the report");
            new ChatAlerts(app, app.access.binding()).event(fields("type", "approval.request", "session_id", "A",
                    "payload", approval));
            assertEquals(1, app.notifications.getActiveNotifications().length);
            assertNull(app.visibleChat);
            assertFalse(a.findViewById(R.id.send).isEnabled());
            screen.pause().resume();
            assertNull(app.visibleChat);

            a.onNewIntent(tap(app, "B"));
            assertTrue(socket.requests.isEmpty());
            a.onNewIntent(tap(app, "A"));
            assertNull(app.visibleChat);
            socket.reply("session.resume", snapshot("A").put("prompts", new JSONArray().put(approval))
                    .put("info", fields("cwd", "/workspace")));
            assertTrue(a.findViewById(R.id.review).isShown());
            assertEquals("unsent", draft.getText().toString());
            assertEquals("A", app.visibleChat);
            assertEquals(0, app.notifications.getActiveNotifications().length);
        }
    }

    @Test public void gapDuringRefreshKeepsAlertsUntilTheReplacementSnapshotIsVisible() throws Exception {
        var app = savedLogin();
        try (var screen = open(ORIGIN)) {
            ChatActivity a = screen.get();
            var socket = new ChatSocket(a);
            a.onNewIntent(tap(app, "A"));
            socket.list();
            socket.reply("session.resume", snapshot("A"));
            assertEquals("A", app.visibleChat);
            a.findViewById(R.id.refresh).performClick();
            a.event(fields("session_id", "A", "type", "session.replay_gap"));
            assertNull(app.visibleChat);
            assertEquals(1, socket.requests.size());
            new ChatAlerts(app, app.access.binding()).event(fields("type", "message.complete", "session_id", "A",
                    "payload", fields("status", "complete", "admission_id", "during-gap")));
            assertEquals(1, app.notifications.getActiveNotifications().length);

            socket.reply("session.resume", snapshot("A").put("subscription_id", "retired"));
            screen.pause().resume();
            assertNull(app.visibleChat);
            assertEquals(1, app.notifications.getActiveNotifications().length);
            assertFalse(a.findViewById(R.id.send).isEnabled());
            screen.pause();
            socket.reply("session.resume", snapshot("A").put("subscription_id", "current"));
            assertNull(app.visibleChat);
            assertEquals(1, app.notifications.getActiveNotifications().length);
            screen.resume();
            assertEquals("A", app.visibleChat);
            assertEquals(0, app.notifications.getActiveNotifications().length);
            assertTrue(a.findViewById(R.id.send).isEnabled());
        }
    }

    @Test public void gapBeforeTheFirstResumeReplyDoesNotOpenARetiredSubscription() throws Exception {
        var app = savedLogin();
        try (var screen = open(ORIGIN)) {
            ChatActivity a = screen.get();
            var socket = new ChatSocket(a);
            a.onNewIntent(tap(app, "A"));
            socket.list();
            a.event(fields("session_id", "A", "type", "session.replay_gap"));
            a.event(fields("session_id", "B", "type", "session.replay_gap"));
            socket.reply("session.resume", snapshot("A").put("subscription_id", "retired"));
            assertNull(app.visibleChat);
            assertEquals("A", socket.reply("session.resume", snapshot("A")).getString("session_id"));
            assertEquals("A", app.visibleChat);
            a.findViewById(R.id.refresh).performClick();
            socket.reply("session.resume", snapshot("B"));
            assertNull(app.visibleChat);
            assertFalse(a.findViewById(R.id.send).isEnabled());
        }
    }

    @Test public void failedSubmissionStopsSuppressionWithoutReplayingTheDraft() throws Exception {
        var app = savedLogin();
        try (var screen = open(ORIGIN)) {
            ChatActivity a = screen.get();
            var socket = new ChatSocket(a);
            a.onNewIntent(tap(app, "A"));
            socket.list();
            socket.reply("session.resume", snapshot("A"));
            EditText draft = a.findViewById(R.id.draft);
            draft.setText("unsent");
            a.findViewById(R.id.send).performClick();
            socket.reply("prompt.submit", null);
            assertNull(app.visibleChat);
            assertFalse(a.findViewById(R.id.send).isEnabled());
            a.findViewById(R.id.refresh).performClick();
            socket.reply("session.resume", snapshot("A"));
            assertEquals("A", app.visibleChat);
            assertEquals("unsent", draft.getText().toString());
            assertTrue(socket.requests.isEmpty());
        }
    }

    @Test public void newerTapSupersedesAndDetachesDelayedResume() throws Exception {
        supersededResume(snapshot("A"));
    }

    @Test public void newerTapStillOpensAfterEarlierResumeFails() throws Exception {
        supersededResume(null);
    }

    private void supersededResume(JSONObject earlier) throws Exception {
        var app = savedLogin();
        try (var screen = open(ORIGIN)) {
            ChatActivity a = screen.get();
            var socket = new ChatSocket(a);
            socket.list();
            a.onNewIntent(tap(app, "A"));
            socket.list();
            a.onNewIntent(tap(app, "B"));
            assertEquals("A", socket.reply("session.resume", earlier).getString("session_id"));
            assertNull(app.visibleChat);
            assertNull(a.findViewById(R.id.draft));
            if (earlier != null) {
                var detached = socket.reply("session.detach", fields());
                assertEquals("A", detached.getString("session_id"));
                assertEquals("sub-A", detached.getString("subscription_id"));
            }
            socket.list();
            assertEquals("B", socket.reply("session.resume", snapshot("B")).getString("session_id"));
            assertEquals("B", app.visibleChat);
            assertEquals("Second", ((TextView)a.findViewById(R.id.heading)).getText().toString());

            EditText draft = a.findViewById(R.id.draft);
            draft.setText("unsent");
            a.onNewIntent(tap(app, "A"));
            assertSame(draft, a.findViewById(R.id.draft));
            assertEquals("unsent", draft.getText().toString());
            assertTrue(socket.requests.isEmpty());
        }
    }

    @Test public void validTapRetriesSavedLoginAndKeepsLatestDestinationAcrossFailures() throws Exception {
        var app = savedLogin();
        String binding = app.access.binding();
        try (var screen = open(ORIGIN)) {
            ChatActivity a = screen.get();
            a.onNewIntent(tap(app, "A"));
            a.disconnected(R.string.socket_failed);
            assertNotNull(a.findViewById(R.id.signin));
            a.onNewIntent(tap(app, "B").putExtra("binding", "stale"));
            assertNotNull(a.findViewById(R.id.signin));

            a.onNewIntent(tap(app, "B"));
            assertNotNull(a.findViewById(R.id.history));
            a.disconnected(R.string.timeout);
            assertNotNull(a.findViewById(R.id.signin));
            a.onNewIntent(tap(app, "B"));
            var socket = new ChatSocket(a);
            socket.list();
            assertEquals("B", socket.reply("session.resume", snapshot("B")).getString("session_id"));
            assertEquals("B", app.visibleChat);
            assertEquals(binding, app.access.binding());
        }
    }

    @Test public void failedRestoreNeverCarriesATapIntoAnotherUsersSignIn() throws Exception {
        var app = savedLogin();
        String binding = app.access.binding();
        try (var screen = open(ORIGIN)) {
            ChatActivity a = screen.get();
            a.disconnected(R.string.timeout);
            a.onNewIntent(tap(app, "B"));
            assertNotNull(a.findViewById(R.id.history));
            a.disconnected(R.string.socket_failed);
            ((EditText)a.findViewById(R.id.username)).setText("other");
            ((EditText)a.findViewById(R.id.password)).setText("example");
            a.findViewById(R.id.signin).performClick();
            var socket = new ChatSocket(a);
            socket.list();
            assertNotEquals(binding, app.access.binding());
            assertEquals("other", app.access.user());
            assertTrue(socket.requests.isEmpty());
            assertNull(app.visibleChat);
        }
    }

    @Test public void retriedNotificationSurvivesSocketLossBeforeItsRoomArrives() throws Exception {
        var app = savedLogin();
        try (var screen = open(ORIGIN)) {
            ChatActivity a = screen.get();
            a.disconnected(R.string.timeout);
            a.onNewIntent(tap(app, "B"));
            var socket = new ChatSocket(a);
            socket.list();
            assertEquals("session.resume", socket.requests.element().getString("method"));
            a.disconnected(R.string.socket_failed);
            a.findViewById(R.id.refresh).performClick();
            var reconnect = new ChatSocket(a);
            reconnect.list();
            assertEquals("B", reconnect.reply("session.resume", snapshot("B")).getString("session_id"));
            assertEquals("B", app.visibleChat);
        }
    }

    @Test public void refusesStaleTarget() {
        try (var screen = open("https://other.example.org")) { assertTrue(screen.get().isFinishing()); }
    }

    @Test public void nativeFormRequiresBothFieldsAndDoesNotRestoreSecrets() {
        try (var screen = open(ORIGIN)) {
            ChatActivity a = screen.get();
            assertEquals(ORIGIN, ((TextView)a.findViewById(R.id.host)).getText().toString());
            EditText field = a.findViewById(R.id.password);
            assertFalse(field.isSaveEnabled());
            field.setText("example");
            a.findViewById(R.id.signin).performClick();
            assertTrue(((TextView)a.findViewById(R.id.problem)).length() > 0);
            assertNull(shadowOf(a).getNextStartedActivity());
            screen.recreate();
            assertEquals(0, ((EditText)screen.get().findViewById(R.id.password)).length());
        }
    }
}

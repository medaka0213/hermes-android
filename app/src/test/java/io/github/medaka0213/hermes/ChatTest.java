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
        boolean rejectTranscript;
        // The status poll is answered on demand, so it does not disturb the ordered requests.
        JSONObject statusPoll;

        ChatSocket(ChatActivity activity) throws Exception {
            gateway = ReflectionHelpers.getField(activity, "gateway");
            assertNotNull(gateway);
            ReflectionHelpers.setField(gateway, "socket", this);
            activity.ready();
            reply("runtime.describe", fields("session_create", true));
        }

        @Override public boolean send(String frame) {
            try {
                JSONObject request = new JSONObject(frame);
                if (rejectTranscript && "session.transcript".equals(request.optString("method"))) return false;
                if ("session.active_list".equals(request.optString("method"))) statusPoll = request;
                else requests.add(request);
                return true;
            } catch (org.json.JSONException e) { throw new AssertionError(e); }
        }
        @Override public boolean send(okio.ByteString bytes) { throw new AssertionError(); }
        @Override public okhttp3.Request request() { throw new AssertionError(); }
        @Override public long queueSize() { return 0; }
        @Override public void cancel() {}
        @Override public boolean close(int code, String reason) { return true; }

        void statuses(JSONArray sessions) {
            assertNotNull("Expected session.active_list", statusPoll);
            var packet = fields("id", statusPoll.optString("id"), "result", fields("sessions", sessions));
            statusPoll = null;
            ReflectionHelpers.callInstanceMethod(gateway, "receive", ReflectionHelpers.ClassParameter.from(JSONObject.class, packet));
        }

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
            JSONObject live = reply("session.list", fields("sessions", new JSONArray().put(fields("session_id", "A", "title", "First"))
                    .put(fields("session_id", "B", "title", "Second"))));
            assertTrue(live.optBoolean("picker"));
            assertTrue(live.optInt("limit") <= 80);
            JSONObject stored = reply("session.list", fields("sessions", new JSONArray()));
            assertTrue(stored.optBoolean("picker"));
        }

        void lookup(String scope, JSONArray sessions) throws Exception {
            var params = reply("session.list", fields("sessions", sessions));
            assertEquals(scope, params.getString("scope"));
            assertEquals(200, params.getInt("limit"));
            assertFalse(params.optBoolean("picker"));
        }
    }

    @Test public void branchingOpensTheNewChatOnceTheListHasLoaded() throws Exception {
        var app = savedLogin();
        try (var screen = open(ORIGIN)) {
            ChatActivity a = screen.get();
            var socket = new ChatSocket(a);
            socket.list();
            ((android.widget.ListView)a.findViewById(R.id.history)).performItemClick(null, 0, 0);
            socket.reply("session.resume", snapshot("A").put("messages_omitted", true));
            socket.reply("session.transcript", fields("session_id", "A", "rows", new JSONArray()));

            ((EditText)a.findViewById(R.id.draft)).setText("unsent in A");
            a.openBranchedSession("B");
            java.util.Map<String, String> drafts = ReflectionHelpers.getField(a, "sessionDrafts");
            assertEquals("unsent in A", drafts.get("A"));
            socket.reply("session.detach", fields());
            socket.reply("session.list", fields("sessions", new JSONArray().put(fields("session_id", "B", "title", "Branch"))));
            socket.reply("session.list", fields("sessions", new JSONArray()));
            var resumed = socket.reply("session.resume", snapshot("B"));
            assertEquals("B", resumed.getString("session_id"));
        }
    }

    @Test public void selectingAnExistingChatAttachesWithoutFullHistoryAndPagesLatestFirst() throws Exception {
        var app = savedLogin();
        try (var screen = open(ORIGIN)) {
            ChatActivity a = screen.get();
            var socket = new ChatSocket(a);
            socket.list();
            ((android.widget.ListView)a.findViewById(R.id.history)).performItemClick(null, 0, 0);
            var params = socket.reply("session.resume", snapshot("A").put("messages_omitted", true));
            assertTrue("Do not request the full transcript", params.optBoolean("omit_messages"));
            assertFalse(params.optBoolean("display_projection"));
            assertNotNull(a.findViewById(R.id.messages));
            assertNull(app.visibleChat);
            assertFalse(a.findViewById(R.id.send).isEnabled());
            var page = socket.reply("session.transcript", fields("session_id", "A", "rows", new JSONArray()
                    .put(fields("role", "user", "text", "Question"))
                    .put(fields("role", "assistant", "text", "Answer")), "next_cursor", "older"));
            assertEquals("A", page.getString("session_id"));
            assertEquals("latest", page.getString("order"));
            assertEquals(8, page.getInt("limit"));
            assertFalse(page.has("cursor"));
            var list = (android.widget.ListView)a.findViewById(R.id.messages);
            assertEquals(2, list.getCount());
            assertEquals("A", app.visibleChat);
            assertTrue(a.findViewById(R.id.send).isEnabled());
            shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofSeconds(65));
            assertEquals(2, list.getCount());
            assertEquals(0, ((TextView)a.findViewById(R.id.status)).length());
        }
    }

    @Test public void synchronousFirstTranscriptSendFailureLeavesTheSameRoomReadyToReconnect() throws Exception {
        var app = savedLogin();
        try (var screen = open(ORIGIN)) {
            var a = screen.get();
            var socket = new ChatSocket(a);
            a.onNewIntent(tap(app, "B"));
            socket.list();
            socket.rejectTranscript = true;
            var snap = snapshot("B").put("messages_omitted", true);
            socket.reply("session.resume", snap);
            assertNotNull(a.findViewById(R.id.messages));
            assertNull(app.visibleChat);
            assertFalse(a.findViewById(R.id.send).isEnabled());
            TextView retry = a.findViewById(R.id.refresh);
            assertTrue(retry.isEnabled());
            assertEquals(a.getString(R.string.reconnect), retry.getText().toString());
            retry.performClick();
            var reconnect = new ChatSocket(a);
            assertEquals("B", reconnect.reply("session.resume", snap).getString("session_id"));
            reconnect.reply("session.transcript", fields("session_id", "B", "rows", new JSONArray()));
            assertEquals("B", app.visibleChat);
            assertTrue(a.findViewById(R.id.send).isEnabled());
        }
    }

    @Test public void pagePastToolOnlyRowsAndPrependOlderMessagesWithoutReplacingDraft() throws Exception {
        savedLogin();
        try (var screen = open(ORIGIN)) {
            var a = screen.get();
            var socket = new ChatSocket(a);
            socket.list();
            ((android.widget.ListView)a.findViewById(R.id.history)).performItemClick(null, 0, 0);
            socket.reply("session.resume", snapshot("A").put("messages_omitted", true));
            var head = socket.reply("session.transcript", toolOnly("more"));
            assertEquals(8, head.getInt("limit"));
            assertFalse(head.has("cursor"));
            var skip = socket.reply("session.transcript", toolOnly("more2"));
            assertEquals("more", skip.getString("cursor"));
            var page = socket.reply("session.transcript", fields("session_id", "A", "rows", new JSONArray()
                    .put(fields("role", "assistant", "text", "Latest")), "next_cursor", "previous"));
            assertEquals("more2", page.getString("cursor"));
            assertEquals(8, page.getInt("limit"));
            assertEquals("latest", page.getString("order"));
            EditText draft = a.findViewById(R.id.draft);
            draft.setText("kept");
            var more = a.findViewById(R.id.older);
            assertTrue(more.isShown());
            more.performClick();
            more.performClick();
            page = socket.reply("session.transcript", fields("session_id", "A", "rows", new JSONArray()
                    .put(fields("role", "user", "text", "Previous"))));
            assertEquals("previous", page.getString("cursor"));
            assertEquals(8, page.getInt("limit"));
            assertEquals("latest", page.getString("order"));
            assertTrue(socket.requests.isEmpty());
            assertFalse(more.isShown());
            var list = (android.widget.ListView)a.findViewById(R.id.messages);
            assertEquals(2, list.getCount());
            var first = list.getAdapter().getView(0, null, list);
            assertEquals("Previous", ((TextView)first.findViewById(R.id.content)).getText().toString());
            assertEquals("kept", draft.getText().toString());
        }
    }

    private static JSONObject toolOnly(String next) {
        return fields("session_id", "A", "rows", new JSONArray().put(fields("role", "tool", "text", "result")),
                "next_cursor", next);
    }

    @Test public void aThirdToolOnlyPageStopsAtTheOlderButtonWhichSkipsTwoPagesToo() throws Exception {
        var app = savedLogin();
        try (var screen = open(ORIGIN)) {
            var a = screen.get();
            var socket = new ChatSocket(a);
            socket.list();
            ((android.widget.ListView)a.findViewById(R.id.history)).performItemClick(null, 0, 0);
            socket.reply("session.resume", snapshot("A").put("messages_omitted", true));
            String used = "";
            for (String next : List.of("c1", "c2", "c3")) {
                var params = socket.reply("session.transcript", toolOnly(next));
                assertEquals(8, params.getInt("limit"));
                assertEquals("latest", params.getString("order"));
                assertEquals(used, params.optString("cursor"));
                used = next;
            }
            assertTrue("Two automatic extra reads, no more", socket.requests.isEmpty());
            var more = a.findViewById(R.id.older);
            assertTrue(more.isShown());
            assertTrue(more.isEnabled());
            assertTrue(a.findViewById(R.id.send).isEnabled());
            assertEquals("A", app.visibleChat);
            assertEquals(a.getString(R.string.no_recent), ((TextView)a.findViewById(R.id.status)).getText().toString());
            more.performClick();
            assertEquals("c3", socket.reply("session.transcript", toolOnly("c4")).getString("cursor"));
            assertEquals("c4", socket.reply("session.transcript", toolOnly("c5")).getString("cursor"));
            var last = socket.reply("session.transcript", fields("session_id", "A", "rows", new JSONArray()
                    .put(fields("role", "assistant", "text", "Found")), "next_cursor", "c6"));
            assertEquals("c5", last.getString("cursor"));
            assertEquals(8, last.getInt("limit"));
            assertTrue(socket.requests.isEmpty());
            assertEquals(1, ((android.widget.ListView)a.findViewById(R.id.messages)).getCount());
            assertTrue(more.isShown());
            assertTrue(a.findViewById(R.id.send).isEnabled());
        }
    }

    @Test public void resetAfterToolOnlyPageStopsAtManualRetryAndKeepsTheAlertUnread() throws Exception {
        var app = savedLogin();
        try (var screen = open(ORIGIN)) {
            var a = screen.get();
            var socket = new ChatSocket(a);
            new ChatAlerts(app, app.access.binding()).event(fields("type", "message.complete", "session_id", "A",
                    "payload", fields("status", "complete", "admission_id", "not-read")));
            a.onNewIntent(tap(app, "A"));
            socket.list();
            var snap = snapshot("A").put("messages_omitted", true);
            socket.reply("session.resume", snap);
            socket.reply("session.transcript", toolOnly("more"));
            socket.reply("session.transcript", toolOnly("more2"));
            var skip = socket.reply("session.transcript", fields("session_id", "A", "rows", new JSONArray(), "reset", true));
            assertEquals("more2", skip.getString("cursor"));
            assertTrue("Must not restart the resume/skip/reset cycle", socket.requests.isEmpty());
            screen.pause().resume();
            assertNull(app.visibleChat);
            assertEquals(1, app.notifications.getActiveNotifications().length);
            assertFalse(a.findViewById(R.id.send).isEnabled());
            assertEquals(a.getString(R.string.rpc_failed), ((TextView)a.findViewById(R.id.status)).getText().toString());
            assertTrue(a.findViewById(R.id.refresh).isEnabled());
            a.findViewById(R.id.refresh).performClick();
            socket.reply("session.resume", snap);
            var retry = socket.reply("session.transcript", fields("session_id", "A", "rows", new JSONArray()
                    .put(fields("role", "assistant", "text", "Answer"))));
            assertFalse(retry.has("cursor"));
            assertEquals("A", app.visibleChat);
            assertEquals(0, app.notifications.getActiveNotifications().length);
            assertTrue(a.findViewById(R.id.send).isEnabled());
        }
    }

    @Test public void untitledLiveRowsGetPreviewsWithoutBlockingTheListOrChangingOrder() throws Exception {
        savedLogin();
        try (var screen = open(ORIGIN)) {
            var a = screen.get();
            var socket = new ChatSocket(a);
            JSONArray live = new JSONArray().put(fields("session_id", "A", "message_count", 3))
                    .put(fields("session_id", "B", "title", "Second"));
            assertTrue(socket.reply("session.list", fields("sessions", live)).optBoolean("picker"));
            socket.reply("session.list", fields("sessions", new JSONArray()));
            var list = (android.widget.ListView)a.findViewById(R.id.history);
            assertTrue(list.isEnabled());
            assertTrue(a.findViewById(R.id.refresh).isEnabled());
            var extra = socket.reply("session.list", fields("sessions", new JSONArray()
                    .put(fields("session_id", "B", "preview", "Unrelated"))
                    .put(fields("session_id", "A", "preview", "First question"))));
            assertTrue(extra.getBoolean("picker"));
            assertEquals("live", extra.getString("scope"));
            assertTrue(extra.getInt("limit") <= 80);
            var first = list.getAdapter().getView(0, null, list);
            assertEquals("First question", ((TextView)first.findViewById(R.id.name)).getText().toString());
            assertTrue(socket.requests.isEmpty());
        }
    }

    @Test public void storedPreviewsFillOnlyMissingLabelsOnTheMergedRows() throws Exception {
        savedLogin();
        try (var screen = open(ORIGIN)) {
            var a = screen.get();
            var socket = new ChatSocket(a);
            var live = new JSONArray().put(fields("session_id", "A", "message_count", 3))
                    .put(fields("session_id", "B", "message_count", 1))
                    .put(fields("session_id", "C", "title", "Named"))
                    .put(fields("session_id", "D", "preview", "Already visible"));
            var stored = new JSONArray();
            for (String id : List.of("D", "C", "B", "A")) stored.put(fields("session_id", id, "message_count", 1));
            socket.reply("session.list", fields("sessions", live));
            socket.reply("session.list", fields("sessions", stored));
            var list = (android.widget.ListView)a.findViewById(R.id.history);
            assertTrue(list.isEnabled());
            assertEquals(4, list.getCount());
            var first = socket.reply("session.list", fields("sessions", new JSONArray()
                    .put(fields("session_id", "B", "preview", "Live question"))));
            assertEquals("live", first.getString("scope"));
            assertTrue(first.getBoolean("picker"));
            assertTrue(a.findViewById(R.id.refresh).isEnabled());
            var second = socket.reply("session.list", fields("sessions", new JSONArray()
                    .put(fields("session_id", "A2", "id", "A", "preview", "Wrong ID"))
                    .put(fields("session_id", "D", "preview", "Older preview"))
                    .put(fields("session_id", "C", "preview", "Not a title"))
                    .put(fields("session_id", "B", "preview", "Older question"))
                    .put(fields("session_id", "A", "preview", "Stored question"))));
            assertEquals("stored", second.getString("scope"));
            assertTrue(second.getBoolean("picker"));
            var labels = List.of("Stored question", "Live question", "Named", "Already visible");
            assertEquals(labels.size(), list.getCount());
            for (int i = 0; i < labels.size(); i++) {
                var row = list.getAdapter().getView(i, null, list);
                assertEquals(labels.get(i), ((TextView)row.findViewById(R.id.name)).getText().toString());
            }
            assertFalse(((JSONObject)list.getItemAtPosition(2)).has("preview"));
            assertTrue(socket.requests.isEmpty());
        }
    }

    @Test public void firstListTimeoutStopsImmediatelyAndNamesTheStage() throws Exception {
        savedLogin();
        try (var screen = open(ORIGIN)) {
            var a = screen.get();
            var socket = new ChatSocket(a);
            assertTrue(((TextView)a.findViewById(R.id.status)).getText().toString().contains("一覧"));
            shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofSeconds(31));
            assertTrue(a.findViewById(R.id.refresh).isEnabled());
            assertEquals(1, socket.requests.size());
            assertEquals(a.getString(R.string.refresh), ((TextView)a.findViewById(R.id.refresh)).getText().toString());
        }
    }

    @Test public void streamingBetweenAttachAndTranscriptDoesNotDisappearOnPageArrival() throws Exception {
        savedLogin();
        try (var screen = open(ORIGIN)) {
            var a = screen.get();
            var socket = new ChatSocket(a);
            socket.list();
            ((android.widget.ListView)a.findViewById(R.id.history)).performItemClick(null, 0, 0);
            socket.reply("session.resume", snapshot("A").put("running", true).put("messages_omitted", true)
                    .put("last_sequence", 5).put("replay_epoch", "epoch"));
            var chunk = fields("type", "message.delta", "session_id", "A", "seq", 6, "replay_epoch", "epoch",
                    "payload", fields("text", "hello"));
            a.event(chunk);
            socket.reply("session.transcript", fields("session_id", "A", "rows", new JSONArray()
                    .put(fields("role", "user", "text", "Question"))));
            var list = (android.widget.ListView)a.findViewById(R.id.messages);
            assertEquals("The first delta must survive the page itself", 2, list.getCount());
            a.event(chunk);
            assertEquals(2, list.getCount());
            var tail = list.getAdapter().getView(1, null, list);
            assertEquals("hello", ((TextView)tail.findViewById(R.id.content)).getText().toString());
        }
    }

    @Test public void refreshKeepsDeltasNewerThanResumeAndIgnoresDuplicates() throws Exception {
        savedLogin();
        try (var screen = open(ORIGIN)) {
            var a = screen.get();
            var socket = new ChatSocket(a);
            socket.list();
            ((android.widget.ListView)a.findViewById(R.id.history)).performItemClick(null, 0, 0);
            socket.reply("session.resume", snapshot("A").put("running", true)
                    .put("last_sequence", 3).put("replay_epoch", "epoch"));
            a.findViewById(R.id.refresh).performClick();
            var chunk = fields("type", "message.delta", "session_id", "A", "seq", 5,
                    "replay_epoch", "epoch", "payload", fields("text", "newer"));
            a.event(fields("type", "message.delta", "session_id", "A", "seq", 4,
                    "replay_epoch", "epoch", "payload", fields("text", "covered")));
            a.event(chunk);
            socket.reply("session.resume", snapshot("A").put("running", true).put("messages_omitted", true)
                    .put("last_sequence", 4).put("replay_epoch", "epoch"));
            socket.reply("session.transcript", fields("session_id", "A", "rows", new JSONArray()
                    .put(fields("role", "assistant", "text", "covered"))));
            var list = (android.widget.ListView)a.findViewById(R.id.messages);
            assertEquals(2, list.getCount());
            a.event(chunk);
            var tail = list.getAdapter().getView(1, null, list);
            assertEquals("newer", ((TextView)tail.findViewById(R.id.content)).getText().toString());
        }
    }

    @Test public void historyTimeoutAndLateReplyLeaveThePartialAnswerOnScreen() throws Exception {
        var app = savedLogin();
        try (var screen = open(ORIGIN)) {
            var a = screen.get();
            var socket = new ChatSocket(a);
            a.onNewIntent(tap(app, "A"));
            socket.list();
            var snap = snapshot("A").put("running", true).put("last_sequence", 1).put("replay_epoch", "epoch");
            socket.reply("session.resume", snap);
            a.event(fields("type", "message.delta", "session_id", "A", "seq", 2, "replay_epoch", "epoch",
                    "payload", fields("text", "Partial")));
            a.findViewById(R.id.refresh).performClick();
            socket.reply("session.resume", snap.put("messages_omitted", true).put("last_sequence", 2));
            a.event(fields("type", "message.delta", "session_id", "A", "seq", 3, "replay_epoch", "epoch",
                    "payload", fields("text", " answer")));
            shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofSeconds(31));
            socket.reply("session.transcript", fields("session_id", "A", "rows", new JSONArray()));
            var list = (android.widget.ListView)a.findViewById(R.id.messages);
            assertEquals(1, list.getCount());
            var row = list.getAdapter().getView(0, null, list);
            assertEquals("Partial answer", ((TextView)row.findViewById(R.id.content)).getText().toString());
            assertTrue(a.findViewById(R.id.refresh).isEnabled());
            assertNull(app.visibleChat);
        }
    }

    @Test public void aLatePageAfterTheDeadlineCannotMarkAnUnseenRoomRead() throws Exception {
        var app = savedLogin();
        try (var screen = open(ORIGIN)) {
            var a = screen.get();
            var socket = new ChatSocket(a);
            socket.list();
            ((android.widget.ListView)a.findViewById(R.id.history)).performItemClick(null, 0, 0);
            socket.reply("session.resume", snapshot("A").put("messages_omitted", true));
            shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofSeconds(31));
            socket.reply("session.transcript", fields("session_id", "A", "rows", new JSONArray()));
            assertNull(app.visibleChat);
            assertFalse(a.findViewById(R.id.send).isEnabled());
            assertTrue(a.findViewById(R.id.refresh).isEnabled());
            assertEquals(a.getString(R.string.refresh), ((TextView)a.findViewById(R.id.refresh)).getText().toString());
            a.findViewById(R.id.refresh).performClick();
            var params = socket.reply("session.resume", snapshot("A").put("messages_omitted", true));
            assertTrue(params.optBoolean("omit_messages"));
            socket.reply("session.transcript", fields("session_id", "B", "rows", new JSONArray()));
            assertNull(app.visibleChat);
            assertFalse(a.findViewById(R.id.send).isEnabled());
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

    @Test public void tapAndRecreationResolveLastWatchedChatWithoutBlockingTheCompactList() throws Exception {
        resolveLastChat("live");
    }

    @Test public void tapAndRecreationResolveThe200thStoredOnlyChat() throws Exception {
        resolveLastChat("stored");
    }

    private void resolveLastChat(String scope) throws Exception {
        var app = savedLogin();
        try (var screen = open(ORIGIN)) {
            String id = scope + "-200";
            screen.get().onNewIntent(tap(app, id));
            JSONArray compact = new JSONArray(), full = new JSONArray();
            for (int i = 1; i <= 200; i++) {
                JSONObject row = fields("session_id", scope + "-" + i, "title", "Chat " + i);
                if (i <= 80) compact.put(row);
                full.put(row);
            }
            for (int attempt = 0; attempt < 2; attempt++) {
                if (attempt == 1) screen.recreate();
                var a = screen.get();
                var socket = new ChatSocket(a);
                for (String source : List.of("live", "stored")) {
                    var page = socket.reply("session.list", fields("sessions", scope.equals(source) ? compact : new JSONArray()));
                    assertEquals(source, page.getString("scope"));
                    assertEquals(80, page.getInt("limit"));
                    assertTrue(page.optBoolean("picker"));
                }
                if (scope.equals("stored")) socket.lookup("live", new JSONArray());
                var list = (android.widget.ListView)a.findViewById(R.id.history);
                assertEquals(80, list.getCount());
                assertTrue(list.isEnabled());
                assertTrue(a.findViewById(R.id.refresh).isEnabled());
                socket.lookup(scope, full);
                assertEquals(id, socket.reply("session.resume", snapshot(id)).getString("session_id"));
                assertEquals(id, app.visibleChat);
                assertTrue(socket.requests.isEmpty());
            }
        }
    }

    @Test public void lateWatchedLookupCannotSupersedeANewerTap() throws Exception {
        lateLookupAfterNewTap("live");
    }

    @Test public void lateStoredLookupCannotSupersedeANewerTap() throws Exception {
        lateLookupAfterNewTap("stored");
    }

    private void lateLookupAfterNewTap(String scope) throws Exception {
        var app = savedLogin();
        try (var screen = open(ORIGIN)) {
            var a = screen.get();
            var socket = new ChatSocket(a);
            a.onNewIntent(tap(app, "C"));
            socket.list();
            if (scope.equals("stored")) socket.lookup("live", new JSONArray());
            a.onNewIntent(tap(app, "B"));
            socket.lookup(scope, new JSONArray().put(fields("session_id", "C")));
            socket.list();
            assertEquals("B", socket.reply("session.resume", snapshot("B")).getString("session_id"));
            assertEquals("B", app.visibleChat);
            assertTrue(socket.requests.isEmpty());
        }
    }

    @Test public void watchedLookupNeverResumesAnUnlistedIdOrAnotherAccount() throws Exception {
        var app = savedLogin();
        try (var screen = open(ORIGIN)) {
            var a = screen.get();
            var socket = new ChatSocket(a);
            a.onNewIntent(tap(app, "C"));
            socket.list();
            var unrelated = new JSONArray().put(fields("session_id", "C2", "id", "C"));
            socket.lookup("live", unrelated);
            socket.lookup("stored", unrelated);
            assertTrue(socket.requests.isEmpty());
            assertTrue(a.findViewById(R.id.history).isEnabled());
            assertEquals(a.getString(R.string.rpc_failed), ((TextView)a.findViewById(R.id.status)).getText().toString());
            assertNull(app.visibleChat);
            a.onNewIntent(tap(app, "C"));
            socket.list();
            app.signOut();
            socket.lookup("live", new JSONArray().put(fields("session_id", "C")));
            assertTrue(socket.requests.isEmpty());
            assertNull(app.visibleChat);
        }
    }

    @Test public void storedLookupCannotResumeAfterSignOut() throws Exception {
        var app = savedLogin();
        try (var screen = open(ORIGIN)) {
            var a = screen.get();
            var socket = new ChatSocket(a);
            a.onNewIntent(tap(app, "C"));
            socket.list();
            socket.lookup("live", new JSONArray());
            app.signOut();
            socket.lookup("stored", new JSONArray().put(fields("session_id", "C")));
            assertTrue(socket.requests.isEmpty());
            assertNull(app.visibleChat);
        }
    }

    @Test public void newerTapWhileHistoryIsLoadingDoesNotMarkFirstChatRead() throws Exception {
        var app = savedLogin();
        try (var screen = open(ORIGIN)) {
            var a = screen.get();
            var socket = new ChatSocket(a);
            a.onNewIntent(tap(app, "A"));
            socket.list();
            socket.reply("session.resume", snapshot("A").put("messages_omitted", true));
            a.onNewIntent(tap(app, "B"));
            socket.reply("session.transcript", fields("session_id", "A", "rows", new JSONArray()));
            assertNull(app.visibleChat);
            assertEquals("sub-A", socket.reply("session.detach", fields()).getString("subscription_id"));
            socket.list();
            assertEquals("B", socket.reply("session.resume", snapshot("B")).getString("session_id"));
            assertEquals("B", app.visibleChat);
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

    @Test public void projectPickerFiltersConversationsAndSeedsNewSessionCwd() throws Exception {
        savedLogin();
        try (var screen = open(ORIGIN)) {
            ChatActivity a = screen.get();
            var socket = new ChatSocket(a);
            socket.reply("session.list", fields("sessions", new JSONArray()
                    .put(fields("session_id", "A", "title", "Alpha work", "cwd", "/work/alpha", "model", "gpt-5.4"))
                    .put(fields("session_id", "B", "title", "Beta work", "cwd", "/work/beta"))));
            socket.reply("session.list", fields("sessions", new JSONArray()));
            android.widget.ListView list = a.findViewById(R.id.history);
            assertEquals(2, list.getCount());

            a.findViewById(R.id.project_pick).performClick();
            socket.reply("projects.list", fields("projects", new JSONArray()
                    .put(fields("id", "proj-1", "slug", "alpha", "name", "Alpha", "primary_path", "/work/alpha", "archived", false))));
            var dlg = org.robolectric.shadows.ShadowAlertDialog.getLatestAlertDialog();
            org.robolectric.Shadows.shadowOf(dlg).clickOnItem(1);
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();

            JSONObject activeReq = socket.reply("projects.set_active", fields("active_id", "proj-1"));
            assertEquals("proj-1", activeReq.getString("id"));
            assertEquals(1, list.getCount());
            assertEquals("Alpha work", ((TextView)list.getAdapter().getView(0, null, list).findViewById(R.id.name)).getText().toString());

            a.findViewById(R.id.create).performClick();
            JSONObject createParams = socket.reply("session.create", snapshot("C"));
            assertEquals("/work/alpha", createParams.getString("cwd"));
            assertTrue(createParams.getBoolean("cwd_explicit"));
        }
    }

    @Test public void preservesPerSessionDraftInMemoryAndPrefillsSharedTextWithoutAutoSending() throws Exception {
        savedLogin();
        Intent shareIntent = new Intent().putExtra("origin", ORIGIN).putExtra("shared_text", "https://example.org/doc");
        try (var screen = Robolectric.buildActivity(ChatActivity.class, shareIntent)) {
            screen.get().getSharedPreferences("webapp", 0).edit().putString("origin", ORIGIN).apply();
            screen.setup();
            ChatActivity a = screen.get();
            var socket = new ChatSocket(a);
            socket.list();
            assertTrue(a.findViewById(R.id.share_banner).isShown());

            // Open chat A -> shared text is prefilled without auto-sending
            ((android.widget.ListView)a.findViewById(R.id.history)).performItemClick(null, 0, 0);
            socket.reply("session.resume", snapshot("A"));
            EditText draftA = a.findViewById(R.id.draft);
            assertEquals("https://example.org/doc", draftA.getText().toString());
            assertTrue("Shared text must not auto-send", socket.requests.isEmpty());

            // Append user notes, leave room A, open room B, return to room A -> draft restored
            draftA.setText("https://example.org/doc\nSummarize this");
            a.findViewById(R.id.up).performClick();
            socket.reply("session.detach", fields());
            socket.list();
            assertFalse(a.findViewById(R.id.share_banner).isShown());

            ((android.widget.ListView)a.findViewById(R.id.history)).performItemClick(null, 1, 1);
            socket.reply("session.resume", snapshot("B"));
            assertEquals("", ((EditText)a.findViewById(R.id.draft)).getText().toString());
            a.findViewById(R.id.up).performClick();
            socket.reply("session.detach", fields());
            socket.list();

            ((android.widget.ListView)a.findViewById(R.id.history)).performItemClick(null, 0, 0);
            socket.reply("session.resume", snapshot("A"));
            assertEquals("https://example.org/doc\nSummarize this",
                    ((EditText)a.findViewById(R.id.draft)).getText().toString());
        }
    }

    @Test public void keepsPendingShareWhenMergedDraftExceedsMaxLength() throws Exception {
        savedLogin();
        try (var screen = open(ORIGIN)) {
            ChatActivity a = screen.get();
            var socket = new ChatSocket(a);
            socket.list();

            // Fill room A's draft to 16,000 characters and leave so it stays in sessionDrafts.
            ((android.widget.ListView)a.findViewById(R.id.history)).performItemClick(null, 0, 0);
            socket.reply("session.resume", snapshot("A"));
            String fullDraft = "x".repeat(16000);
            ((EditText)a.findViewById(R.id.draft)).setText(fullDraft);
            a.findViewById(R.id.up).performClick();
            socket.reply("session.detach", fields());
            socket.list();

            // Receive a shared text via onNewIntent, then re-open room A.
            a.onNewIntent(new Intent().putExtra("origin", ORIGIN).putExtra("shared_text", "shared snippet"));
            assertTrue(a.findViewById(R.id.share_banner).isShown());
            ((android.widget.ListView)a.findViewById(R.id.history)).performItemClick(null, 0, 0);
            socket.reply("session.resume", snapshot("A"));
            // Existing draft is preserved intact, and shared text remains pending.
            assertEquals(fullDraft, ((EditText)a.findViewById(R.id.draft)).getText().toString());
            a.findViewById(R.id.up).performClick();
            socket.reply("session.detach", fields());
            socket.list();
            assertTrue(a.findViewById(R.id.share_banner).isShown());
        }
    }

    @Test public void inboxLiveSyncSearchFiltersBadgesAndRelativeTime() throws Exception {
        savedLogin();
        try (var screen = open(ORIGIN)) {
            ChatActivity a = screen.get();
            var socket = new ChatSocket(a);
            long twoHoursAgo = (System.currentTimeMillis() / 1000L) - 7200L;
            socket.reply("session.list", fields("sessions", new JSONArray()
                    .put(fields("session_id", "A", "title", "Deploy Pipeline", "running", false,
                            "last_active_at", twoHoursAgo))
                    .put(fields("session_id", "B", "title", "Notes", "running", false,
                            "last_reply", "All done", "updated_at", System.currentTimeMillis() / 1000L))));
            socket.reply("session.list", fields("sessions", new JSONArray()));

            android.widget.ListView list = a.findViewById(R.id.history);
            assertEquals(2, list.getCount());
            android.view.View rowA = list.getAdapter().getView(0, null, list);
            assertEquals(android.view.View.GONE, rowA.findViewById(R.id.state_badge).getVisibility());
            assertEquals("2h", ((TextView)rowA.findViewById(R.id.updated_at)).getText().toString());

            // Nothing needs attention yet
            a.findViewById(R.id.filter_attention).performClick();
            assertEquals(0, list.getCount());

            // Back to All, search for "Notes"
            a.findViewById(R.id.filter_all).performClick();
            ((EditText)a.findViewById(R.id.search_chats)).setText("notes");
            assertEquals(1, list.getCount());
            assertEquals("B", ((JSONObject)list.getItemAtPosition(0)).getString("session_id"));
            a.findViewById(R.id.search_clear).performClick();
            assertEquals(2, list.getCount());

            // A waiting chat is badged from the status poll
            socket.statuses(new JSONArray().put(fields("id", "B", "status", "waiting")));
            a.findViewById(R.id.filter_attention).performClick();
            assertEquals(1, list.getCount());
            assertEquals("B", ((JSONObject)list.getItemAtPosition(0)).getString("session_id"));
            assertEquals("WAITING", ((TextView)list.getAdapter().getView(0, null, list)
                    .findViewById(R.id.state_badge)).getText().toString());
            // And the poll repeats while the list is on screen
            shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofSeconds(11));
            assertNotNull(socket.statusPoll);
        }
    }

    @Test public void inboxSessionActionsRenamePinArchiveAndDelete() throws Exception {
        savedLogin();
        try (var screen = open(ORIGIN)) {
            ChatActivity a = screen.get();
            var socket = new ChatSocket(a);
            socket.reply("session.list", fields("sessions", new JSONArray()
                    .put(fields("session_id", "A", "title", "First"))
                    .put(fields("session_id", "B", "title", "Second"))));
            socket.reply("session.list", fields("sessions", new JSONArray()));

            android.widget.ListView list = a.findViewById(R.id.history);
            // Pin B via row_more -> B moves to index 0
            list.getAdapter().getView(1, null, list).findViewById(R.id.row_more).performClick();
            var actionsDlg = org.robolectric.shadows.ShadowAlertDialog.getLatestAlertDialog();
            shadowOf(actionsDlg).clickOnItem(1); // Pin
            shadowOf(android.os.Looper.getMainLooper()).idle();
            JSONObject pinParams = socket.reply("session.mutate", fields("revision", 1));
            assertEquals("sidebar", pinParams.getString("operation"));
            assertTrue(pinParams.getJSONObject("payload").getBoolean("pinned"));
            assertEquals("B", ((JSONObject)list.getItemAtPosition(0)).getString("session_id"));

            // Pinned filter shows only B
            a.findViewById(R.id.filter_pinned).performClick();
            assertEquals(1, list.getCount());
            a.findViewById(R.id.filter_all).performClick();

            // Archive B -> session.archive removes it from visible list
            list.getAdapter().getView(0, null, list).findViewById(R.id.row_more).performClick();
            shadowOf(org.robolectric.shadows.ShadowAlertDialog.getLatestAlertDialog()).clickOnItem(2);
            shadowOf(android.os.Looper.getMainLooper()).idle();
            JSONObject archParams = socket.reply("session.mutate", fields("revision", 2));
            assertEquals("B", archParams.getString("session_id"));
            assertEquals("archive", archParams.getString("operation"));
            assertTrue(archParams.getJSONObject("payload").getBoolean("archived"));
            assertEquals(1, list.getCount());

            // Delete A -> confirm -> session.delete removes it
            list.getAdapter().getView(0, null, list).findViewById(R.id.row_more).performClick();
            shadowOf(org.robolectric.shadows.ShadowAlertDialog.getLatestAlertDialog()).clickOnItem(3);
            shadowOf(android.os.Looper.getMainLooper()).idle();
            org.robolectric.shadows.ShadowAlertDialog.getLatestAlertDialog()
                    .getButton(android.app.AlertDialog.BUTTON_POSITIVE).performClick();
            shadowOf(android.os.Looper.getMainLooper()).idle();
            JSONObject delParams = socket.reply("session.mutate", fields("revision", 3));
            assertEquals("A", delParams.getString("session_id"));
            assertEquals("delete", delParams.getString("operation"));
            assertTrue(delParams.has("expected_generation"));
            assertEquals(0, list.getCount());

        }
    }
}

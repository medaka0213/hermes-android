package io.github.medaka0213.hermes;

import android.content.Context;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.function.Consumer;
import org.json.JSONArray;
import org.json.JSONObject;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import static org.junit.Assert.*;
import static io.github.medaka0213.hermes.Gateway.fields;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34)
public class WatchFeedTest {
    private record Call(String method, JSONObject params, Consumer<JSONObject> answer) {}
    private final ArrayDeque<Call> calls = new ArrayDeque<>();
    private final ArrayList<JSONObject> events = new ArrayList<>();
    private final Room.Rpc rpc = (name, params, answer) -> calls.add(new Call(name, params, answer));
    private final Context app = org.robolectric.RuntimeEnvironment.getApplication();
    private WatchFeed feed() {
        return new WatchFeed(rpc, events::add, app.getSharedPreferences("cursors", 0));
    }
    private void answer(String name, JSONObject data) {
        Call call = calls.remove();
        assertEquals(name, call.method());
        call.answer().accept(data);
    }
    private JSONObject page(boolean running, int count) {
        return fields("sessions", new JSONArray().put(fields("session_id", "pc", "message_count", count, "running", running)));
    }
    private void idleBaseline(int count) {
        answer("session.list", page(false, count));
        assertFalse("need a silent event watermark even with prior history", calls.isEmpty());
        assertFalse(calls.element().params().has("last_sequence"));
        JSONObject old = fields("session_id", "pc", "type", "message.complete", "replay_epoch", "E",
                "seq", 4, "payload", fields("outcome", "completed"));
        answer("session.events.since", fields("replay_epoch", "E", "latest_seq", 4, "events", new JSONArray().put(old)));
        assertTrue(events.isEmpty());
        assertTrue(calls.isEmpty());
    }

    @Test public void firstProbeDeliversAFailureThatOvertakesTheListWatermark() {
        WatchFeed feed = feed();
        feed.refresh();
        answer("session.list", page(false, 6));
        JSONObject old = fields("session_id", "pc", "type", "message.complete", "replay_epoch", "E",
                "seq", 4, "payload", fields("outcome", "completed"));
        JSONObject failure = fields("session_id", "pc", "type", "message.complete", "replay_epoch", "E",
                "seq", 8, "payload", fields("outcome", "failed"));
        answer("session.events.since", fields("replay_epoch", "E", "latest_seq", 8,
                "events", new JSONArray().put(old).put(failure)));
        assertEquals(1, events.size());
        assertSame(failure, events.get(0));
    }

    private JSONObject changed(String id) {
        JSONObject row = fields("session_ids", new JSONArray().put(id));
        return fields("type", "sessions.changed", "payload", fields("changes", new JSONArray().put(row)));
    }
    private void answerNewFailure() {
        assertEquals("pc", calls.element().params().optString("session_id"));
        assertEquals("E", calls.element().params().optString("replay_epoch"));
        assertEquals(4, calls.element().params().optLong("last_sequence"));
        JSONObject failure = fields("session_id", "pc", "type", "message.complete", "replay_epoch", "E",
                "seq", 8, "payload", fields("outcome", "failed"));
        answer("session.events.since", fields("replay_epoch", "E", "latest_seq", 8, "events", new JSONArray().put(failure)));
        assertEquals(1, events.size());
        assertSame(failure, events.get(0));
    }

    @Test public void coldStartIgnoresOldRepliesAndWatchesAPcTurnWithoutFetchingHistory() {
        WatchFeed feed = feed();
        feed.refresh();
        idleBaseline(6);
        feed.refresh();
        answer("session.list", page(true, 7));
        assertEquals("pc", calls.element().params().optString("session_id"));
        assertTrue(calls.element().params().optBoolean("omit_messages"));
        JSONObject prompt = fields("kind", "clarify", "prompt_id", "which", "execution_generation", 4);
        answer("session.resume", fields("session_id", "pc", "running", true, "subscription_id", "sub",
                "prompts", new JSONArray().put(prompt)));
        assertEquals("clarify.request", events.get(0).optString("type"));
        feed.event(fields("session_id", "pc", "type", "message.complete", "payload", fields("status", "complete")));
        assertEquals("message.complete", events.get(1).optString("type"));
        answer("session.detach", fields());
        assertTrue(calls.isEmpty());
    }

    private JSONObject running(String sub, long sequence, String approval) {
        JSONArray prompts = new JSONArray();
        if (approval != null) prompts.put(fields("kind", "approval", "prompt_id", approval, "execution_generation", 7));
        return fields("session_id", "pc", "running", true, "subscription_id", sub, "prompts", prompts,
                "replay_epoch", "E", "last_sequence", sequence);
    }

    private JSONObject gap() {
        return fields("type", "session.replay_gap", "session_id", "pc", "payload", fields("replay_epoch", "E", "latest_seq", 10));
    }

    @Test public void gapReattachesAndRecoversPendingApprovalOnFreshSubscription() {
        WatchFeed feed = feed();
        feed.refresh();
        answer("session.list", page(true, 0));
        answer("session.resume", running("old", 4, null));
        feed.event(gap());
        assertFalse("overflow retired the subscription; a list refresh cannot restore it", calls.isEmpty());
        assertTrue(calls.element().params().optBoolean("omit_messages"));
        feed.event(fields("session_id", "pc", "type", "approval.request", "seq", 9, "replay_epoch", "E",
                "payload", fields("prompt_id", "retired")));
        answer("session.resume", running("new", 11, "review"));
        assertEquals(1, events.size());
        assertEquals("approval.request", events.get(0).optString("type"));
        assertEquals("review", events.get(0).optJSONObject("payload").optString("prompt_id"));

        // An old completion must not take down the replacement subscription.
        feed.event(fields("session_id", "pc", "type", "message.complete", "seq", 8, "replay_epoch", "E"));
        assertEquals(1, events.size());
        assertTrue(calls.isEmpty());
        feed.event(fields("session_id", "pc", "type", "message.complete", "seq", 12, "replay_epoch", "E"));
        assertEquals(2, events.size());
        assertEquals("new", calls.element().params().optString("subscription_id"));
        answer("session.detach", fields());
        feed.event(gap());
        assertTrue(calls.isEmpty());
    }

    @Test public void gapBeforeResumeReplyDiscardsStalePromptsAndSerializesReattachment() {
        WatchFeed feed = feed();
        feed.refresh();
        answer("session.list", page(true, 0));
        feed.event(gap());
        assertEquals("do not race two attaches for the same viewer", 1, calls.size());
        answer("session.resume", running("retired", 8, "old"));
        assertTrue(events.isEmpty());
        answer("session.resume", running("current", 13, "new"));
        assertEquals(1, events.size());
        assertEquals("new", events.get(0).optJSONObject("payload").optString("prompt_id"));
        assertTrue(calls.isEmpty());
    }

    @Test public void completionOvertakingGapSnapshotDetachesNewTokenWithoutReplayingTheFailure() {
        WatchFeed feed = feed();
        feed.refresh();
        answer("session.list", page(true, 0));
        answer("session.resume", running("old", 4, null));
        feed.event(gap());
        JSONObject failure = fields("session_id", "pc", "type", "message.complete", "seq", 12,
                "replay_epoch", "E", "payload", fields("status", "error"));
        feed.event(failure);
        answer("session.resume", running("new", 11, "obsolete"));
        assertEquals(2, events.size());
        assertEquals("obsolete", events.get(0).optJSONObject("payload").optString("prompt_id"));
        assertSame(failure, events.get(1));
        assertFalse("detach the token even when the live frame beats the RPC reply", calls.isEmpty());
        assertEquals("new", calls.element().params().optString("subscription_id"));
        answer("session.detach", fields());
        feed.refresh();
        answer("session.list", page(false, 0));
        assertEquals(12, calls.element().params().optLong("last_sequence"));
        answer("session.events.since", fields("replay_epoch", "E", "latest_seq", 12, "events", new JSONArray()));
        assertEquals(2, events.size());
        assertTrue(calls.isEmpty());
    }

    @Test public void recoversQuickCompletionDuringProcessLossWithoutReplayingOldQuestions() {
        feed().refresh();
        idleBaseline(2);
        WatchFeed restored = feed();
        restored.refresh();
        answer("session.list", page(false, 4));
        assertFalse(calls.isEmpty());
        answer("session.events.since", fields("replay_epoch", "epoch", "latest_seq", 108, "snapshot_required", true));
        assertEquals("epoch", calls.element().params().optString("replay_epoch"));
        assertTrue(calls.element().params().optInt("last_sequence") > 0);
        JSONArray eventsWindow = new JSONArray().put(fields("session_id", "pc", "type", "approval.request"))
                .put(fields("session_id", "pc", "type", "message.complete", "payload", fields("outcome", "failed")));
        answer("session.events.since", fields("events", eventsWindow));
        assertEquals(1, events.size());
        assertEquals("failed", events.get(0).optJSONObject("payload").optString("outcome"));
        restored.refresh();
        answer("session.list", page(false, 4));
        assertEquals("epoch", calls.element().params().optString("replay_epoch"));
        assertEquals(108, calls.element().params().optLong("last_sequence"));
        answer("session.events.since", fields("replay_epoch", "epoch", "latest_seq", 108, "events", new JSONArray()));
        assertEquals(1, events.size());
        assertTrue(calls.isEmpty());
    }

    @Test public void namedChangeRecoversFailureWithoutGrowingAnExistingTranscript() {
        WatchFeed feed = feed();
        feed.refresh();
        idleBaseline(6);
        feed.event(changed("other"));
        feed.refresh();
        answer("session.list", page(false, 6));
        assertTrue("unrelated changes must not poll this chat", calls.isEmpty());

        feed.event(changed("pc"));
        feed.refresh();
        answer("session.list", page(false, 6));
        answerNewFailure();

        feed.event(changed("pc"));
        feed.refresh();
        answer("session.list", page(false, 6));
        assertEquals(8, calls.element().params().optLong("last_sequence"));
        answer("session.events.since", fields("replay_epoch", "E", "latest_seq", 8, "events", new JSONArray()));
        assertEquals(1, events.size());
        assertTrue(calls.isEmpty());
    }

    @Test public void unchangedEmptyPcThreadRecoversOnlyNewFailuresEvenWithoutAChangeNotice() {
        WatchFeed feed = feed();
        feed.refresh();
        answer("session.list", page(false, 0));
        assertFalse("need an initial event watermark, not transcript history", calls.isEmpty());
        answer("session.events.since", fields("replay_epoch", "E", "latest_seq", 4, "snapshot_required", true));
        assertTrue(events.isEmpty());
        assertTrue(calls.isEmpty());

        // A PC turn failed before it wrote a row. There may be no sessions.changed at all.
        WatchFeed restored = feed();
        restored.refresh();
        answer("session.list", page(false, 0));
        answerNewFailure();

        restored.refresh();
        answer("session.list", page(false, 0));
        assertEquals(8, calls.element().params().optLong("last_sequence"));
        answer("session.events.since", fields("replay_epoch", "E", "latest_seq", 8, "events", new JSONArray()));
        assertEquals(1, events.size());
        assertTrue(calls.isEmpty());
    }

    @Test public void periodicTickFindsSilentFailureDespitePendingChangeForAnotherChat() {
        WatchFeed feed = feed();
        feed.refresh();
        idleBaseline(6);
        feed.event(changed("other"));
        feed.reconcile(); // periodic tick before the delayed change refresh
        answer("session.list", page(false, 6));
        assertFalse("the periodic tick must check pc too", calls.isEmpty());
        answerNewFailure();
        feed.refresh(); // the delayed notice remains scoped
        answer("session.list", page(false, 6));
        assertTrue(calls.isEmpty());
    }

    @Test public void queuedTickOverridesScopedWorkButLeavesFreshNoticesScoped() {
        WatchFeed feed = feed();
        feed.refresh();
        idleBaseline(6);
        feed.event(changed("other"));
        feed.refresh();
        feed.event(changed("other"));
        feed.refresh(); // queued behind the first list
        feed.reconcile(); // periodic tick
        feed.event(changed("other")); // its delayed callback has not fired yet
        assertEquals(1, calls.size());
        answer("session.list", page(false, 6));
        JSONObject both = page(false, 6);
        both.optJSONArray("sessions").put(fields("session_id", "other", "running", false, "message_count", 0));
        answer("session.list", both);
        assertEquals("a queued full reconciliation must not become scoped", 2, calls.size());
        assertEquals("pc", calls.element().params().optString("session_id"));
        assertEquals(4, calls.element().params().optLong("last_sequence"));
        answer("session.events.since", fields("replay_epoch", "E", "latest_seq", 4, "events", new JSONArray()));
        answer("session.events.since", fields("replay_epoch", "F", "latest_seq", 0, "snapshot_required", true));
        feed.refresh();
        answer("session.list", both);
        assertEquals("other", calls.element().params().optString("session_id"));
        assertEquals("F", calls.element().params().optString("replay_epoch"));
        answer("session.events.since", fields("replay_epoch", "F", "latest_seq", 0, "events", new JSONArray()));
        assertTrue(calls.isEmpty());
        assertTrue(events.isEmpty());
    }

    @Test public void noticesDuringAnIdleProbeGetOneFollowUpFromItsWatermark() {
        WatchFeed feed = feed();
        feed.reconcile();
        answer("session.list", page(false, 6));
        Call baseline = calls.remove();
        assertEquals("session.events.since", baseline.method());
        for (int i = 0; i < 2; i++) {
            feed.event(changed("pc"));
            feed.refresh();
            answer("session.list", page(false, 6));
            assertTrue("probes for one chat must not race", calls.isEmpty());
        }
        baseline.answer().accept(fields("replay_epoch", "E", "latest_seq", 4, "snapshot_required", true));
        assertFalse("the baseline predates the notices", calls.isEmpty());
        answerNewFailure();
        assertTrue(calls.isEmpty());
    }

    @Test public void lateEmptyChatProbeCannotRewindALiveCompletion() {
        WatchFeed feed = feed();
        feed.refresh();
        answer("session.list", page(false, 0));
        Call probe = calls.remove();
        assertEquals("session.events.since", probe.method());
        feed.refresh();
        answer("session.list", page(true, 0));
        answer("session.resume", running("live", 4, null));
        feed.event(fields("session_id", "pc", "type", "message.complete", "seq", 5, "replay_epoch", "E",
                "payload", fields("status", "error")));
        answer("session.detach", fields());
        probe.answer().accept(fields("replay_epoch", "E", "latest_seq", 0, "snapshot_required", true));
        feed.refresh();
        answer("session.list", page(false, 0));
        assertEquals(5, calls.element().params().optLong("last_sequence", -1));
        answer("session.events.since", fields("replay_epoch", "E", "latest_seq", 5, "events", new JSONArray()));
        assertEquals(1, events.size());
    }

    @Test public void scopedChangesSkipUnrelatedEmptyChatsButFullAndLegacyChangesCheckThem() {
        WatchFeed feed = feed();
        feed.refresh();
        answer("session.list", page(false, 0));
        answer("session.events.since", fields("replay_epoch", "E", "latest_seq", 0, "snapshot_required", true));
        JSONObject other = fields("session_ids", new JSONArray().put("other"));
        feed.event(fields("type", "sessions.changed", "payload", fields("changes", new JSONArray().put(other))));
        feed.refresh();
        answer("session.list", page(false, 0));
        assertTrue("unrelated change should not poll pc", calls.isEmpty());

        JSONObject pc = fields("session_ids", new JSONArray().put("pc"));
        for (JSONObject payload : new JSONObject[] { fields("changes", new JSONArray().put(other).put(pc)),
                fields("changes", new JSONArray().put(other).put(fields("full_refresh", true))),
                fields("full_refresh", true), fields() }) {
            feed.event(fields("type", "sessions.changed", "payload", payload));
            feed.refresh();
            answer("session.list", page(false, 0));
            assertEquals("pc", calls.element().params().optString("session_id"));
            assertEquals("E", calls.element().params().optString("replay_epoch"));
            assertEquals(0, calls.element().params().optLong("last_sequence", -1));
            answer("session.events.since", fields("replay_epoch", "E", "latest_seq", 0, "events", new JSONArray()));
            assertTrue(calls.isEmpty());
        }
        assertTrue(events.isEmpty());
    }

    @Test public void eventForNewEmptyPcThreadCanBeAFailedTurnWithoutHistoryRows() {
        WatchFeed feed = feed();
        feed.refresh();
        answer("session.list", fields("sessions", new JSONArray()));
        feed.refresh();
        answer("session.list", page(false, 0));
        assertFalse(calls.isEmpty());
        answer("session.events.since", fields("replay_epoch", "epoch", "latest_seq", 4));
        answer("session.events.since", fields("events", new JSONArray().put(fields("session_id", "pc",
                "type", "message.complete", "payload", fields("status", "error")))));
        assertEquals(1, events.size());
    }

    @Test public void capturesSessionTitlesAndAccumulatesStreamedReplyForCompletionPreview() {
        WatchFeed feed = feed();
        var titles = new java.util.HashMap<String, String>();
        feed.onTitle = titles::put;
        feed.refresh();
        answer("session.list", fields("sessions", new JSONArray().put(
                fields("session_id", "pc", "title", "Nightly Build", "last_reply", "Stale old reply",
                        "message_count", 2, "running", true))));
        assertEquals("Nightly Build", titles.get("pc"));
        // Early deltas arriving before session.resume reply: seq 10 is covered, seq 11 is newer.
        feed.event(fields("session_id", "pc", "type", "message.delta", "seq", 10, "replay_epoch", "E",
                "payload", fields("text", "Old ")));
        feed.event(fields("session_id", "pc", "type", "message.delta", "seq", 11, "replay_epoch", "E",
                "payload", fields("text", "Fresh ")));
        answer("session.resume", running("s1", 10, null));
        feed.event(fields("type", "session.info", "session_id", "pc", "payload", fields("title", "Renamed Room")));
        assertEquals("Renamed Room", titles.get("pc"));
        feed.event(fields("session_id", "pc", "type", "message.delta", "seq", 12, "replay_epoch", "E",
                "payload", fields("text", "answer!")));
        feed.event(fields("session_id", "pc", "type", "message.complete", "seq", 13, "replay_epoch", "E",
                "payload", fields("status", "complete")));
        answer("session.detach", fields());
        JSONObject completed = events.get(events.size() - 1);
        assertEquals("message.complete", completed.optString("type"));
        assertEquals("Fresh answer!", completed.optJSONObject("payload").optString("text"));
    }

    @Test public void coveredEarlyDeltaAtLimitDoesNotStarveUncoveredEarlyDelta() {
        WatchFeed feed = feed();
        feed.refresh();
        answer("session.list", page(true, 2));
        // Covered seq 10 fills 600 chars; uncovered seq 11 must still be retained until resume filters covered frames.
        feed.event(fields("session_id", "pc", "type", "message.delta", "seq", 10, "replay_epoch", "E",
                "payload", fields("text", "a".repeat(600))));
        feed.event(fields("session_id", "pc", "type", "message.delta", "seq", 11, "replay_epoch", "E",
                "payload", fields("text", "Fresh ")));
        answer("session.resume", running("s1", 10, null));
        feed.event(fields("session_id", "pc", "type", "message.delta", "seq", 12, "replay_epoch", "E",
                "payload", fields("text", "answer!")));
        feed.event(fields("session_id", "pc", "type", "message.complete", "seq", 13, "replay_epoch", "E",
                "payload", fields("status", "complete")));
        answer("session.detach", fields());
        JSONObject completed = events.get(events.size() - 1);
        assertEquals("message.complete", completed.optString("type"));
        assertEquals("Fresh answer!", completed.optJSONObject("payload").optString("text"));
    }

    @Test public void listPreviewFallbackDoesNotOverwriteKnownSessionTitle() {
        WatchFeed feed = feed();
        var titles = new java.util.HashMap<String, String>();
        feed.onTitle = titles::put;
        feed.onFallbackTitle = titles::putIfAbsent;
        feed.refresh();
        answer("session.list", fields("sessions", new JSONArray().put(
                fields("session_id", "pc", "title", "Real Room Title", "message_count", 1, "running", false))));
        answer("session.events.since", fields("replay_epoch", "E", "latest_seq", 1, "events", new JSONArray()));
        assertEquals("Real Room Title", titles.get("pc"));

        feed.refresh();
        answer("session.list", fields("sessions", new JSONArray().put(
                fields("session_id", "pc", "title", "", "preview", "First line snippet", "message_count", 1, "running", false))));
        assertEquals("Real Room Title", titles.get("pc"));
    }

    @Test public void resumeSnapshotDoesNotRevertNewerEarlySessionInfoTitle() throws Exception {
        WatchFeed feed = feed();
        var titles = new java.util.HashMap<String, String>();
        feed.onTitle = titles::put;
        feed.refresh();
        answer("session.list", page(true, 1));
        // Stale covered seq 10 and newer uncovered seq 11 arrive before session.resume replies.
        feed.event(fields("type", "session.info", "session_id", "pc", "seq", 10, "replay_epoch", "E",
                "payload", fields("title", "Old Covered Title")));
        feed.event(fields("type", "session.info", "session_id", "pc", "seq", 11, "replay_epoch", "E",
                "payload", fields("title", "Newest Live Title")));
        answer("session.resume", running("s1", 10, null).put("title", "Snapshot Title"));
        assertEquals("Newest Live Title", titles.get("pc"));
        // Unsubscribed session title updates still apply directly.
        feed.event(fields("type", "session.info", "session_id", "other", "payload", fields("title", "Other Room")));
        assertEquals("Other Room", titles.get("other"));
    }
}

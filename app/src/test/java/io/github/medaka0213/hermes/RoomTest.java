package io.github.medaka0213.hermes;

import android.widget.EditText;
import android.widget.ListView;
import android.widget.TextView;
import java.util.ArrayList;
import java.util.List;
import java.util.function.Consumer;
import org.json.JSONArray;
import org.json.JSONObject;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import static io.github.medaka0213.hermes.Gateway.fields;
import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, qualifiers = "ja-rJP-w360dp-h760dp-port")
public class RoomTest {
    private record Request(String method, JSONObject params, Consumer<JSONObject> done) {}
    private final List<Request> calls = new ArrayList<>();
    private final Room.Rpc recorder = (method, params, done) -> calls.add(new Request(method, params, done));
    @Test public void showsOnlyLocalAssistantAttachmentsOnDemand() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            JSONObject snap = snapshot();
            JSONArray rows = snap.getJSONArray("display_messages");
            rows.put(fields("role", "user", "text", "MEDIA:/some/image.png"));
            rows.put(fields("role", "assistant", "text", "MEDIA:https://example.org/image.png"));
            rows.put(fields("role", "assistant", "text", "Here it is\nMEDIA:/images/sun.png"));
            new Room(a, recorder, () -> {}, snap, "Chat");
            ListView messages = a.findViewById(R.id.messages);
            assertTrue(calls.isEmpty());
            assertEquals(5, messages.getCount());
            android.view.View mediaRow = messages.getAdapter().getView(4, null, messages);
            assertNotNull(mediaRow.findViewById(R.id.media_preview));
            assertTrue(mediaRow.findViewById(R.id.media_action) instanceof android.widget.Button);
        }
    }

    @Test public void draftSurvivesChangedAndSettledClarificationsWithoutReusingAnswers() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            Room room = new Room(a, recorder, () -> {}, snapshot().put("running", true), "Chat");
            EditText draft = a.findViewById(R.id.draft);
            assertTrue(draft.isEnabled());
            // While running with an empty draft, the primary button morphs into Stop.
            assertTrue(a.findViewById(R.id.send).isEnabled());
            assertEquals(a.getString(R.string.stop_symbol), ((TextView)a.findViewById(R.id.send)).getText().toString());
            String message = "Later,\ncheck this too.";
            draft.setText(message);

            JSONObject question = fields("kind", "clarify", "prompt_id", "Q", "execution_generation", 5, "question", "Colour?");
            JSONObject asking = snapshot().put("running", true).put("prompts", new JSONArray().put(question));
            room.event(fields("type", "clarify.request", "session_id", "A"));
            calls.get(0).done().accept(asking);
            assertEquals(0, draft.length());
            draft.setText("Blue");
            a.findViewById(R.id.refresh).performClick();
            calls.get(1).done().accept(asking);
            assertEquals("Blue", draft.getText().toString());

            question.put("execution_generation", 6).put("question", "Size?");
            room.event(fields("type", "clarify.request", "session_id", "A"));
            calls.get(2).done().accept(asking);
            assertEquals(0, draft.length());
            draft.setText("Small");
            room.event(fields("type", "clarify.settled", "session_id", "A"));
            calls.get(3).done().accept(snapshot());
            assertEquals(message, draft.getText().toString());
            for (Request request : calls) assertEquals("session.resume", request.method());

            a.findViewById(R.id.send).performClick();
            assertEquals("prompt.submit", calls.get(4).method());
            assertEquals(message, calls.get(4).params().getString("text"));
        }
    }

    @Test public void anAnswerIsBoundToTheQuestionEvenIfPcAnswersFirst() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            JSONObject snap = snapshot();
            snap.getJSONArray("prompts").put(fields("kind", "clarify", "prompt_id", "Q", "execution_generation", 5,
                    "question", "Which colour?", "choices", new JSONArray().put("Blue")));
            Room room = new Room(a, recorder, () -> {}, snap, "Chat");
            ((EditText)a.findViewById(R.id.draft)).setText("Blue");
            a.findViewById(R.id.send).performClick();
            assertEquals("clarify.respond", calls.get(0).method());
            assertEquals(5, calls.get(0).params().getInt("execution_generation"));
            assertEquals("Q", calls.get(0).params().getString("prompt_id"));
            calls.get(0).done().accept(fields("status", "already_resolved"));
            assertEquals("session.resume", calls.get(1).method());
            calls.get(1).done().accept(snapshot());
            assertEquals(0, ((EditText)a.findViewById(R.id.draft)).length());
            a.findViewById(R.id.send).performClick();
            assertEquals(2, calls.size());
            assertTrue(room.leave());
            assertEquals("session.detach", calls.get(2).method());
        }
    }

    private JSONObject snapshot() {
        return fields("session_id", "A", "subscription_id", "one", "prompts", new JSONArray(), "running", false,
                "display_messages", new JSONArray().put(fields("role", "tool", "text", "internal"))
                .put(fields("role", "user", "text", "First")));
    }

    @Test public void sendsTextOnceEvenIfTappedTwiceAndDoesNotReplayAfterDisconnect() {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            Room room = new Room(a, recorder, () -> {}, snapshot(), "test");
            EditText draft = a.findViewById(R.id.draft);
            draft.setText("続きです。\nもう一行。");
            assertTrue(calls.isEmpty());
            a.findViewById(R.id.send).performClick();
            a.findViewById(R.id.send).performClick();
            assertEquals(1, calls.size());
            var sent = calls.get(0);
            assertEquals("prompt.submit", sent.method());
            assertEquals("A", sent.params().optString("session_id"));
            assertEquals(draft.getText().toString(), sent.params().optString("text"));
            assertFalse(sent.params().has("attachments")); // Empty arrays are invalid on this gateway.
            assertFalse(sent.params().optString("input_id").isEmpty());
            room.offline(R.string.offline);
            assertFalse(a.findViewById(R.id.send).isEnabled());
            room.reconnected();
            assertEquals("session.resume", calls.get(1).method());
            calls.get(1).done().accept(snapshot());
            assertEquals(2, calls.size());
            assertEquals(a.getString(R.string.unknown_result), ((TextView)a.findViewById(R.id.status)).getText().toString());
        }
    }

    @Test public void usesOnlyCurrentEventsAndShowsProviderErrorEvenWhenNoRowWasSaved() {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            Room room = new Room(a, recorder, () -> {}, snapshot(), "test");
            ListView messages = a.findViewById(R.id.messages);
            assertEquals(1, messages.getCount());
            room.event(fields("type", "message.delta", "session_id", "B", "payload", fields("text", "not here")));
            assertEquals(1, messages.getCount());
            room.event(fields("type", "message.delta", "session_id", "A", "payload", fields("text", "hello")));
            assertEquals(2, messages.getCount());
            room.event(fields("type", "message.complete", "session_id", "A", "payload", fields("status", "error", "outcome", "failed")));
            calls.get(0).done().accept(snapshot());
            assertEquals(a.getString(R.string.turn_failed), ((TextView)a.findViewById(R.id.status)).getText().toString());
        }
    }

    private JSONObject delta(int seq, String part) {
        return fields("type", "message.delta", "session_id", "A", "seq", seq, "replay_epoch", "epoch",
                "payload", fields("text", part));
    }

    private String body(ListView messages, int index) {
        var row = messages.getAdapter().getView(index, null, messages);
        return ((TextView)row.findViewById(R.id.content)).getText().toString();
    }

    @Test public void partialReplyStaysVisibleUntilHistoryReplacesItWithOnlyNewerDeltas() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            var a = screen.get();
            var snap = snapshot().put("running", true).put("replay_epoch", "epoch").put("last_sequence", 1);
            Room room = new Room(a, recorder, () -> {}, snap, "Chat");
            ListView messages = a.findViewById(R.id.messages);
            room.event(delta(2, "Partial"));
            room.reload();
            room.event(delta(3, " answer."));
            room.event(delta(4, " More"));
            calls.get(0).done().accept(snap.put("messages_omitted", true).put("last_sequence", 3));
            room.event(delta(4, " More"));
            room.event(delta(5, " text."));
            assertEquals("Partial answer. More text.", body(messages, 1));
            calls.get(1).done().accept(fields("session_id", "A", "rows", new JSONArray()
                    .put(fields("role", "assistant", "text", "Partial answer."))));
            room.event(delta(5, " text."));
            assertEquals(2, messages.getCount());
            assertEquals("Partial answer.", body(messages, 0));
            assertEquals(" More text.", body(messages, 1));
        }
    }

    @Test public void pcStartDuringHistoryInvalidatesTheIdleSnapshotOnlyOnce() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            var a = screen.get();
            var active = snapshot().put("running", true).put("replay_epoch", "epoch").put("last_sequence", 1);
            Room room = new Room(a, recorder, () -> {}, active, "Chat");
            room.event(fields("type", "message.complete", "session_id", "A", "replay_epoch", "epoch", "seq", 2));
            assertEquals("session.resume", calls.get(0).method());
            var idle = snapshot().put("messages_omitted", true).put("replay_epoch", "epoch").put("last_sequence", 2);
            calls.get(0).done().accept(idle);
            assertEquals("session.transcript", calls.get(1).method());
            var start = fields("type", "message.start", "session_id", "A", "replay_epoch", "epoch", "seq", 3);
            room.event(start);
            var page = fields("session_id", "A", "rows", new JSONArray());
            calls.get(1).done().accept(page);
            assertFalse(a.findViewById(R.id.send).isEnabled());
            assertEquals("session.resume", calls.get(2).method());
            calls.get(2).done().accept(active.put("messages_omitted", true).put("last_sequence", 3));
            room.event(start); // Covered by the replacement snapshot; don't restart the read.
            assertEquals("session.transcript", calls.get(3).method());
            calls.get(3).done().accept(page);
            assertEquals(4, calls.size());
            assertTrue(room.attached());
            assertTrue(a.findViewById(R.id.send).isEnabled());
            assertEquals(a.getString(R.string.stop_symbol), ((TextView)a.findViewById(R.id.send)).getText().toString());
            assertEquals(a.getString(R.string.active), ((TextView)a.findViewById(R.id.status)).getText().toString());
        }
    }

    private JSONObject toolOnly(String next) {
        return fields("session_id", "A", "rows", new JSONArray().put(fields("role", "tool", "text", "result")),
                "next_cursor", next);
    }

    private JSONObject answer(String next) {
        return fields("session_id", "A", "rows", new JSONArray().put(fields("role", "assistant", "text", "Answer")),
                "next_cursor", next);
    }

    private void assertPage(int index, String cursor) {
        var request = calls.get(index);
        assertEquals("session.transcript", request.method());
        assertEquals("A", request.params().optString("session_id"));
        assertEquals("latest", request.params().optString("order"));
        assertEquals(8, request.params().optInt("limit"));
        assertEquals(cursor, request.params().optString("cursor"));
    }

    @Test public void toolOnlyHeadReadsTwoMoreEightRowPagesThenStopsAtTheOlderButton() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            Room room = new Room(a, recorder, () -> {}, snapshot().put("messages_omitted", true), "Chat");
            assertEquals(1, calls.size());
            assertPage(0, "");
            assertFalse(calls.get(0).params().has("cursor"));
            calls.get(0).done().accept(toolOnly("c1"));
            assertEquals(2, calls.size());
            assertPage(1, "c1");
            calls.get(1).done().accept(toolOnly("c2"));
            assertEquals(3, calls.size());
            assertPage(2, "c2");
            calls.get(2).done().accept(toolOnly("c3"));
            assertEquals("The third tool-only page must not be skipped", 3, calls.size());
            assertTrue(room.attached());
            assertEquals(0, ((ListView)a.findViewById(R.id.messages)).getCount());
            assertTrue(a.findViewById(R.id.older).isShown());
            assertTrue(a.findViewById(R.id.older).isEnabled());
            assertTrue(a.findViewById(R.id.send).isEnabled());
            assertEquals(a.getString(R.string.no_recent), ((TextView)a.findViewById(R.id.status)).getText().toString());
            a.findViewById(R.id.older).performClick();
            assertEquals(4, calls.size());
            assertPage(3, "c3");
            for (int k = 3; k < 12; k++) {
                calls.get(k).done().accept(toolOnly("c" + (k + 1)));
            }
            assertEquals(12, calls.size());
            assertEquals(a.getString(R.string.tool_only_range), ((TextView)a.findViewById(R.id.status)).getText().toString());
        }
    }

    @Test public void aRepeatedCursorEndsTheAutomaticReadsAndHidesTheOlderButton() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            new Room(a, recorder, () -> {}, snapshot().put("messages_omitted", true), "Chat");
            calls.get(0).done().accept(toolOnly("c1"));
            assertPage(1, "c1");
            calls.get(1).done().accept(toolOnly("c1"));
            assertEquals(2, calls.size());
            assertFalse(a.findViewById(R.id.older).isShown());
            assertTrue(a.findViewById(R.id.send).isEnabled());
        }
    }

    @Test public void offlineWhileSkippingToolPagesAbandonsTheLateReply() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            Room room = new Room(a, recorder, () -> {}, snapshot().put("messages_omitted", true), "Chat");
            calls.get(0).done().accept(toolOnly("c1"));
            room.offline(R.string.offline);
            calls.get(1).done().accept(answer("c2"));
            assertEquals(2, calls.size());
            assertEquals(0, ((ListView)a.findViewById(R.id.messages)).getCount());
            assertFalse(a.findViewById(R.id.send).isEnabled());
        }
    }

    @Test public void leavingWhileSkippingToolPagesAbandonsTheLateReply() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            Room room = new Room(a, recorder, () -> {}, snapshot().put("messages_omitted", true), "Chat");
            calls.get(0).done().accept(toolOnly("c1"));
            assertTrue(room.leave());
            assertEquals("session.detach", calls.get(2).method());
            calls.get(1).done().accept(toolOnly("c2"));
            assertEquals(3, calls.size());
        }
    }

    @Test public void aNewSnapshotWhileAnOlderPageLoadsMakesTheLateReplyStale() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            Room room = new Room(a, recorder, () -> {}, snapshot().put("messages_omitted", true), "Chat");
            calls.get(0).done().accept(answer("c1"));
            a.findViewById(R.id.older).performClick();
            assertPage(1, "c1");
            room.event(fields("type", "message.complete", "session_id", "A", "payload", fields("status", "complete")));
            assertEquals("session.resume", calls.get(2).method());
            calls.get(1).done().accept(toolOnly("c2"));
            assertEquals(3, calls.size());
            assertEquals(1, ((ListView)a.findViewById(R.id.messages)).getCount());
        }
    }

    private JSONObject approvalSnapshot() throws Exception {
        JSONObject approval = fields("kind", "approval", "prompt_id", "P", "execution_generation", 12,
                "choices", new JSONArray().put("once").put("deny").put("always"), "command", "check the report");
        return snapshot().put("prompts", new JSONArray().put(approval)).put("running", true)
                .put("info", fields("cwd", "/workspace"));
    }

    @Test public void deniesThePendingRequestOnlyAfterReview() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            new Room(a, recorder, () -> {}, approvalSnapshot(), "test");
            a.findViewById(R.id.review).performClick();
            assertTrue(calls.isEmpty());
            var dialog = org.robolectric.shadows.ShadowAlertDialog.getLatestAlertDialog();
            dialog.getButton(android.app.AlertDialog.BUTTON_NEGATIVE).performClick();
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
            assertEquals(1, calls.size());
            assertEquals("approval.respond", calls.get(0).method());
            assertEquals("deny", calls.get(0).params().getString("choice"));
            assertEquals("P", calls.get(0).params().getString("prompt_id"));
        }
    }

    @Test public void approvalWithAnUnrenderedEditCannotBeApprovedFromMobile() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            var data = approvalSnapshot();
            data.getJSONArray("prompts").getJSONObject(0).put("edit", fields("path", "report.txt"));
            new Room(a, recorder, () -> {}, data, "test");
            assertFalse(a.findViewById(R.id.review).isShown());
            assertFalse(a.findViewById(R.id.send).isEnabled());
            assertTrue("Compact stop stays available while waiting on approval", a.findViewById(R.id.stop_compact).isShown());
            assertTrue(a.findViewById(R.id.stop_compact).isEnabled());
            assertTrue(calls.isEmpty());
        }
    }

    @Test public void pcSettlementClosesReviewAndInvalidatesTheOldAction() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            Room room = new Room(a, recorder, () -> {}, approvalSnapshot(), "test");
            a.findViewById(R.id.review).performClick();
            var dialog = org.robolectric.shadows.ShadowAlertDialog.getLatestAlertDialog();
            var allow = dialog.getButton(android.app.AlertDialog.BUTTON_POSITIVE);
            assertTrue(dialog.isShowing());
            room.event(fields("type", "approval.settled", "session_id", "A", "payload", fields("prompt_id", "P")));
            assertFalse(dialog.isShowing());
            assertEquals("session.resume", calls.get(0).method());
            calls.get(0).done().accept(snapshot());
            allow.performClick();
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
            assertEquals(1, calls.size());
            assertFalse(a.findViewById(R.id.review).isShown());
        }
    }

    @Test public void approvalRequiresReviewAndUsesTheOriginalQuestionExactlyOnce() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            Room room = new Room(a, recorder, () -> {}, approvalSnapshot(), "test");
            assertFalse(a.findViewById(R.id.send).isEnabled());
            var review = a.findViewById(R.id.review);
            assertTrue(review.isShown());
            review.performClick();
            assertTrue(calls.isEmpty());
            var dialog = org.robolectric.shadows.ShadowAlertDialog.getLatestAlertDialog();
            var allow = dialog.getButton(android.app.AlertDialog.BUTTON_POSITIVE);
            assertEquals("今回のみ許可", allow.getText().toString());
            allow.performClick();
            allow.performClick();
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
            assertEquals(1, calls.size());
            assertEquals("approval.respond", calls.get(0).method());
            JSONObject params = calls.get(0).params();
            assertEquals("P", params.getString("prompt_id"));
            assertEquals(12, params.getInt("execution_generation"));
            assertEquals("once", params.getString("choice"));
            assertEquals("A", params.getString("session_id"));
            calls.get(0).done().accept(fields("status", "resolved"));
            assertEquals("session.resume", calls.get(1).method());
            calls.get(1).done().accept(snapshot());
            assertFalse(review.isShown());
        }
    }

    @Test public void modelAndEffortControlsUpdateAndCallConfigSet() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            JSONObject snap = snapshot().put("info", fields("model", "anthropic/claude-sonnet-4-6",
                    "reasoning_effort", "medium", "cwd", "/work/alpha", "branch", "main"));
            Room room = new Room(a, recorder, () -> {}, snap, "Chat");
            assertEquals("claude-sonnet-4-6", ((TextView)a.findViewById(R.id.model_btn)).getText().toString());
            assertEquals("EFFORT:medium", ((TextView)a.findViewById(R.id.effort_btn)).getText().toString());
            assertEquals("alpha@main", ((TextView)a.findViewById(R.id.cwd_btn)).getText().toString());

            a.findViewById(R.id.model_btn).performClick();
            assertEquals("model.options", calls.get(0).method());
            calls.get(0).done().accept(fields("model", "anthropic/claude-sonnet-4-6",
                    "providers", new JSONArray().put(fields("slug", "anthropic", "name", "Anthropic",
                            "authenticated", true, "models", new JSONArray().put("claude-opus-4-6")))));
            var dlg = org.robolectric.shadows.ShadowAlertDialog.getLatestAlertDialog();
            org.robolectric.Shadows.shadowOf(dlg).clickOnItem(0);
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
            assertEquals("config.set", calls.get(1).method());
            assertEquals("model", calls.get(1).params().getString("key"));
            assertEquals("claude-opus-4-6", calls.get(1).params().getString("value"));
            calls.get(1).done().accept(fields("key", "model", "value", "claude-opus-4-6"));
            assertEquals("claude-opus-4-6", ((TextView)a.findViewById(R.id.model_btn)).getText().toString());

            a.findViewById(R.id.effort_btn).performClick();
            var effortDlg = org.robolectric.shadows.ShadowAlertDialog.getLatestAlertDialog();
            org.robolectric.Shadows.shadowOf(effortDlg).clickOnItem(4); // high
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
            assertEquals("config.set", calls.get(2).method());
            assertEquals("reasoning", calls.get(2).params().getString("key"));
            assertEquals("high", calls.get(2).params().getString("value"));
            calls.get(2).done().accept(fields("key", "reasoning", "value", "high"));
            assertEquals("EFFORT:high", ((TextView)a.findViewById(R.id.effort_btn)).getText().toString());

            room.event(fields("type", "session.info", "session_id", "A",
                    "payload", fields("model", "gpt-5.4", "cwd", "/work/beta", "branch", "dev")));
            assertEquals("gpt-5.4", ((TextView)a.findViewById(R.id.model_btn)).getText().toString());
            assertEquals("beta@dev", ((TextView)a.findViewById(R.id.cwd_btn)).getText().toString());
        }
    }

    @Test public void stopButtonCallsSessionInterruptWhileRunning() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            new Room(a, recorder, () -> {}, snapshot().put("running", true), "Chat");
            TextView send = a.findViewById(R.id.send);
            assertTrue(send.isShown());
            assertTrue(send.isEnabled());
            assertEquals(a.getString(R.string.stop_symbol), send.getText().toString());
            send.performClick();
            assertEquals("session.interrupt", calls.get(0).method());
            assertEquals("A", calls.get(0).params().getString("session_id"));
            assertFalse(send.isEnabled());
            assertEquals(a.getString(R.string.stopping), send.getText().toString());
            assertEquals(a.getString(R.string.tel_stopping), ((TextView)a.findViewById(R.id.task_state)).getText().toString());
            calls.get(0).done().accept(fields("status", "interrupted", "interrupted", true));
            assertEquals("session.resume", calls.get(1).method());
            calls.get(1).done().accept(snapshot().put("running", false));
            assertEquals(a.getString(R.string.send), send.getText().toString());
            assertTrue(send.isEnabled());
        }
    }

    @Test public void busyComposerSupportsSteerQueueCompactStopAndControlsToggle() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            JSONObject snap = snapshot().put("running", true).put("execution_generation", 7)
                    .put("info", fields("model", "anthropic/claude-sonnet-4-6", "reasoning_effort", "high", "cwd", "/work/app"));
            Room room = new Room(a, recorder, () -> {}, snap, "Chat");
            EditText draft = a.findViewById(R.id.draft);
            TextView send = a.findViewById(R.id.send);
            android.view.View queueBtn = a.findViewById(R.id.queue_btn);
            android.view.View stopCompact = a.findViewById(R.id.stop_compact);
            assertEquals(a.getString(R.string.stop_symbol), send.getText().toString());
            assertFalse(queueBtn.isShown());
            assertFalse(stopCompact.isShown());

            // Typing while running switches primary button to Steer and reveals Queue + Compact Stop
            draft.setText("Focus on tests first");
            assertEquals(a.getString(R.string.steer), send.getText().toString());
            assertTrue(send.isEnabled());
            assertTrue(queueBtn.isShown());
            assertTrue(stopCompact.isShown());

            send.performClick();
            assertEquals("session.steer", calls.get(0).method());
            assertEquals("A", calls.get(0).params().getString("session_id"));
            assertEquals(7, calls.get(0).params().getInt("execution_generation"));
            assertEquals("Focus on tests first", calls.get(0).params().getString("text"));
            assertFalse("Cannot leave while steer is in flight", room.leave());
            calls.get(0).done().accept(fields("status", "queued", "text", "Focus on tests first"));
            assertEquals("", draft.getText().toString());
            assertEquals(a.getString(R.string.stop_symbol), send.getText().toString());

            // Typing again and tapping Queue submits queued prompt and updates queue banner
            draft.setText("Then update README");
            queueBtn.performClick();
            assertEquals("prompt.submit", calls.get(1).method());
            assertTrue(calls.get(1).params().optBoolean("queued"));
            calls.get(1).done().accept(fields("admission_id", "q1", "status", "queued"));
            assertTrue(a.findViewById(R.id.queue_banner).isShown());
            assertTrue(((TextView)a.findViewById(R.id.queue_banner)).getText().toString().contains("1"));

            // Compact controls toggle opens and closes the collapsible strip
            assertFalse(a.findViewById(R.id.controls_strip).isShown());
            a.findViewById(R.id.controls_toggle).performClick();
            assertTrue(a.findViewById(R.id.controls_strip).isShown());
            a.findViewById(R.id.controls_toggle).performClick();
            assertFalse(a.findViewById(R.id.controls_strip).isShown());
        }
    }

    @Test public void imageAttachAndDetachManageQueueAndAllowImageOnlySubmit() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            Room room = new Room(a, recorder, () -> {}, snapshot(), "Chat");
            room.attachImage("shot.png", "ZmFrZQ==");
            assertEquals("image.attach_bytes", calls.get(0).method());
            assertEquals("shot.png", calls.get(0).params().getString("filename"));
            calls.get(0).done().accept(fields("attached", true, "path", "/tmp/shot.png", "name", "shot.png"));
            android.widget.LinearLayout list = a.findViewById(R.id.attachments_list);
            assertEquals(1, list.getChildCount());
            assertTrue(a.findViewById(R.id.attachments_bar).isShown());

            // Image-only send (empty text draft) is allowed when an image is queued
            a.findViewById(R.id.send).performClick();
            assertEquals("prompt.submit", calls.get(1).method());
            calls.get(1).done().accept(fields("admission_id", "adm-1", "status", "started"));
            assertEquals(0, list.getChildCount());
            assertFalse(a.findViewById(R.id.attachments_bar).isShown());

            // Detaching a queued image invokes image.detach
            calls.get(1).done();
            new Room(a, recorder, () -> {}, snapshot(), "Chat").attachImage("b.png", "ZmFrZQ==");
            calls.get(2).done().accept(fields("attached", true, "path", "/tmp/b.png", "name", "b.png"));
            android.widget.LinearLayout list2 = a.findViewById(R.id.attachments_list);
            list2.getChildAt(0).performClick();
            assertEquals("image.detach", calls.get(3).method());
            assertEquals("/tmp/b.png", calls.get(3).params().getString("path"));
            calls.get(3).done().accept(fields("detached", true));
            assertEquals(0, list2.getChildCount());
        }
    }

    @Test public void extractsStructuredContentArrayTextBlocks() throws Exception {
        JSONObject row = fields("role", "user", "content", new JSONArray()
                .put(fields("type", "text", "text", "Check this chart"))
                .put(fields("type", "image_url", "image_url", fields("url", "data:image/png;base64,AAAA")))
                .put(fields("type", "text", "text", "Increase font size")));
        assertEquals("Check this chart\nIncrease font size", Room.extractBody(row));
    }

    @Test public void inflightRateLimitErrorSurfaceRendersCardWithResetTimeAndActions() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            long resetSec = (System.currentTimeMillis() + 3600_000L) / 1000L;
            String expectedTime = Room.formatResetTime(resetSec * 1000L);
            JSONObject surface = fields("layer", "provider", "code", "rate_limit",
                    "provider", "anthropic", "model", "claude-sonnet-4-6", "resets_at", resetSec);
            JSONObject inflight = fields("status", "failed", "recoverable", true,
                    "error", "You've hit Anthropic's rate limit.", "error_surface", surface);
            JSONObject snap = snapshot().put("inflight", inflight);
            new Room(a, recorder, () -> {}, snap, "Chat");

            assertTrue(a.findViewById(R.id.error_card).isShown());
            String title = ((TextView)a.findViewById(R.id.error_title)).getText().toString();
            String body = ((TextView)a.findViewById(R.id.error_body)).getText().toString();
            assertTrue("Expected Anthropic in title: " + title, title.contains("Anthropic"));
            assertTrue("Expected formatted reset time in body: " + body, body.contains(expectedTime));
            assertTrue(a.findViewById(R.id.error_switch_model).isShown());
            assertTrue(a.findViewById(R.id.error_details).isShown());
            assertEquals(a.getString(R.string.tel_failed), ((TextView)a.findViewById(R.id.task_state)).getText().toString());

            // Tapping Details opens error details dialog
            a.findViewById(R.id.error_details).performClick();
            var detailsDlg = org.robolectric.shadows.ShadowAlertDialog.getLatestAlertDialog();
            assertTrue(detailsDlg.isShowing());

            // Tapping Switch model queries model.options
            a.findViewById(R.id.error_switch_model).performClick();
            assertEquals("model.options", calls.get(0).method());
            calls.get(0).done().accept(null);

            // Tapping Dismiss hides error card
            a.findViewById(R.id.error_dismiss).performClick();
            assertFalse(a.findViewById(R.id.error_card).isShown());
            assertEquals(a.getString(R.string.tel_ready), ((TextView)a.findViewById(R.id.task_state)).getText().toString());
        }
    }

    @Test public void liveErrorEventAndUsageLimitShowErrorCardAndSurviveSync() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            Room room = new Room(a, recorder, () -> {}, snapshot().put("replay_epoch", "e1").put("last_sequence", 4), "Chat");
            long resetMs = System.currentTimeMillis() + 1800_000L;
            JSONObject usageLimit = fields("gauge_id", "g1", "limit_name", "5h window",
                    "resets_at_ms", resetMs, "message", "5-hour token limit reached");
            JSONObject surface = fields("layer", "provider", "code", "usage_limit",
                    "provider", "anthropic", "usage_limit", usageLimit);
            room.event(fields("type", "error", "session_id", "A", "replay_epoch", "e1", "seq", 5,
                    "payload", fields("message", "Usage limit exceeded", "code", "usage_limit", "error_surface", surface)));

            assertTrue(a.findViewById(R.id.error_card).isShown());
            assertEquals(a.getString(R.string.err_usage_limit),
                    ((TextView)a.findViewById(R.id.error_title)).getText().toString());
            assertTrue(((TextView)a.findViewById(R.id.error_body)).getText().toString()
                    .contains("5-hour token limit reached"));

            // message.complete at next seq triggers sync; snapshot at seq 6 preserves turnError
            room.event(fields("type", "message.complete", "session_id", "A", "replay_epoch", "e1", "seq", 6,
                    "payload", fields("status", "failed")));
            assertEquals("session.resume", calls.get(0).method());
            calls.get(0).done().accept(snapshot().put("replay_epoch", "e1").put("last_sequence", 6));
            assertTrue(a.findViewById(R.id.error_card).isShown());
        }
    }

    @Test public void interruptedTranscriptRowRendersAlertBannerAndCheckState() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            JSONObject snap = snapshot();
            snap.getJSONArray("display_messages").put(fields("role", "assistant",
                    "text", "This turn did not complete. Some actions may already have run; verify their effects before resending."));
            new Room(a, recorder, () -> {}, snap, "Chat");

            ListView messages = a.findViewById(R.id.messages);
            android.view.View alertRow = messages.getAdapter().getView(1, null, messages);
            assertEquals(a.getString(R.string.err_interrupted_tag),
                    ((TextView)alertRow.findViewById(R.id.speaker)).getText().toString());
            assertEquals(a.getString(R.string.tel_failed),
                    ((TextView)a.findViewById(R.id.task_state)).getText().toString());
        }
    }

    @Test public void failedImageDetachPreservesQueuedAttachmentAndModelPickGuardsDoubleTap() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            Room room = new Room(a, recorder, () -> {}, snapshot(), "Chat");
            room.attachImage("keep.png", "ZmFrZQ==");
            calls.get(0).done().accept(fields("attached", true, "path", "/tmp/keep.png", "name", "keep.png"));
            android.widget.LinearLayout list = a.findViewById(R.id.attachments_list);
            assertEquals(1, list.getChildCount());

            // Server error on detach must NOT drop the attachment chip
            list.getChildAt(0).performClick();
            assertEquals("image.detach", calls.get(1).method());
            calls.get(1).done().accept(null);
            assertEquals(1, list.getChildCount());

            // Double tapping model_btn only triggers one model.options RPC while in flight
            a.findViewById(R.id.model_btn).performClick();
            a.findViewById(R.id.model_btn).performClick();
            assertEquals(3, calls.size());
            assertEquals("model.options", calls.get(2).method());
            calls.get(2).done().accept(null);
            assertTrue(a.findViewById(R.id.model_btn).isEnabled());
        }
    }

    @Test public void preservesIndentationNewerErrorCardAndApprovalOnTranscriptFailure() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            JSONObject snap = approvalSnapshot().put("messages_omitted", true)
                    .put("replay_epoch", "e1").put("last_sequence", 10);
            Room room = new Room(a, recorder, () -> {}, snap, "Chat");
            // Newer error arrives at seq 11 while transcript for seq 10 is in flight
            room.event(fields("type", "error", "session_id", "A", "replay_epoch", "e1", "seq", 11,
                    "payload", fields("message", "Rate limit", "code", "rate_limit")));
            assertTrue(a.findViewById(R.id.error_card).isShown());
            // Transcript fails -> approval button must STILL be enabled for review, and send stays disabled
            calls.get(0).done().accept(null);
            assertTrue(a.findViewById(R.id.review).isShown());
            assertTrue(a.findViewById(R.id.review).isEnabled());
            assertFalse(a.findViewById(R.id.send).isEnabled());

            // Non-MEDIA assistant reply preserves leading indentation
            JSONObject indented = snapshot();
            indented.getJSONArray("display_messages").put(fields("role", "assistant", "text", "    indented code"));
            new Room(a, recorder, () -> {}, indented, "Chat");
            ListView messages = a.findViewById(R.id.messages);
            assertEquals("    indented code", body(messages, 1));
        }
    }
}
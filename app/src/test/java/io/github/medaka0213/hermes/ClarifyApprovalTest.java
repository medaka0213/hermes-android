package io.github.medaka0213.hermes;

import android.view.View;
import android.widget.LinearLayout;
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
public class ClarifyApprovalTest {
    private record Req(String method, JSONObject params, Consumer<JSONObject> done) {}
    private final List<Req> calls = new ArrayList<>();
    private final Room.Rpc recorder = (m, p, d) -> calls.add(new Req(m, p, d));

    private JSONObject baseSnap() {
        return fields("session_id", "A", "subscription_id", "sub", "prompts", new JSONArray(),
                "running", true, "info", fields("cwd", "/work/app"), "display_messages", new JSONArray());
    }

    @Test public void singleSelectClarifyChoiceChipSubmitsAnswerOnTap() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            JSONObject q = fields("kind", "clarify", "prompt_id", "Q1", "execution_generation", 4,
                    "question", "Which theme?", "choices", new JSONArray().put("Light").put("Dark"));
            JSONObject snap = baseSnap().put("prompts", new JSONArray().put(q));
            new Room(a, recorder, () -> {}, snap, "Chat");

            assertTrue(a.findViewById(R.id.clarify_card).isShown());
            assertEquals("Which theme?", ((TextView)a.findViewById(R.id.clarify_question)).getText().toString());
            LinearLayout choices = a.findViewById(R.id.clarify_choices);
            assertEquals(2, choices.getChildCount());
            choices.getChildAt(1).performClick();

            assertEquals(1, calls.size());
            assertEquals("clarify.respond", calls.get(0).method());
            assertEquals("Dark", calls.get(0).params().getString("answer"));
            assertEquals("Q1", calls.get(0).params().getString("prompt_id"));
            assertEquals(4, calls.get(0).params().getInt("execution_generation"));
        }
    }

    @Test public void multiSelectClarifyTogglesChipsAndSubmitsBatch() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            JSONObject q = fields("kind", "clarify", "prompt_id", "Q2", "execution_generation", 9,
                    "question", "Select targets", "multi_select", true,
                    "choices", new JSONArray().put("Android").put("Desktop").put("Web"));
            new Room(a, recorder, () -> {}, baseSnap().put("prompts", new JSONArray().put(q)), "Chat");

            LinearLayout choices = a.findViewById(R.id.clarify_choices);
            View sendMulti = a.findViewById(R.id.clarify_multi_send);
            assertFalse(sendMulti.isShown());
            choices.getChildAt(0).performClick();
            choices.getChildAt(2).performClick();
            assertTrue(calls.isEmpty());
            assertTrue(sendMulti.isShown());
            sendMulti.performClick();

            assertEquals(1, calls.size());
            assertEquals("clarify.respond", calls.get(0).method());
            assertEquals("Android, Web", calls.get(0).params().getString("answer"));
        }
    }

    @Test public void inlineApprovalCardShowsQueueCountDirectOnceAndBroaderScopeWithConfirmation() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            JSONObject p1 = fields("kind", "approval", "prompt_id", "P1", "execution_generation", 3,
                    "description", "Run gradle tests", "command", "./gradlew test",
                    "choices", new JSONArray().put("once").put("session").put("always").put("deny"));
            JSONObject p2 = fields("kind", "approval", "prompt_id", "P2", "execution_generation", 3,
                    "command", "git status", "choices", new JSONArray().put("once").put("deny"));
            JSONObject snap = baseSnap().put("prompts", new JSONArray().put(p1).put(p2));
            new Room(a, recorder, () -> {}, snap, "Chat");

            assertTrue(a.findViewById(R.id.approval_card).isShown());
            assertTrue(((TextView)a.findViewById(R.id.approval_title)).getText().toString().contains("1/2"));
            assertEquals("./gradlew test", ((TextView)a.findViewById(R.id.approval_code)).getText().toString());

            // Open More -> Allow this session -> Confirm -> sends choice=session
            a.findViewById(R.id.approval_more).performClick();
            var menu = org.robolectric.shadows.ShadowAlertDialog.getLatestAlertDialog();
            org.robolectric.Shadows.shadowOf(menu).clickOnItem(0); // session
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
            assertTrue("Must require confirmation before broader scope", calls.isEmpty());
            var confirm = org.robolectric.shadows.ShadowAlertDialog.getLatestAlertDialog();
            confirm.getButton(android.app.AlertDialog.BUTTON_POSITIVE).performClick();
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();

            assertEquals(1, calls.size());
            assertEquals("approval.respond", calls.get(0).method());
            assertEquals("session", calls.get(0).params().getString("choice"));
            assertEquals("P1", calls.get(0).params().getString("prompt_id"));
        }
    }

    @Test public void clippedCommandOpensTheFullReviewInsteadOfApproving() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            JSONObject p = fields("kind", "approval", "prompt_id", "L1", "execution_generation", 2,
                    "command", "echo 1\necho 2\necho 3\necho 4\necho 5\necho 6\necho 7\necho 8\nrm -rf build",
                    "choices", new JSONArray().put("once").put("deny"));
            new Room(a, recorder, () -> {}, baseSnap().put("prompts", new JSONArray().put(p)), "Chat");

            a.findViewById(R.id.approval_once).performClick();
            assertTrue(calls.isEmpty());
            var review = org.robolectric.shadows.ShadowAlertDialog.getLatestAlertDialog();
            assertTrue(org.robolectric.Shadows.shadowOf(review).getMessage().toString().contains("rm -rf build"));
        }
    }

    @Test public void denyReasonFollowsAsACorrectionBecauseRespondTakesNoExtraKeys() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            JSONObject p = fields("kind", "approval", "prompt_id", "D1", "execution_generation", 6,
                    "command", "rm -rf build", "choices", new JSONArray().put("once").put("deny"));
            Room room = new Room(a, recorder, () -> {}, baseSnap().put("prompts", new JSONArray().put(p)), "Chat");

            a.findViewById(R.id.approval_more).performClick();
            org.robolectric.Shadows.shadowOf(org.robolectric.shadows.ShadowAlertDialog.getLatestAlertDialog())
                    .clickOnItem(0); // the only extra entry: deny with a reason
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
            var ask = org.robolectric.shadows.ShadowAlertDialog.getLatestAlertDialog();
            android.view.ViewGroup box = (android.view.ViewGroup)org.robolectric.Shadows.shadowOf(ask).getView();
            ((android.widget.EditText)box.getChildAt(0)).setText("keep the build dir");
            ask.getButton(android.app.AlertDialog.BUTTON_POSITIVE).performClick();
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();

            assertEquals("approval.respond", calls.get(0).method());
            assertEquals(4, calls.get(0).params().length());
            calls.get(0).done().accept(fields("status", "resolved"));
            assertEquals("session.steer", calls.get(1).method());
            assertEquals("keep the build dir", calls.get(1).params().getString("text"));
            // Rejected: the words stay after whatever was being typed
            android.widget.EditText draft = a.findViewById(R.id.draft);
            draft.setText("unrelated note");
            calls.get(1).done().accept(null);
            assertEquals("unrelated note\nkeep the build dir", draft.getText().toString());
            // With a question open the composer holds its answer, and the reason returns with the draft
            draft.setText("");
            room.apply(baseSnap().put("prompts", new JSONArray().put(fields("kind", "clarify", "prompt_id", "Q9",
                    "execution_generation", 6, "question", "Which?"))));
            calls.get(1).done().accept(null);
            assertEquals("", draft.getText().toString());
            assertEquals("keep the build dir", room.currentDraft());
            assertEquals(6, calls.get(1).params().getInt("execution_generation"));
        }
    }

    @Test public void editTargetShowsBesideADescriptionAndPicksDoNotCarryOver() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            JSONObject edit = fields("path", "deploy.yaml", "diff", "-a\n+b");
            new Room(a, recorder, () -> {}, baseSnap().put("prompts", new JSONArray().put(fields("kind", "approval",
                    "prompt_id", "E2", "execution_generation", 2, "description", "Update the config", "edit", edit,
                    "choices", new JSONArray().put("once").put("deny")))), "Chat");
            String card = ((TextView)a.findViewById(R.id.approval_desc)).getText().toString();
            assertTrue(card.contains("deploy.yaml") && card.contains("Update the config"));

            Room room = new Room(a, recorder, () -> {}, baseSnap().put("prompts", new JSONArray().put(
                    fields("kind", "clarify", "prompt_id", "M1", "execution_generation", 3, "question", "First",
                            "multi_select", true, "choices", new JSONArray().put("A")))), "Chat");
            ((LinearLayout)a.findViewById(R.id.clarify_choices)).getChildAt(0).performClick();
            assertTrue(a.findViewById(R.id.clarify_multi_send).isShown());
            room.apply(baseSnap().put("prompts", new JSONArray().put(fields("kind", "clarify", "prompt_id", "M2",
                    "execution_generation", 3, "question", "Second", "multi_select", true,
                    "choices", new JSONArray().put("B")))));
            assertFalse(a.findViewById(R.id.clarify_multi_send).isShown());
        }
    }

    @Test public void renderableEditDiffApprovalIsReviewableInline() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            JSONObject edit = fields("path", "README.md", "diff", "- old line\n+ new line");
            JSONObject p = fields("kind", "approval", "prompt_id", "E1", "execution_generation", 2,
                    "edit", edit, "choices", new JSONArray().put("once").put("deny"));
            new Room(a, recorder, () -> {}, baseSnap().put("prompts", new JSONArray().put(p)), "Chat");

            assertTrue(a.findViewById(R.id.approval_card).isShown());
            assertTrue(((TextView)a.findViewById(R.id.approval_code)).getText().toString().contains("+ new line"));
            a.findViewById(R.id.approval_once).performClick();
            assertEquals(1, calls.size());
            assertEquals("approval.respond", calls.get(0).method());
            assertEquals("once", calls.get(0).params().getString("choice"));
        }
    }
}

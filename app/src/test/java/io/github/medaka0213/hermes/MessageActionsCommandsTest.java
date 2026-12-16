package io.github.medaka0213.hermes;

import android.content.ClipboardManager;
import android.os.Looper;
import android.view.View;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ListView;
import android.widget.TextView;
import java.time.Duration;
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
import static org.robolectric.Shadows.shadowOf;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, qualifiers = "ja-rJP-w360dp-h760dp-port")
public class MessageActionsCommandsTest {
    private record Req(String method, JSONObject params, Consumer<JSONObject> done) {}
    private final List<Req> calls = new ArrayList<>();
    private final Room.Rpc recorder = (m, p, d) -> calls.add(new Req(m, p, d));

    @Test public void messageActionBarSupportsCopyEditRetryBranchAndTimestamp() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            long nowSec = System.currentTimeMillis() / 1000L;
            JSONArray msgs = new JSONArray()
                    .put(fields("role", "user", "text", "Explain quicksort", "timestamp", nowSec))
                    .put(fields("role", "assistant", "text", "Quicksort picks a pivot.", "timestamp", nowSec, "row_id", 57));
            JSONObject snap = fields("session_id", "A", "subscription_id", "sub", "prompts", new JSONArray(),
                    "running", false, "display_messages", msgs,
                    "info", fields("cwd", "/work/app", "usage", fields("total", 900000, "context_percent", 42)));
            new Room(a, recorder, () -> {}, snap, "Chat");

            assertEquals("CTX 42%", ((TextView)a.findViewById(R.id.usage_btn)).getText().toString());
            ListView list = a.findViewById(R.id.messages);
            View userRow = list.getAdapter().getView(0, null, list);
            View botRow = list.getAdapter().getView(1, null, list);

            assertEquals(View.VISIBLE, userRow.findViewById(R.id.msg_time).getVisibility());
            assertEquals(View.VISIBLE, userRow.findViewById(R.id.msg_edit).getVisibility());
            assertEquals(View.GONE, userRow.findViewById(R.id.msg_regen).getVisibility());

            // Copy assistant reply
            botRow.findViewById(R.id.msg_copy).performClick();
            ClipboardManager cm = a.getSystemService(ClipboardManager.class);
            assertEquals("Quicksort picks a pivot.", cm.getPrimaryClip().getItemAt(0).getText().toString());

            // Edit user message populates draft
            userRow.findViewById(R.id.msg_edit).performClick();
            assertEquals("Explain quicksort", ((EditText)a.findViewById(R.id.draft)).getText().toString());
            ((EditText)a.findViewById(R.id.draft)).setText("");

            // Branch is a session.mutate operation fenced on revision and generation
            botRow.findViewById(R.id.msg_branch).performClick();
            assertEquals("session.mutate", calls.get(0).method());
            assertEquals("branch", calls.get(0).params().getString("operation"));
            assertEquals(57, calls.get(0).params().getJSONObject("payload").getInt("through_message_id"));
            assertEquals(0, calls.get(0).params().getLong("expected_revision"));
            assertTrue(calls.get(0).params().has("expected_generation"));
            assertEquals("A", calls.get(0).params().getString("session_id"));
            calls.get(0).done().accept(null);

            // Retry resends preceding user message
            botRow.findViewById(R.id.msg_regen).performClick();
            assertEquals("prompt.submit", calls.get(1).method());
            assertEquals("Explain quicksort", calls.get(1).params().getString("text"));
        }
    }

    @Test public void slowCompactionIsNotReportedAsAFailure() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            new Room(a, recorder, () -> {}, fields("session_id", "A", "subscription_id", "sub",
                    "prompts", new JSONArray(), "running", false, "display_messages", new JSONArray()), "Chat");
            ((EditText)a.findViewById(R.id.draft)).setText("/compact");
            a.findViewById(R.id.send).performClick();
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(31));
            calls.get(0).done().accept(null);
            assertEquals(a.getString(R.string.still_running), org.robolectric.shadows.ShadowToast.getTextOfLatestToast());
            assertEquals("session.resume", calls.get(1).method());
        }
    }

    @Test public void commandsThatCannotRunAreKeptAndNeverSentAsText() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            new Room(a, recorder, () -> {}, fields("session_id", "A", "subscription_id", "sub",
                    "prompts", new JSONArray(), "running", true, "display_messages", new JSONArray()), "Chat");
            EditText draft = a.findViewById(R.id.draft);
            draft.setText("/compact");
            a.findViewById(R.id.send).performClick();
            assertTrue(calls.isEmpty());
            assertEquals("/compact", draft.getText().toString());
            assertEquals(a.getString(R.string.command_needs_idle), org.robolectric.shadows.ShadowToast.getTextOfLatestToast());
            draft.setText("/usage");
            a.findViewById(R.id.send).performClick();
            assertEquals("session.stats", calls.get(0).method());
        }
    }

    @Test public void retriedMutationCarriesTheGenerationFromTheRefusal() throws Exception {
        SessionMutation.run(recorder, () -> fields("revision", 7, "execution_generation", 3),
                "A", "delete", fields(), 0, 1, result -> {});
        calls.get(0).done().accept(null);
        assertEquals(3, calls.get(1).params().getLong("expected_generation"));
    }

    @Test public void staleMutationIsSentOnceMoreWithTheFencesFromTheRefusal() throws Exception {
        List<JSONObject> data = new ArrayList<>();
        data.add(fields("reason", "revision_conflict", "revision", 7, "execution_generation", 3));
        List<JSONObject> results = new ArrayList<>();
        SessionMutation.run(recorder, () -> data.get(0), "A", "archive", fields("archived", true), 0, -1, results::add);
        calls.get(0).done().accept(null);
        assertEquals(7, calls.get(1).params().getLong("expected_revision"));
        assertFalse(calls.get(1).params().has("expected_generation"));
        calls.get(1).done().accept(null);
        assertEquals(2, calls.size());
        assertEquals(1, results.size());
    }

    @Test public void slashCommandsRunOnTheGatewayAndPathsStayText() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            JSONObject snap = fields("session_id", "A", "subscription_id", "sub", "prompts", new JSONArray(),
                    "running", false, "display_messages", new JSONArray(), "info", fields("cwd", "/work/app"));
            new Room(a, recorder, () -> {}, snap, "Chat");
            EditText draft = a.findViewById(R.id.draft);

            // Refused by slash.exec, so the skill goes through command.dispatch and its message is sent
            draft.setText("/review the diff");
            a.findViewById(R.id.send).performClick();
            assertEquals("slash.exec", calls.get(0).method());
            calls.get(0).done().accept(null);
            assertEquals("command.dispatch", calls.get(1).method());
            assertEquals("review", calls.get(1).params().getString("name"));
            assertEquals("the diff", calls.get(1).params().getString("arg"));
            calls.get(1).done().accept(fields("type", "skill", "message", "SKILL BODY"));
            assertEquals("prompt.submit", calls.get(2).method());
            assertEquals("SKILL BODY", calls.get(2).params().getString("text"));
            assertEquals("", draft.getText().toString());
        }
        calls.clear();
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            new Room(a, recorder, () -> {}, fields("session_id", "A", "subscription_id", "sub",
                    "prompts", new JSONArray(), "running", false, "display_messages", new JSONArray()), "Chat");
            ((EditText)a.findViewById(R.id.draft)).setText("/etc/hosts を見て");
            a.findViewById(R.id.send).performClick();
            assertEquals("prompt.submit", calls.get(0).method());
        }
    }

    @Test public void slashAndAtCompletionsUsageCompactAndRollbackWork() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            JSONObject snap = fields("session_id", "A", "subscription_id", "sub", "prompts", new JSONArray(),
                    "running", false, "display_messages", new JSONArray(), "info", fields("cwd", "/work/app"));
            new Room(a, recorder, () -> {}, snap, "Chat");
            EditText draft = a.findViewById(R.id.draft);

            // Slash completion
            draft.setText("/co");
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(200));
            assertEquals("complete.slash", calls.get(0).method());
            calls.get(0).done().accept(fields("items", new JSONArray().put(fields("text", "/compact"))));
            LinearLayout compList = a.findViewById(R.id.completion_list);
            assertTrue(a.findViewById(R.id.completion_bar).isShown());
            assertEquals(1, compList.getChildCount());
            compList.getChildAt(0).performClick();
            assertEquals("/compact ", draft.getText().toString());

            // Executing /compact calls session.compress
            a.findViewById(R.id.send).performClick();
            assertEquals("session.mutate", calls.get(1).method());
            assertEquals("compress", calls.get(1).params().getString("operation"));
            calls.get(1).done().accept(fields("revision", 2));
            assertEquals("session.resume", calls.get(2).method());
            calls.get(2).done().accept(snap);

            // @ path completion
            draft.setText("");
            draft.append("check @src/Ap");
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(200));
            assertEquals("complete.path", calls.get(3).method());
            assertEquals("@src/Ap", calls.get(3).params().getString("word"));
            calls.get(3).done().accept(fields("items", new JSONArray().put(fields("text", "src/App.java"))));
            compList.getChildAt(0).performClick();
            assertEquals("check @src/App.java ", draft.getText().toString());

            // Choosing a folder goes on to its contents
            draft.setText("");
            draft.append("@sr");
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(200));
            calls.remove(calls.size() - 1).done().accept(fields("items", new JSONArray().put(fields("text", "@folder:src/"))));
            compList.getChildAt(0).performClick();
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(200));
            Req deeper = calls.remove(calls.size() - 1);
            assertEquals("@folder:src/", deeper.params().getString("word"));
            draft.setText("");

            // Usage button -> session.usage
            a.findViewById(R.id.usage_btn).performClick();
            assertEquals("session.stats", calls.get(4).method());
            calls.get(4).done().accept(fields("model", "gpt-5.4", "input_tokens", 1000, "output_tokens", 500,
                    "total_tokens", 1500, "last_prompt_tokens", 500, "context_length", 1000));
            var usageDlg = org.robolectric.shadows.ShadowAlertDialog.getLatestAlertDialog();
            assertTrue(usageDlg.isShowing());
            assertEquals("CTX 50%", ((TextView)a.findViewById(R.id.usage_btn)).getText().toString());
            usageDlg.dismiss();
            a.findViewById(R.id.usage_btn).performClick();
            calls.remove(calls.size() - 1).done().accept(fields("context_used", 0, "context_max", 1000));
            assertEquals("CTX 0%", ((TextView)a.findViewById(R.id.usage_btn)).getText().toString());
            org.robolectric.shadows.ShadowAlertDialog.getLatestAlertDialog().dismiss();
            usageDlg.dismiss();

            // Rollback button -> rollback.list -> confirm -> rollback.restore
            a.findViewById(R.id.rollback_btn).performClick();
            assertEquals("rollback.list", calls.get(5).method());
            calls.get(5).done().accept(fields("checkpoints", new JSONArray()
                    .put(fields("hash", "abc123", "message", "Before edit"))));
            var listDlg = org.robolectric.shadows.ShadowAlertDialog.getLatestAlertDialog();
            shadowOf(listDlg).clickOnItem(0);
            shadowOf(Looper.getMainLooper()).idle();
            var confirmDlg = org.robolectric.shadows.ShadowAlertDialog.getLatestAlertDialog();
            confirmDlg.getButton(android.app.AlertDialog.BUTTON_POSITIVE).performClick();
            shadowOf(Looper.getMainLooper()).idle();
            assertEquals("rollback.restore", calls.get(6).method());
            assertEquals("abc123", calls.get(6).params().getString("hash"));
        }
    }
}

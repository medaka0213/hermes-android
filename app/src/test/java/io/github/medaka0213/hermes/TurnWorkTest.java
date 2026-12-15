package io.github.medaka0213.hermes;

import android.view.View;
import android.widget.LinearLayout;
import android.widget.ListView;
import android.widget.TextView;
import java.util.List;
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
public class TurnWorkTest {

    private static String visibleText(View view) {
        if (view.getVisibility() != View.VISIBLE) return "";
        if (view instanceof TextView label) return label.getText() + "\n";
        StringBuilder out = new StringBuilder();
        if (view instanceof android.view.ViewGroup group) {
            for (int i = 0; i < group.getChildCount(); i++) out.append(visibleText(group.getChildAt(i)));
        }
        return out.toString();
    }

    @Test public void subagentsStayWithTheReplyAfterTheTurnEnds() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            JSONObject running = fields("session_id", "A", "subscription_id", "s1", "prompts", new JSONArray(),
                    "running", true, "replay_epoch", "e", "display_messages", new JSONArray());
            Room room = new Room(a, (m, p, d) -> {}, () -> {}, running, "Chat");
            room.event(fields("type", "tool.start", "session_id", "A", "seq", 1, "replay_epoch", "e",
                    "payload", fields("tool_id", "d1", "name", "delegate_task")));
            room.event(fields("type", "subagent.start", "session_id", "A", "seq", 2, "replay_epoch", "e",
                    "payload", fields("subagent_id", "s", "goal", "Run tests")));
            room.event(fields("type", "message.complete", "session_id", "A", "seq", 3, "replay_epoch", "e",
                    "payload", fields("status", "complete")));
            room.apply(fields("session_id", "A", "subscription_id", "s1", "prompts", new JSONArray(),
                    "running", false, "replay_epoch", "e", "last_sequence", 3, "display_messages", new JSONArray()
                    .put(fields("role", "tool", "name", "delegate_task", "tool_call_id", "d1"))
                    .put(fields("role", "assistant", "text", "Done."))));
            ListView list = a.findViewById(R.id.messages);
            View row = list.getAdapter().getView(0, null, list);
            row.findViewById(R.id.work_fold).findViewWithTag("work_fold_toggle").performClick();
            row = list.getAdapter().getView(0, null, list);
            assertTrue(visibleText(row.findViewById(R.id.work_fold)).contains("Run tests"));
        }
    }

    @Test public void mergedPagesKeepCallArgumentsAndSubagentsStayWithTheirCall() {
        TurnWork older = new TurnWork(), newer = new TurnWork();
        older.addToolCalls(fields("tool_calls", new JSONArray().put(fields("id", "e1", "function",
                fields("name", "write_file", "arguments", "{\"path\": \"notes.md\"}")))));
        newer.addHistoricalToolRow(fields("role", "tool", "name", "write_file", "tool_call_id", "e1"));
        older.absorb(newer);
        assertEquals("notes.md", older.tools.get(0).argsSummary);
        assertTrue(older.changedFiles.contains("notes.md"));

        TurnWork live = new TurnWork();
        live.onToolStart(fields("tool_id", "t1", "name", "terminal"));
        live.onToolStart(fields("tool_id", "t2", "name", "delegate_task"));
        live.onSubagentEvent("subagent.start", fields("subagent_id", "s", "goal", "Run tests"));
        var kept = new java.util.HashMap<String, List<TurnWork.SubagentStep>>();
        live.keepSubagents(kept);
        assertEquals(java.util.Set.of("t2"), kept.keySet());
    }

    @Test public void onlyHappenedChangesAreListedAndImageRepliesKeepTheirWork() throws Exception {
        TurnWork work = new TurnWork();
        work.onToolStart(fields("tool_id", "w1", "name", "write_file", "args", fields("path", "a.txt")));
        assertTrue(work.changedFiles.isEmpty());
        work.onToolComplete(fields("tool_id", "w1", "name", "write_file", "args", fields("path", "a.txt"),
                "result", fields("error", "permission denied")));
        work.addHistoricalToolRow(fields("role", "tool", "name", "patch", "tool_call_id", "w2",
                "args", fields("path", "b.txt"), "content", "{\"success\": false}"));
        assertTrue(work.changedFiles.isEmpty());

        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            new Room(a, (m, p, d) -> {}, () -> {}, fields("session_id", "A", "subscription_id", "s1",
                    "prompts", new JSONArray(), "running", false, "display_messages", new JSONArray()
                    .put(fields("role", "user", "text", "Draw it"))
                    .put(fields("role", "assistant", "reasoning", "Plot the data", "text", "MEDIA:/tmp/chart.png"))),
                    "Chat");
            ListView list = a.findViewById(R.id.messages);
            assertEquals(3, list.getCount());
            assertEquals(View.VISIBLE, list.getAdapter().getView(1, null, list).findViewById(R.id.work_fold).getVisibility());
        }
    }

    @Test public void liveThinkingToolsSubagentsAndTodosRenderAndExpand() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            JSONObject snap = fields("session_id", "A", "subscription_id", "s1", "prompts", new JSONArray(),
                    "running", true, "display_messages", new JSONArray());
            Room room = new Room(a, (m, p, d) -> {}, () -> {}, snap, "Chat");

            room.event(fields("type", "reasoning.delta", "session_id", "A", "seq", 1, "replay_epoch", "e",
                    "payload", fields("text", "Checking gradle config...")));
            LinearLayout liveHost = a.findViewById(R.id.live_work_host);
            assertEquals(View.VISIBLE, liveHost.getVisibility());

            room.event(fields("type", "tool.start", "session_id", "A", "seq", 2, "replay_epoch", "e",
                    "payload", fields("tool_id", "t1", "name", "write_file",
                            "args", fields("path", "src/App.java"))));
            TextView summary = liveHost.findViewWithTag("work_fold_summary");
            assertTrue(summary.getText().toString().contains("write_file"));

            room.event(fields("type", "tool.complete", "session_id", "A", "seq", 3, "replay_epoch", "e",
                    "payload", fields("tool_id", "t1", "name", "write_file", "duration_s", 1.2,
                            "summary", "Wrote 42 lines", "args", fields("path", "src/App.java"))));
            room.event(fields("type", "subagent.start", "session_id", "A", "seq", 4, "replay_epoch", "e",
                    "payload", fields("subagent_id", "sub1", "goal", "Run tests")));

            // Expand live work fold to inspect thinking, tools, subagents, changed files
            assertNull(liveHost.findViewWithTag("work_fold_body"));
            liveHost.findViewWithTag("work_fold_toggle").performClick();
            assertNotNull(liveHost.findViewWithTag("work_fold_body"));
            TextView changedFile = liveHost.findViewWithTag("changed_file_row");
            assertNotNull(changedFile);
            assertTrue(changedFile.getText().toString().contains("src/App.java"));
            String live = visibleText(liveHost);
            assertTrue(live.contains("Checking gradle config..."));
            assertTrue(live.contains("Run tests"));

            // Todo progress strip
            room.event(fields("type", "todo.updated", "session_id", "A", "seq", 5, "replay_epoch", "e",
                    "payload", fields("revision", 1, "todos", new JSONArray()
                            .put(fields("content", "Build APK", "status", "completed"))
                            .put(fields("content", "Verify on device", "status", "in_progress")))));
            LinearLayout todoHost = a.findViewById(R.id.todo_host);
            assertEquals(View.VISIBLE, todoHost.getVisibility());
            TextView todoToggle = todoHost.findViewWithTag("todo_toggle");
            assertTrue(todoToggle.getText().toString().contains("1/2"));
            todoToggle.performClick();
            assertEquals(2, ((LinearLayout)todoHost.getChildAt(0)).getChildCount());
            assertTrue(visibleText(todoHost).contains("Verify on device"));
            // An older snapshot must not revert what an event already showed
            room.apply(fields("session_id", "A", "subscription_id", "s1", "prompts", new JSONArray(),
                    "running", true, "replay_epoch", "e", "last_sequence", 4, "display_messages", new JSONArray(),
                    "todo_state", fields("todos", new JSONArray().put(fields("content", "Build APK", "status", "pending")))));
            assertTrue(((TextView)todoHost.findViewWithTag("todo_toggle")).getText().toString().contains("1/2"));
        }
    }

    @Test public void spinnerNoticesReplaceEachOtherAndTheHeaderSurvivesUpdates() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            Room room = new Room(a, (m, p, d) -> {}, () -> {}, fields("session_id", "A", "subscription_id", "s1",
                    "prompts", new JSONArray(), "running", true, "display_messages", new JSONArray()), "Chat");
            LinearLayout liveHost = a.findViewById(R.id.live_work_host);

            room.event(fields("type", "thinking.delta", "session_id", "A", "seq", 1, "replay_epoch", "e",
                    "payload", fields("text", "pondering")));
            View header = liveHost.findViewWithTag("work_fold_toggle");
            room.event(fields("type", "thinking.delta", "session_id", "A", "seq", 2, "replay_epoch", "e",
                    "payload", fields("text", "musing")));
            TextView summary = liveHost.findViewWithTag("work_fold_summary");
            assertEquals("musing", summary.getText().toString());
            assertSame(header, liveHost.findViewWithTag("work_fold_toggle"));
            // A spinner notice is not reasoning, and clearing it leaves nothing to show
            room.event(fields("type", "thinking.delta", "session_id", "A", "seq", 3, "replay_epoch", "e",
                    "payload", fields("text", "")));
            assertEquals(View.GONE, liveHost.getVisibility());
        }
    }

    @Test public void workSplitAcrossPagesMergesWithoutDuplicateCalls() throws Exception {
        TurnWork older = new TurnWork(), newer = new TurnWork();
        older.addToolCalls(fields("tool_calls", new JSONArray().put(fields("id", "t1", "name", "terminal"))
                .put(fields("id", "t2", "name", "read_file"))));
        newer.addHistoricalToolRow(fields("role", "tool", "name", "read_file", "tool_call_id", "t2", "context", "a.txt"));
        older.absorb(newer);
        assertEquals(2, older.tools.size());
        assertEquals("a.txt", older.tools.get(1).argsSummary);
    }

    @Test public void oneStepPerCallAndFailuresReadFromTheResult() throws Exception {
        TurnWork work = new TurnWork();
        work.addToolCalls(fields("tool_calls", new JSONArray().put(fields("id", "t1", "name", "terminal"))));
        work.addHistoricalToolRow(fields("role", "tool", "name", "terminal", "tool_call_id", "t1", "context", "ls"));
        assertEquals(1, work.tools.size());
        assertEquals("ls", work.tools.get(0).argsSummary);

        // A result row without arguments still lists the file its call changed
        TurnWork edit = new TurnWork();
        edit.addToolCalls(fields("tool_calls", new JSONArray().put(fields("id", "e1", "function",
                fields("name", "write_file", "arguments", "{\"path\": \"notes.md\"}")))));
        edit.addHistoricalToolRow(fields("role", "tool", "name", "write_file", "tool_call_id", "e1"));
        assertTrue(edit.changedFiles.contains("notes.md"));

        work.onToolProgress(fields("tool_id", "", "name", ""));
        work.onToolComplete(fields("tool_id", "t2", "name", "patch", "result", fields("success", false)));
        assertEquals(2, work.tools.size());
        assertEquals(TurnWork.StepState.ERROR, work.tools.get(1).state);
    }

    @Test public void historicalToolAndReasoningRowsFoldIntoAssistantMessageCard() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            JSONArray msgs = new JSONArray()
                    .put(fields("role", "user", "text", "Fix the bug"))
                    .put(fields("role", "tool", "name", "edit_file",
                            "args", fields("file_path", "app/Room.java"), "text", "Patched line 10"))
                    .put(fields("role", "assistant", "reasoning", "Inspected null check", "text", "Fixed it."));
            JSONObject snap = fields("session_id", "A", "subscription_id", "s1", "prompts", new JSONArray(),
                    "running", false, "display_messages", msgs);
            new Room(a, (m, p, d) -> {}, () -> {}, snap, "Chat");

            ListView list = a.findViewById(R.id.messages);
            assertEquals(2, list.getCount());
            View assistantRow = list.getAdapter().getView(1, null, list);
            LinearLayout fold = assistantRow.findViewById(R.id.work_fold);
            assertEquals(View.VISIBLE, fold.getVisibility());
            assertNull(fold.findViewWithTag("work_fold_body"));
            fold.findViewWithTag("work_fold_toggle").performClick();
            // Re-bind after toggle
            View expandedRow = list.getAdapter().getView(1, null, list);
            assertNotNull(expandedRow.findViewById(R.id.work_fold).findViewWithTag("work_fold_body"));
            assertNotNull(expandedRow.findViewById(R.id.work_fold).findViewWithTag("changed_file_row"));
            assertTrue(visibleText(expandedRow.findViewById(R.id.work_fold)).contains("Inspected null check"));
        }
    }
}

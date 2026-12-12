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
            assertTrue(messages.getAdapter().getView(4, null, messages) instanceof android.widget.Button);
        }
    }

    @Test public void draftSurvivesChangedAndSettledClarificationsWithoutReusingAnswers() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            Room room = new Room(a, recorder, () -> {}, snapshot().put("running", true), "Chat");
            EditText draft = a.findViewById(R.id.draft);
            assertTrue(draft.isEnabled());
            assertFalse(a.findViewById(R.id.send).isEnabled());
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
}

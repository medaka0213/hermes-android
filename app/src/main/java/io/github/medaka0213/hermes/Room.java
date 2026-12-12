package io.github.medaka0213.hermes;

import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.BaseAdapter;
import android.widget.EditText;
import android.widget.ListView;
import android.widget.TextView;
import java.util.ArrayList;
import java.util.List;
import java.util.UUID;
import java.util.function.Consumer;
import org.json.JSONArray;
import org.json.JSONObject;
import static io.github.medaka0213.hermes.Gateway.fields;
import static io.github.medaka0213.hermes.ChatActivity.text;

/** Only the attached conversation can accept input. Server snapshots replace transient rows. */
final class Room {
    interface Rpc { void call(String method, JSONObject params, Consumer<JSONObject> callback); }
    private final ChatActivity activity;
    private final Rpc rpc;
    private final Runnable reconnect;
    private final String id;
    private String subscription;
    private final ListView messages;
    private final EditText draft;
    private final TextView send, refresh, status;
    private final Transcript transcript = new Transcript();
    private final StringBuilder stream = new StringBuilder();
    private boolean online = true, attached, running, loading, submitting, dirty, left;
    private boolean failed, uncertain, waiting;
    private String prompt = "";
    private String messageDraft = "";
    private long generation;
    private long sequence;
    private String epoch;

    Room(ChatActivity activity, Rpc rpc, Runnable reconnect, JSONObject snapshot, String title) {
        this.activity = activity;
        this.rpc = rpc;
        this.reconnect = reconnect;
        id = text(snapshot, "session_id");
        activity.setContentView(R.layout.thread);
        messages = activity.findViewById(R.id.messages);
        messages.setAdapter(transcript);
        draft = activity.findViewById(R.id.draft);
        send = activity.findViewById(R.id.send);
        refresh = activity.findViewById(R.id.refresh);
        status = activity.findViewById(R.id.status);
        ((TextView)activity.findViewById(R.id.heading)).setText(title);
        activity.findViewById(R.id.up).setOnClickListener(v -> activity.leaveRoom());
        refresh.setOnClickListener(v -> {
            if (online) sync();
            else { loading = true; controls(R.string.loading); reconnect.run(); }
        });
        send.setOnClickListener(v -> submit());
        apply(snapshot);
    }

    static JSONObject resume(String id) { return fields("session_id", id, "display_projection", true); }

    static boolean valid(JSONObject snapshot, String expected) {
        String actual = text(snapshot, "session_id");
        return !actual.isEmpty() && (expected.isEmpty() || actual.equals(expected))
                && !text(snapshot, "subscription_id").isEmpty() && snapshot.has("running")
                && snapshot.optJSONArray("prompts") != null;
    }

    private void apply(JSONObject snap) {
        if (!valid(snap, id)) { attached = false; controls(R.string.rpc_failed); return; }
        attached = true;
        subscription = text(snap, "subscription_id");
        sequence = snap.optLong("last_sequence", -1);
        epoch = text(snap, "replay_epoch");
        running = snap.optBoolean("running") || snap.optJSONArray("pending") != null && snap.optJSONArray("pending").length() > 0;
        stream.setLength(0);
        transcript.rows.clear();
        JSONArray rows = snap.optJSONArray("display_messages");
        if (rows == null) rows = snap.optJSONArray("messages");
        if (rows != null) for (int i = 0; i < rows.length(); i++) {
            JSONObject row = rows.optJSONObject(i);
            String role = text(row, "role");
            if ((!role.equals("user") && !role.equals("assistant")) || "hidden".equals(text(row, "display_kind"))) continue;
            String body = text(row, "text");
            if (body.isEmpty()) body = text(row, "content");
            if (!body.trim().isEmpty()) transcript.render(role.equals("user"), body);
        }
        JSONArray prompts = snap.optJSONArray("prompts");
        waiting = prompts.length() > 0;
        String previous = prompt;
        long oldGeneration = generation;
        prompt = "";
        if (waiting) {
            JSONObject q = prompts.optJSONObject(0);
            if ("clarify".equals(text(q, "kind")) && !text(q, "question").isEmpty() && q.optLong("execution_generation", -1) >= 0) {
                prompt = text(q, "prompt_id");
                generation = q.optLong("execution_generation");
                StringBuilder question = new StringBuilder(text(q, "question"));
                JSONArray choices = q.optJSONArray("choices");
                if (choices != null) for (int i = 0; i < choices.length(); i++) question.append("\n• ").append(choices.optString(i));
                transcript.add(false, question.toString());
            }
        }
        boolean changed = !prompt.equals(previous) || !prompt.isEmpty() && oldGeneration != generation;
        boolean staleAnswer = changed && !previous.isEmpty() && draft.length() > 0;
        if (changed) {
            if (previous.isEmpty()) messageDraft = draft.getText().toString();
            if (prompt.isEmpty()) {
                draft.setText(messageDraft);
                draft.setSelection(draft.length());
                messageDraft = "";
            } else draft.setText("");
        }
        transcript.notifyDataSetChanged();
        if (transcript.getCount() > 0) messages.setSelection(transcript.getCount() - 1);
        controls(staleAnswer ? R.string.answer_stale : 0);
    }

    private void controls(int info) {
        boolean idle = !loading && !submitting;
        boolean question = !prompt.isEmpty();
        refresh.setEnabled(idle);
        refresh.setText(online ? R.string.refresh : R.string.reconnect);
        send.setEnabled(idle && online && attached && (question || !waiting && !running));
        send.setAlpha(send.isEnabled() ? 1 : 0.5f);
        send.setText(question ? R.string.reply : R.string.send);
        draft.setHint(question ? R.string.answer_hint : R.string.message_hint);
        draft.setEnabled(!submitting && (!waiting || question));
        if (info == 0) {
            if (uncertain) info = R.string.unknown_result;
            else if (waiting && !question) info = R.string.waiting;
            else if (failed) info = R.string.turn_failed;
            else if (running && !question) info = R.string.active;
            else if (transcript.getCount() == 0) info = R.string.empty_thread;
        }
        status.setText(info == 0 ? "" : activity.getString(info));
        status.setVisibility(info == 0 ? View.GONE : View.VISIBLE);
    }

    private void submit() {
        String body = draft.getText().toString();
        if (left || !send.isEnabled() || body.trim().isEmpty()) return;
        boolean answer = !prompt.isEmpty();
        JSONObject params = answer
                ? fields("session_id", id, "prompt_id", prompt, "execution_generation", generation, "answer", body)
                : fields("session_id", id, "input_id", UUID.randomUUID().toString(), "text", body);
        submitting = true;
        failed = uncertain = false;
        controls(R.string.sent_pending);
        rpc.call(answer ? "clarify.respond" : "prompt.submit", params, result -> {
            submitting = false;
            String state = text(result, "status");
            boolean accepted = answer ? state.equals("resolved") : !text(result, "admission_id").isEmpty()
                    && (state.equals("started") || state.equals("queued") || state.equals("terminal"));
            if (accepted) {
                draft.setText("");
                running = true;
                if (!answer) {
                    transcript.add(true, body);
                    transcript.notifyDataSetChanged();
                    messages.setSelection(transcript.getCount() - 1);
                }
            } else {
                uncertain = !answer;
                attached = false;
            }
            if (answer || dirty || state.equals("terminal")) sync();
            else controls(accepted ? 0 : R.string.unknown_result);
        });
    }

    private void sync() {
        if (!online || left) return;
        if (loading || submitting) { dirty = true; return; }
        dirty = false;
        loading = true;
        controls(R.string.loading);
        rpc.call("session.resume", resume(id), snap -> {
            loading = false;
            apply(snap);
            if (dirty && attached) sync();
        });
    }

    void event(JSONObject event) {
        if (left || !online || !id.equals(text(event, "session_id"))) return;
        long seq = event.optLong("seq", -1);
        if (seq >= 0 && epoch.equals(text(event, "replay_epoch")) && seq <= sequence) return;
        if (seq >= 0) sequence = seq;
        JSONObject payload = event.optJSONObject("payload");
        switch (text(event, "type")) {
            case "message.start" -> {
                failed = false;
                if (!running && !submitting) sync();
            }
            case "message.delta" -> {
                String part = text(payload, "text");
                if (part.isEmpty() || stream.length() > 128000) return;
                boolean follow = !messages.canScrollVertically(1);
                stream.append(part);
                transcript.notifyDataSetChanged();
                if (follow) messages.setSelection(transcript.getCount() - 1);
            }
            case "message.complete" -> {
                String state = text(payload, "status");
                failed = "failed".equals(text(payload, "outcome")) || "error".equals(state)
                        || "failed".equals(state) || "interrupted".equals(state) || "cancelled".equals(state)
                        || !text(payload, "error").isEmpty();
                sync();
            }
            case "session.replay_gap", "clarify.request", "clarify.settled", "approval.request", "approval.settled" -> sync();
            default -> { }
        }
    }

    void offline(int reason) {
        if (submitting) uncertain = true;
        online = attached = submitting = loading = dirty = false;
        controls(uncertain ? R.string.unknown_result : reason);
    }

    void reconnected() {
        online = true;
        loading = false;
        sync();
    }

    boolean leave() {
        if (submitting || loading) return false;
        left = true;
        if (online) rpc.call("session.detach", fields("session_id", id, "subscription_id", subscription), ignored -> {});
        return true;
    }

    private record Message(boolean mine, String body, boolean image) {}
    private final class Transcript extends BaseAdapter {
        private final List<Message> rows = new ArrayList<>();
        void add(boolean mine, String body) { rows.add(new Message(mine, body, false)); }
        void render(boolean mine, String body) {
            if (mine) { add(true, body); return; }
            var markers = ReplyImage.MARKER.matcher(body);
            int start = 0;
            while (markers.find()) {
                String before = body.substring(start, markers.start()).trim();
                if (!before.isEmpty()) add(false, before);
                rows.add(new Message(false, markers.group(1), true));
                start = markers.end();
            }
            String after = body.substring(start).trim();
            if (!after.isEmpty()) add(false, after);
        }
        public int getCount() { return rows.size() + (stream.length() == 0 ? 0 : 1); }
        public Message getItem(int i) { return i < rows.size() ? rows.get(i) : new Message(false, stream.toString(), false); }
        public long getItemId(int i) { return i; }
        public int getViewTypeCount() { return 2; }
        public int getItemViewType(int i) { return i < rows.size() && rows.get(i).image ? 1 : 0; }
        public boolean areAllItemsEnabled() { return false; }
        public boolean isEnabled(int i) { return getItemViewType(i) == 1; }
        public View getView(int i, View recycled, ViewGroup parent) {
            if (getItemViewType(i) == 1) {
                String path = getItem(i).body;
                android.widget.Button image = new android.widget.Button(activity);
                image.setAllCaps(false);
                image.setText(activity.getString(R.string.image, path.substring(path.lastIndexOf('/') + 1)));
                image.setOnClickListener(v -> activity.openImage(Room.this, path));
                return image;
            }
            android.widget.LinearLayout v = recycled == null
                    ? (android.widget.LinearLayout)activity.getLayoutInflater().inflate(R.layout.message, parent, false)
                    : (android.widget.LinearLayout)recycled;
            Message message = getItem(i);
            v.setGravity(message.mine ? Gravity.END : Gravity.START);
            TextView speaker = v.findViewById(R.id.speaker);
            speaker.setGravity(message.mine ? Gravity.END : Gravity.START);
            speaker.setText(message.mine ? R.string.me : R.string.app_title);
            TextView content = v.findViewById(R.id.content);
            content.setText(message.body);
            content.setBackgroundResource(message.mine ? R.drawable.input : 0);
            int inset = message.mine ? Math.round(12 * v.getResources().getDisplayMetrics().density) : 0;
            content.setPadding(inset, inset, inset, inset);
            return v;
        }
    }
}

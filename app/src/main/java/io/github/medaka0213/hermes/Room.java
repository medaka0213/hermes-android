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
    private final TextView send, refresh, status, older;
    private final TextView linkState, taskState;
    private final View linkDot, taskDot;
    private final Transcript transcript = new Transcript();
    private final StringBuilder stream = new StringBuilder();
    private record Delta(long seq, String epoch, String text) {}
    private final List<Delta> refreshDeltas = new ArrayList<>();
    private boolean online = true, attached, running, loading, submitting, dirty, left;
    private boolean failed, uncertain, waiting;
    private long failedSequence = -2;
    private String prompt = "";
    private String messageDraft = "";
    private JSONObject approval;
    private String location;
    private android.app.AlertDialog review;
    private final View reviewButton;
    private long generation;
    private long sequence;
    private String epoch;

    Room(ChatActivity activity, Rpc rpc, Runnable reconnect, JSONObject snapshot, String title) {
        this(activity, rpc, reconnect, text(snapshot, "session_id"), title);
        apply(snapshot);
    }

    Room(ChatActivity activity, Rpc rpc, Runnable reconnect, String id, String title) {
        this.activity = activity;
        this.rpc = rpc;
        this.reconnect = reconnect;
        this.id = id;
        activity.setContentView(R.layout.thread);
        messages = activity.findViewById(R.id.messages);
        messages.setAdapter(transcript);
        draft = activity.findViewById(R.id.draft);
        send = activity.findViewById(R.id.send);
        older = activity.findViewById(R.id.older);
        older.setOnClickListener(v -> {
            if (!attached || !online || paging || loading || cursor.isEmpty()) return;
            fetchPage(null, cursor, TOOL_ONLY_SKIPS);
        });
        refresh = activity.findViewById(R.id.refresh);
        status = activity.findViewById(R.id.status);
        linkState = activity.findViewById(R.id.link_state);
        taskState = activity.findViewById(R.id.task_state);
        linkDot = activity.findViewById(R.id.link_dot);
        taskDot = activity.findViewById(R.id.task_dot);
        ((TextView)activity.findViewById(R.id.heading)).setText(title);
        activity.findViewById(R.id.up).setOnClickListener(v -> activity.leaveRoom());
        refresh.setOnClickListener(v -> {
            if (online) sync();
            else { loading = true; controls(R.string.loading); reconnect.run(); }
        });
        reviewButton = activity.findViewById(R.id.review);
        reviewButton.setOnClickListener(v -> review());
        send.setOnClickListener(v -> submit());
    }

    // Request state and a subscription without also transferring model and display histories.
    static JSONObject resume(String id) { return fields("session_id", id, "omit_messages", true); }

    // Small pages: the phone's downlink is slow, so 8 rows keep the first screen near 5 s.
    private static final int PAGE_ROWS = 8;
    // Extra automatic older reads past tool-only pages before the thread is shown.
    private static final int TOOL_ONLY_SKIPS = 2;
    private int pageGeneration;
    private boolean paging;
    private String cursor = "";

    private void latest(JSONObject snap) {
        loading = true;
        loseSubscription();
        subscription = text(snap, "subscription_id");
        controls(R.string.history_wait);
        fetchPage(snap, "", TOOL_ONLY_SKIPS);
    }

    // A snapshot opens/replaces the newest page; a manual read only prepends older rows.
    private void fetchPage(JSONObject snap, String before, int skips) {
        int request = ++pageGeneration;
        paging = true;
        older.setEnabled(false);
        JSONObject params = fields("session_id", id, "order", "latest", "limit", PAGE_ROWS,
                "cursor", before.isEmpty() ? null : before);
        rpc.call("session.transcript", params, page -> {
            if (request != pageGeneration || left || !online) return;
            paging = false;
            boolean initial = snap != null;
            if (initial && dirty) { loading = false; sync(); return; }
            JSONArray rows = page == null ? null : page.optJSONArray("rows");
            // Only a manual older-page read may restart from the latest snapshot. A reset
            // during its automatic tool-row skip would otherwise restart the same read forever.
            boolean reset = !before.isEmpty() && page != null && page.optBoolean("reset");
            if (rows == null || !id.equals(text(page, "session_id")) || (initial && reset)) {
                if (initial) { loading = false; refreshDeltas.clear(); }
                controls(R.string.rpc_failed);
                return;
            }
            if (reset) { sync(); return; }
            String next = text(page, "next_cursor");
            List<Message> visible = renderRows(rows);
            // Don't mistake a page of tool traces for an empty conversation. Bound automatic reads.
            if (visible.isEmpty() && !next.isEmpty() && !next.equals(before) && skips > 0) {
                fetchPage(snap, next, skips - 1);
                return;
            }
            cursor = next.equals(before) ? "" : next;
            if (initial) {
                loading = false;
                apply(snap, visible);
            } else {
                int first = messages.getFirstVisiblePosition();
                View anchor = messages.getChildAt(0);
                int y = anchor == null ? 0 : anchor.getTop() - messages.getPaddingTop();
                transcript.rows.addAll(0, visible);
                transcript.notifyDataSetChanged();
                if (anchor != null) messages.setSelectionFromTop(first + visible.size(), y);
                controls(0);
            }
        });
    }

    static boolean valid(JSONObject snapshot, String expected) {
        String actual = text(snapshot, "session_id");
        return !actual.isEmpty() && (expected.isEmpty() || actual.equals(expected))
                && !text(snapshot, "subscription_id").isEmpty() && snapshot.has("running")
                && snapshot.optJSONArray("prompts") != null;
    }

    private void loseSubscription() {
        attached = false;
        activity.stopViewing(id);
    }

    void apply(JSONObject snap) {
        if (!valid(snap, id)) { loseSubscription(); controls(R.string.rpc_failed); return; }
        // Advance the replay watermark now, but keep the visible reply until history arrives.
        epoch = text(snap, "replay_epoch");
        sequence = snap.optLong("last_sequence", -1);
        refreshDeltas.removeIf(delta -> {
            if (delta.seq < 0) return false;
            if (!epoch.equals(delta.epoch) || delta.seq <= sequence) return true;
            sequence = delta.seq;
            return false;
        });
        if (snap.optBoolean("messages_omitted")) {
            latest(snap);
            return;
        }
        JSONArray rows = snap.optJSONArray("display_messages");
        cursor = "";
        apply(snap, renderRows(rows != null ? rows : snap.optJSONArray("messages")));
    }

    private List<Message> renderRows(JSONArray rows) {
        List<Message> visible = new ArrayList<>();
        if (rows != null) for (int i = 0; i < rows.length(); i++) {
            JSONObject row = rows.optJSONObject(i);
            String role = text(row, "role");
            if ((!role.equals("user") && !role.equals("assistant")) || "hidden".equals(text(row, "display_kind"))) continue;
            String body = text(row, "text");
            if (body.isEmpty()) body = text(row, "content");
            if (!body.trim().isEmpty()) render(visible, role.equals("user"), body);
        }
        return visible;
    }

    private void apply(JSONObject snap, List<Message> visible) {
        attached = true;
        activity.viewing(id);
        subscription = text(snap, "subscription_id");
        running = snap.optBoolean("running") || snap.optJSONArray("pending") != null && snap.optJSONArray("pending").length() > 0;
        long snapSeq = snap.optLong("last_sequence", -1);
        if (running || snapSeq != failedSequence) { failed = false; failedSequence = -2; }
        stream.setLength(0);
        for (Delta delta : refreshDeltas) stream.append(delta.text);
        refreshDeltas.clear();
        transcript.rows.clear();
        transcript.rows.addAll(visible);
        JSONArray prompts = snap.optJSONArray("prompts");
        waiting = prompts.length() > 0;
        String previous = prompt;
        long oldGeneration = generation;
        prompt = "";
        closeReview();
        approval = null;
        location = text(snap.optJSONObject("info"), "cwd");
        if (waiting) {
            JSONObject q = prompts.optJSONObject(0);
            if ("approval".equals(text(q, "kind")) && !text(q, "prompt_id").isEmpty()
                    && q.optLong("execution_generation", -1) >= 0 && !text(q, "command").trim().isEmpty()
                    && !location.trim().isEmpty() && !q.has("edit") && permits(q, "once") && permits(q, "deny")) {
                approval = q;
            }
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

    private static boolean permits(JSONObject q, String choice) {
        JSONArray options = q.optJSONArray("choices");
        if (options == null) return false;
        for (int i = 0; i < options.length(); i++) if (choice.equals(options.optString(i))) return true;
        return false;
    }

    private void closeReview() {
        if (review != null) { review.dismiss(); review = null; }
    }

    private void review() {
        JSONObject current = approval;
        if (current == null || !reviewButton.isEnabled() || left) return;
        closeReview();
        review = new android.app.AlertDialog.Builder(activity).setTitle(R.string.review)
                .setMessage(activity.getString(R.string.review_details, activity.server(), location,
                        text(current, "description"), text(current, "command")))
                .setPositiveButton(R.string.allow_once, (dialog, which) -> decide(current, "once"))
                .setNegativeButton(R.string.deny, (dialog, which) -> decide(current, "deny"))
                .setNeutralButton(android.R.string.cancel, null).create();
        review.getWindow().addFlags(android.view.WindowManager.LayoutParams.FLAG_SECURE);
        review.show();
    }

    private void decide(JSONObject current, String choice) {
        if (left || current != approval || !reviewButton.isEnabled()) return;
        submitting = true;
        controls(R.string.sent_pending);
        rpc.call("approval.respond", fields("session_id", id, "execution_generation", current.optLong("execution_generation"),
                "prompt_id", text(current, "prompt_id"), "choice", choice), result -> {
            submitting = false;
            uncertain = result == null;
            approval = null;
            sync();
        });
    }

    private void controls(int info) {
        boolean idle = !loading && !submitting;
        older.setVisibility(cursor.isEmpty() ? View.GONE : View.VISIBLE);
        older.setEnabled(online && attached && idle && !paging);
        reviewButton.setVisibility(approval == null ? View.GONE : View.VISIBLE);
        reviewButton.setEnabled(approval != null && idle && online && attached);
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
            else if (approval != null) info = R.string.review_current;
            else if (waiting && !question) info = R.string.waiting;
            else if (failed) info = R.string.turn_failed;
            else if (running && !question) info = R.string.active;
            else if (transcript.getCount() == 0) info = cursor.isEmpty() ? R.string.empty_thread : R.string.no_recent;
        }
        status.setText(info == 0 ? "" : activity.getString(info));
        status.setVisibility(info == 0 ? View.GONE : View.VISIBLE);
        if (linkState != null && linkDot != null) {
            linkState.setText(online ? R.string.tel_online : R.string.tel_offline);
            linkState.setTextColor(activity.getColor(online ? R.color.led_green : R.color.signal_vermilion));
            linkDot.setBackgroundResource(online ? R.drawable.led_green : R.drawable.led_signal);
        }
        if (taskState != null && taskDot != null) {
            int label, color, dot;
            if (approval != null) {
                label = R.string.tel_approval; color = R.color.signal_vermilion; dot = R.drawable.led_signal;
            } else if (question || waiting) {
                label = R.string.tel_question; color = R.color.signal_vermilion; dot = R.drawable.led_signal;
            } else if (uncertain || failed) {
                label = R.string.tel_failed; color = R.color.signal_vermilion; dot = R.drawable.led_signal;
            } else if (running || loading || submitting) {
                label = R.string.tel_running; color = R.color.led_green; dot = R.drawable.led_green;
            } else {
                label = R.string.tel_ready; color = R.color.ink_secondary; dot = R.drawable.led_muted;
            }
            taskState.setText(label);
            taskState.setTextColor(activity.getColor(color));
            taskDot.setBackgroundResource(dot);
        }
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
                loseSubscription();
            }
            if (answer || dirty || state.equals("terminal")) sync();
            else controls(accepted ? 0 : R.string.unknown_result);
        });
    }

    private void sync() {
        if (!online || left) return;
        closeReview();
        if (loading || submitting) { dirty = true; return; }
        dirty = false;
        pageGeneration++; // A pending older page belongs to the previous snapshot.
        paging = false;
        loading = true;
        refreshDeltas.clear();
        controls(R.string.sync_chat);
        rpc.call("session.resume", resume(id), snap -> {
            loading = false;
            if (left) {
                String opened = text(snap, "session_id"), sub = text(snap, "subscription_id");
                if (!opened.isEmpty() && !sub.isEmpty())
                    rpc.call("session.detach", fields("session_id", opened, "subscription_id", sub), ignored -> {});
                return;
            }
            // A gap can retire this subscription before its resume reply arrives.
            if (dirty && !attached) { sync(); return; }
            apply(snap);
            if (dirty && attached) sync();
        });
    }

    void event(JSONObject event) {
        if (left || !online || !id.equals(text(event, "session_id"))) return;
        String type = text(event, "type");
        if ("session.replay_gap".equals(type)) {
            loseSubscription();
            sync();
            return;
        }
        long seq = event.optLong("seq", -1);
        if (seq >= 0 && epoch.equals(text(event, "replay_epoch")) && seq <= sequence) return;
        if (seq >= 0) sequence = seq;
        JSONObject payload = event.optJSONObject("payload");
        switch (type) {
            case "message.start" -> {
                failed = false;
                // While loading, running still describes the previous turn, not the pending snapshot.
                if (loading || (!running && !submitting)) sync();
            }
            case "message.delta" -> {
                String part = text(payload, "text");
                if (part.isEmpty() || stream.length() > 128000) return;
                boolean follow = !messages.canScrollVertically(1);
                if (loading)
                    refreshDeltas.add(new Delta(seq, text(event, "replay_epoch"), part));
                stream.append(part);
                transcript.notifyDataSetChanged();
                if (follow) messages.setSelection(transcript.getCount() - 1);
            }
            case "message.complete" -> {
                failed = failed(payload);
                failedSequence = failed ? sequence : -2;
                sync();
            }
            case "clarify.request", "clarify.settled", "approval.request", "approval.settled" -> sync();
            default -> { }
        }
    }

    static boolean failed(JSONObject payload) {
        String state = text(payload, "status");
        String outcome = text(payload, "outcome");
        return "failed".equals(outcome) || "interrupted".equals(outcome) || "cancelled".equals(outcome)
                || "error".equals(state) || "failed".equals(state) || "interrupted".equals(state)
                || "cancelled".equals(state) || !text(payload, "error").isEmpty();
    }

    void offline(int reason) {
        pageGeneration++;
        closeReview();
        if (submitting) uncertain = true;
        loseSubscription();
        refreshDeltas.clear();
        online = submitting = loading = dirty = false;
        controls(uncertain ? R.string.unknown_result : reason);
    }

    void reconnected() {
        online = true;
        loading = false;
        sync();
    }

    String id() { return id; }
    boolean attached() { return attached; }
    boolean editing() { return submitting || draft.length() > 0 || !messageDraft.isEmpty(); }
    void reload() { if (online) sync(); else reconnect.run(); }

    boolean leave() {
        if (submitting) return false;
        closeReview();
        loseSubscription();
        left = true;
        if (online && subscription != null && !subscription.isEmpty())
            rpc.call("session.detach", fields("session_id", id, "subscription_id", subscription), ignored -> {});
        return true;
    }

    private record Message(boolean mine, String body, boolean image) {}
    private static void render(List<Message> rows, boolean mine, String body) {
        if (mine) { rows.add(new Message(true, body, false)); return; }
        var markers = ReplyImage.MARKER.matcher(body);
        int start = 0;
        while (markers.find()) {
            String before = body.substring(start, markers.start()).trim();
            if (!before.isEmpty()) rows.add(new Message(false, before, false));
            rows.add(new Message(false, markers.group(1), true));
            start = markers.end();
        }
        String after = body.substring(start).trim();
        if (!after.isEmpty()) rows.add(new Message(false, after, false));
    }

    private final class Transcript extends BaseAdapter {
        private final List<Message> rows = new ArrayList<>();
        void add(boolean mine, String body) { rows.add(new Message(mine, body, false)); }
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
                image.setBackgroundResource(R.drawable.keycap_secondary);
                image.setTextColor(activity.getColor(R.color.ink_primary));
                image.setTypeface(android.graphics.Typeface.MONOSPACE, android.graphics.Typeface.BOLD);
                image.setTextSize(13);
                int padH = Math.round(14 * activity.getResources().getDisplayMetrics().density);
                image.setPadding(padH, 0, padH, 0);
                image.setMinHeight(Math.round(48 * activity.getResources().getDisplayMetrics().density));
                image.setText(activity.getString(R.string.image, path.substring(path.lastIndexOf('/') + 1)));
                image.setOnClickListener(v -> activity.openImage(Room.this, path));
                return image;
            }
            android.widget.LinearLayout v = recycled == null
                    ? (android.widget.LinearLayout)activity.getLayoutInflater().inflate(R.layout.message, parent, false)
                    : (android.widget.LinearLayout)recycled;
            Message message = getItem(i);
            View bar = v.findViewById(R.id.speaker_bar);
            TextView speaker = v.findViewById(R.id.speaker);
            speaker.setGravity(Gravity.START);
            speaker.setText(message.mine ? R.string.me : R.string.app_title);
            if (bar != null) bar.setBackgroundColor(activity.getColor(message.mine ? R.color.user_header_bg : R.color.panel_header));
            speaker.setTextColor(activity.getColor(message.mine ? R.color.bezel_ink : R.color.ink_secondary));
            TextView content = v.findViewById(R.id.content);
            content.setText(message.body);
            content.setBackgroundColor(message.mine ? 0xFFFFFFFF : activity.getColor(R.color.panel_bg));
            return v;
        }
    }
}

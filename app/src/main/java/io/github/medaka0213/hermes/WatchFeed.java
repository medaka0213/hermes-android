package io.github.medaka0213.hermes;

import android.content.SharedPreferences;
import java.util.Collections;
import java.util.HashMap;
import java.util.HashSet;
import java.util.Map;
import java.util.Set;
import java.util.function.Consumer;
import org.json.JSONArray;
import org.json.JSONObject;
import static io.github.medaka0213.hermes.ChatActivity.text;
import static io.github.medaka0213.hermes.Gateway.fields;

/** Independent, receive-only connection. Discover PC turns on sessions.changed, never poll an open UI. */
final class WatchFeed {
    private final Room.Rpc rpc;
    private final Consumer<JSONObject> deliver;
    private final SharedPreferences cursors;
    private static final class Subscription {
        String token = "", epoch = "";
        long sequence = -1;
        boolean gap;
        final java.util.List<JSONObject> early = new java.util.ArrayList<>();
        int earlyControlCount;
        final StringBuilder streamed = new StringBuilder();

        boolean covers(JSONObject frame) {
            long seq = frame.optLong("seq", -1);
            return seq >= 0 && epoch.equals(text(frame, "replay_epoch")) && seq <= sequence;
        }
    }
    private final Map<String, Subscription> attached = new HashMap<>();
    private static final class Probe { Integer pendingCount; }
    private final Map<String, Probe> replaying = new HashMap<>();
    private Set<String> changed = new HashSet<>(), queued;
    private boolean refreshing, full;
    Consumer<Boolean> onListed = ok -> {};
    java.util.function.BiConsumer<String, String> onTitle = (id, title) -> {};
    java.util.function.BiConsumer<String, String> onFallbackTitle = (id, title) -> {};

    WatchFeed(Room.Rpc rpc, Consumer<JSONObject> deliver, SharedPreferences cursors) {
        this.rpc = rpc;
        this.deliver = deliver;
        this.cursors = cursors;
    }

    // Merge notices until the service's delayed refresh. An unscoped notice (including
    // legacy {}) or the periodic reconciliation must also check for silent failures.
    private void changes(JSONObject payload) {
        JSONArray rows = payload == null ? null : payload.optJSONArray("changes");
        if (rows == null || rows.length() == 0 || payload.optBoolean("full_refresh")) { full = true; return; }
        for (int i = 0; i < rows.length(); i++) {
            JSONObject row = rows.optJSONObject(i);
            if (row == null || row.optBoolean("full_refresh")) { full = true; return; }
            JSONArray ids = row.optJSONArray("session_ids");
            if (ids != null) for (int j = 0; j < ids.length(); j++) changed.add(ids.optString(j));
        }
    }

    void refresh() {
        Set<String> scope = full ? Collections.emptySet() : changed;
        changed = new HashSet<>();
        full = false;
        refresh(scope);
    }

    // A tick must neither inherit nor consume the notices still being debounced.
    void reconcile() { refresh(Collections.emptySet()); }

    private void refresh(Set<String> scope) {
        if (refreshing) {
            // An empty scope means all chats and wins over any queued subset.
            if (queued == null || scope.isEmpty()) queued = scope;
            else if (!queued.isEmpty()) queued.addAll(scope);
            return;
        }
        refreshing = true;
        rpc.call("session.list", fields("scope", "live", "limit", 200), page -> {
            JSONArray rows = page == null ? null : page.optJSONArray("sessions");
            onListed.accept(rows != null);
            if (rows == null) { finishRefresh(); return; }
            boolean cold = !cursors.getBoolean("ready", false);
            var update = cursors.edit().putBoolean("ready", true);
            for (int i = 0; i < rows.length(); i++) {
                JSONObject row = rows.optJSONObject(i);
                String id = text(row, "session_id");
                if (id.isEmpty()) continue;
                String title = text(row, "title");
                if (!title.isEmpty()) onTitle.accept(id, title);
                else {
                    String preview = text(row, "preview");
                    if (!preview.isEmpty()) onFallbackTitle.accept(id, preview);
                }
                String key = "sid:" + id;
                int count = row.optInt("message_count", 0);
                if (row.optBoolean("running")) {
                    update.putInt(key, -1);
                    if (!attached.containsKey(id)) watch(id);
                } else {
                    if (attached.containsKey(id) && !attached.get(id).token.isEmpty()) detach(id);
                    if (cold) update.putInt(key, count);
                    boolean unchanged = cold || cursors.getInt(key, -2) == count;
                    // A failed turn need not append a row, even in a chat with history.
                    if (!unchanged || cold || scope.isEmpty() || scope.contains(id))
                        recover(id, count, unchanged);
                }
            }
            update.apply();
            finishRefresh();
        });
    }

    private void finishRefresh() {
        refreshing = false;
        Set<String> next = queued;
        queued = null;
        if (next != null) refresh(next);
    }

    // session.list has no event watermark. For each existing idle chat, first establish a
    // silent baseline; on subsequent checks request only events after that cursor.
    private void recover(String id, int count, boolean unchanged) {
        if (attached.containsKey(id)) return;
        Probe probe = new Probe();
        Probe active = replaying.putIfAbsent(id, probe);
        if (active != null) { active.pendingCount = count; return; }
        String previous = cursors.getString("epoch:" + id, "");
        long seq = cursors.getLong("seq:" + id, 0);
        boolean incremental = (unchanged || count == 0) && !previous.isEmpty();
        JSONObject params = incremental ? fields("session_id", id, "replay_epoch", previous, "last_sequence", seq)
                : fields("session_id", id);
        rpc.call("session.events.since", params, head -> {
            if (replaying.get(id) != probe) return;
            String epoch = text(head, "replay_epoch");
            long end = head == null ? -1 : head.optLong("latest_seq", -1);
            if (epoch.isEmpty() || end < 0) { finishProbe(id, probe); return; }
            long after = epoch.equals(previous) ? seq : 0;
            JSONObject raced = tipFailure(head == null ? null : head.optJSONArray("events"), end);
            if (end == after || unchanged && previous.isEmpty() && (head.optBoolean("snapshot_required") || head.has("events"))) {
                if (raced != null) deliver.accept(raced);
                remember(id, count, epoch, end);
            } else if (unchanged && previous.isEmpty()) {
                rpc.call("session.events.since", fields("session_id", id, "last_sequence", Math.max(after, end - 48),
                        "replay_epoch", epoch), page -> {
                    if (replaying.get(id) != probe) return;
                    JSONObject tip = tipFailure(page == null ? null : page.optJSONArray("events"), end);
                    if (tip != null) deliver.accept(tip);
                    remember(id, count, epoch, end);
                    finishProbe(id, probe);
                });
                return;
            } else if (incremental && epoch.equals(previous) && !head.optBoolean("snapshot_required")) {
                replay(id, count, epoch, end, head);
            } else {
                // New chat, changed transcript or expired cursor: bound the replay in the current epoch.
                rpc.call("session.events.since", fields("session_id", id, "last_sequence", Math.max(after, end - 48),
                        "replay_epoch", epoch), page -> {
                    if (replaying.get(id) != probe) return;
                    replay(id, count, epoch, end, page);
                    finishProbe(id, probe);
                });
                return;
            }
            finishProbe(id, probe);
        });
    }

    // Coalesce later checks, but start them only after the earlier cursor has been saved.
    private void finishProbe(String id, Probe probe) {
        if (!replaying.remove(id, probe) || probe.pendingCount == null) return;
        int count = probe.pendingCount;
        recover(id, count, cursors.getInt("sid:" + id, -2) == count);
    }

    private void replay(String id, int count, String epoch, long end, JSONObject page) {
        if (page == null || page.optBoolean("snapshot_required")) return;
        JSONArray frames = page.optJSONArray("events");
        if (frames == null) return;
        for (int i = frames.length() - 1; i >= 0; --i) {
            JSONObject event = frames.optJSONObject(i);
            if (!id.equals(text(event, "session_id"))) continue;
            if ("message.start".equals(text(event, "type"))) return;
            if ("message.complete".equals(text(event, "type"))) {
                deliver.accept(event);
                break;
            }
        }
        remember(id, count, epoch, page.optLong("latest_seq", end));
    }

    private static JSONObject tipFailure(JSONArray frames, long end) {
        if (frames == null) return null;
        for (int i = frames.length() - 1; i >= 0; --i) {
            JSONObject event = frames.optJSONObject(i);
            if (event == null || event.optLong("seq", -1) != end || !"message.complete".equals(text(event, "type"))) continue;
            return Room.failed(event.optJSONObject("payload")) ? event : null;
        }
        return null;
    }

    private void remember(String id, int count, String epoch, long seq) {
        cursors.edit().putInt("sid:" + id, count).putString("epoch:" + id, epoch).putLong("seq:" + id, seq).apply();
    }

    private void watch(String id) {
        replaying.remove(id); // An older idle probe must not rewind a live completion, even after detach.
        Subscription sub = new Subscription();
        attached.put(id, sub);
        rpc.call("session.resume", fields("session_id", id, "omit_messages", true), snapshot -> {
            if (attached.get(id) != sub) return;
            if (sub.gap) { watch(id); return; }
            if (!Room.valid(snapshot, id)) { attached.remove(id); return; }
            sub.token = text(snapshot, "subscription_id");
            sub.epoch = text(snapshot, "replay_epoch");
            sub.sequence = snapshot.optLong("last_sequence", -1);
            String snapTitle = text(snapshot, "title");
            if (snapTitle.isEmpty()) snapTitle = text(snapshot.optJSONObject("info"), "title");
            if (!snapTitle.isEmpty()) onTitle.accept(id, snapTitle);
            // Fanout starts before the RPC reply. Only a newer alert supersedes the
            // snapshot; by now we also have the right token to detach on completion.
            java.util.List<JSONObject> early = new java.util.ArrayList<>(sub.early);
            sub.early.clear();
            sub.earlyControlCount = 0;
            JSONArray prompts = snapshot.optJSONArray("prompts");
            for (int i = 0; i < prompts.length(); i++) {
                JSONObject prompt = prompts.optJSONObject(i);
                deliver.accept(fields("session_id", id, "type", text(prompt, "kind") + ".request", "payload", prompt,
                        "seq", sub.sequence, "replay_epoch", sub.epoch));
            }
            boolean newerActive = false;
            for (JSONObject frame : early) {
                if (sub.covers(frame)) continue;
                String t = text(frame, "type");
                if ("approval.request".equals(t) || "clarify.request".equals(t)) newerActive = true;
                else if ("message.complete".equals(t)) newerActive = false;
                event(frame);
            }
            if (!snapshot.optBoolean("running") && !newerActive && attached.get(id) == sub) {
                detach(id);
                recover(id, snapshot.optInt("message_count", -1), false);
            }
        });
    }

    private void detach(String id) {
        Subscription sub = attached.remove(id);
        if (sub != null && !sub.token.isEmpty()) rpc.call("session.detach", fields("session_id", id,
                "subscription_id", sub.token), ignored -> {});
    }

    void event(JSONObject event) {
        String type = text(event, "type");
        if ("sessions.changed".equals(type)) { changes(event.optJSONObject("payload")); return; }
        String id = text(event, "session_id");
        Subscription sub = attached.get(id);
        if ("session.info".equals(type) && !id.isEmpty()) {
            String t = text(event.optJSONObject("payload"), "title");
            if (t.isEmpty()) return;
            if (sub == null) { onTitle.accept(id, t); return; }
            if (sub.token.isEmpty()) { sub.early.add(event); return; }
            if (sub.covers(event)) return;
            long seq = event.optLong("seq", -1);
            String epoch = text(event, "replay_epoch");
            if (seq >= 0) { sub.sequence = seq; sub.epoch = epoch; }
            onTitle.accept(id, t);
            return;
        }
        if (sub == null) return;
        // Overflow already retired the server subscription. Only resume can restore it.
        if ("session.replay_gap".equals(type)) {
            if (sub.token.isEmpty()) sub.gap = true;
            else watch(id);
            return;
        }
        if (sub.token.isEmpty()) {
            if ("message.complete".equals(type) || type.startsWith("approval.") || type.startsWith("clarify.")) {
                if (sub.earlyControlCount >= 16) {
                    for (int i = 0; i < sub.early.size(); i++) {
                        String et = text(sub.early.get(i), "type");
                        if ("message.complete".equals(et) || et.startsWith("approval.") || et.startsWith("clarify.")) {
                            sub.early.remove(i);
                            sub.earlyControlCount--;
                            break;
                        }
                    }
                }
                sub.early.add(event);
                sub.earlyControlCount++;
            } else if ("message.start".equals(type)) {
                sub.early.removeIf(f -> {
                    String et = text(f, "type");
                    return "message.start".equals(et) || "message.delta".equals(et);
                });
                sub.early.add(event);
            } else if ("message.delta".equals(type)) {
                String chunk = text(event.optJSONObject("payload"), "text");
                if (!chunk.isEmpty()) sub.early.add(event);
            }
            return;
        }
        if (sub.covers(event)) return;
        long seq = event.optLong("seq", -1);
        String epoch = text(event, "replay_epoch");
        if (seq >= 0) { sub.sequence = seq; sub.epoch = epoch; }
        if ("message.start".equals(type)) {
            sub.streamed.setLength(0);
        } else if ("message.delta".equals(type)) {
            String chunk = text(event.optJSONObject("payload"), "text");
            int remaining = 600 - sub.streamed.length();
            if (!chunk.isEmpty() && remaining > 0) {
                sub.streamed.append(chunk, 0, Math.min(chunk.length(), remaining));
            }
        }
        JSONObject toDeliver = event;
        if ("message.complete".equals(type) && sub.streamed.length() > 0) {
            JSONObject payload = event.optJSONObject("payload");
            if (payload != null && text(payload, "text").isEmpty() && text(payload, "rendered").isEmpty()) {
                try {
                    JSONObject copyEvent = new JSONObject(event.toString());
                    JSONObject copyPayload = copyEvent.optJSONObject("payload");
                    if (copyPayload != null) copyPayload.put("text", sub.streamed.toString());
                    toDeliver = copyEvent;
                } catch (org.json.JSONException ignored) {}
            }
        }
        deliver.accept(toDeliver);
        if ("message.complete".equals(type)) {
            sub.streamed.setLength(0);
            if (!epoch.isEmpty() && seq >= 0) remember(id, -1, epoch, seq);
            detach(id);
        }
    }
}
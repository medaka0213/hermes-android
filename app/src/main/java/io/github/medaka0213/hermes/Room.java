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
    private final TextView modelBtn, effortBtn, cwdBtn, stopBtn, attachBtn;
    private final View attachmentsBar;
    private final android.widget.LinearLayout attachmentsList;
    private final Transcript transcript = new Transcript();
    private final StringBuilder stream = new StringBuilder();
    private record Delta(long seq, String epoch, String text) {}
    private record Attachment(String path, String name) {}
    private final List<Delta> refreshDeltas = new ArrayList<>();
    private final List<Attachment> attachments = new ArrayList<>();
    private final java.util.Map<String, android.graphics.Bitmap> mediaCache = new java.util.HashMap<>();
    private final java.util.Set<String> mediaPending = new java.util.HashSet<>();
    private final java.util.Set<String> mediaFailed = new java.util.HashSet<>();
    private boolean online = true, attached, running, loading, submitting, dirty, left;
    private boolean failed, uncertain, waiting, stopping, attaching;
    private long failedSequence = -2;
    private String prompt = "";
    private String messageDraft = "";
    private JSONObject approval;
    private String location = "", branch = "", projectName = "", modelName = "", effortName = "";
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
            fetchPage(null, cursor, MANUAL_TOOL_SKIPS);
        });
        refresh = activity.findViewById(R.id.refresh);
        status = activity.findViewById(R.id.status);
        linkState = activity.findViewById(R.id.link_state);
        taskState = activity.findViewById(R.id.task_state);
        linkDot = activity.findViewById(R.id.link_dot);
        taskDot = activity.findViewById(R.id.task_dot);
        modelBtn = activity.findViewById(R.id.model_btn);
        effortBtn = activity.findViewById(R.id.effort_btn);
        cwdBtn = activity.findViewById(R.id.cwd_btn);
        stopBtn = activity.findViewById(R.id.stop);
        attachBtn = activity.findViewById(R.id.attach);
        attachmentsBar = activity.findViewById(R.id.attachments_bar);
        attachmentsList = activity.findViewById(R.id.attachments_list);
        ((TextView)activity.findViewById(R.id.heading)).setText(title);
        activity.findViewById(R.id.up).setOnClickListener(v -> activity.leaveRoom());
        refresh.setOnClickListener(v -> {
            if (online) sync();
            else { loading = true; controls(R.string.loading); reconnect.run(); }
        });
        reviewButton = activity.findViewById(R.id.review);
        reviewButton.setOnClickListener(v -> review());
        if (modelBtn != null) modelBtn.setOnClickListener(v -> pickModel());
        if (effortBtn != null) effortBtn.setOnClickListener(v -> pickEffort());
        if (cwdBtn != null) cwdBtn.setOnClickListener(v -> pickFolder());
        if (stopBtn != null) stopBtn.setOnClickListener(v -> interrupt());
        if (attachBtn != null) attachBtn.setOnClickListener(v -> activity.pickImage(this));
        send.setOnClickListener(v -> submit());
    }

    // Request state and a subscription without also transferring model and display histories.
    static JSONObject resume(String id) { return fields("session_id", id, "omit_messages", true); }

    // Small pages: the phone's downlink is slow, so 8 rows keep the first screen near 5 s.
    private static final int PAGE_ROWS = 8;
    // Extra automatic older reads past tool-only pages before the thread is shown.
    private static final int TOOL_ONLY_SKIPS = 2;
    // Manual "Show earlier messages" digs deeper past long tool-call chains.
    private static final int MANUAL_TOOL_SKIPS = 8;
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
        if (snap == null) older.setText(R.string.history_wait);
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
                controls(visible.isEmpty() && !cursor.isEmpty() ? R.string.tool_only_range : 0);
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
            String body = extractBody(row);
            if (!body.trim().isEmpty()) render(visible, role.equals("user"), body);
        }
        return visible;
    }

    static String extractBody(JSONObject row) {
        if (row == null) return "";
        String body = text(row, "text");
        if (!body.isEmpty()) return body;
        body = text(row, "content");
        if (!body.isEmpty()) return body;
        JSONArray parts = row.optJSONArray("content");
        if (parts == null) return "";
        StringBuilder out = new StringBuilder();
        for (int i = 0; i < parts.length(); i++) {
            JSONObject part = parts.optJSONObject(i);
            if (part == null) continue;
            String chunk = text(part, "text");
            if (chunk.isEmpty()) continue;
            if (out.length() > 0) out.append('\n');
            out.append(chunk);
        }
        return out.toString();
    }

    private void apply(JSONObject snap, List<Message> visible) {
        attached = true;
        activity.viewing(id);
        subscription = text(snap, "subscription_id");
        running = snap.optBoolean("running") || snap.optJSONArray("pending") != null && snap.optJSONArray("pending").length() > 0;
        if (!running) stopping = false;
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
        applyInfo(snap.optJSONObject("info"));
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

    private void applyInfo(JSONObject info) {
        if (info == null) return;
        String cwd = text(info, "cwd");
        if (!cwd.isEmpty()) location = cwd;
        String b = text(info, "branch");
        if (!b.isEmpty()) branch = b;
        JSONObject proj = info.optJSONObject("project");
        String pn = text(proj, "name");
        if (!pn.isEmpty()) projectName = pn;
        String m = text(info, "model");
        if (!m.isEmpty()) modelName = m;
        if (info.has("reasoning_effort")) effortName = text(info, "reasoning_effort");
        updateControlChips();
    }

    private void updateControlChips() {
        if (modelBtn != null) {
            String shortModel = modelName.isEmpty() ? activity.getString(R.string.tel_model)
                    : shortModelName(modelName);
            modelBtn.setText(shortModel);
        }
        if (effortBtn != null) {
            String label = effortName.isEmpty() ? activity.getString(R.string.effort_auto) : effortName;
            effortBtn.setText(activity.getString(R.string.tel_effort) + ":" + label);
        }
        if (cwdBtn != null) {
            String dir = !projectName.isEmpty() ? projectName : ChatActivity.shortPath(location);
            if (dir.isEmpty()) cwdBtn.setText(R.string.tel_project);
            else cwdBtn.setText(branch.isEmpty() ? dir : dir + "@" + branch);
        }
    }

    static String shortModelName(String model) {
        if (model == null || model.isEmpty()) return "";
        int slash = model.lastIndexOf('/');
        String s = slash >= 0 ? model.substring(slash + 1) : model;
        return s.length() > 24 ? s.substring(0, 23) + "…" : s;
    }

    private void pickModel() {
        if (left || !online || !attached || loading || submitting) return;
        rpc.call("model.options", fields("session_id", id), result -> {
            if (left || activity.isFinishing() || activity.isDestroyed()) return;
            JSONArray providers = result == null ? null : result.optJSONArray("providers");
            List<String> values = new ArrayList<>();
            List<String> labels = new ArrayList<>();
            String active = text(result, "model");
            if (!active.isEmpty()) modelName = active;
            if (providers != null) {
                for (int i = 0; i < providers.length(); i++) {
                    JSONObject p = providers.optJSONObject(i);
                    if (p == null) continue;
                    if (p.has("authenticated") && !p.optBoolean("authenticated", true) && !p.optBoolean("is_current")) continue;
                    String pName = text(p, "name");
                    if (pName.isEmpty()) pName = text(p, "slug");
                    JSONArray models = p.optJSONArray("models");
                    if (models == null) continue;
                    for (int j = 0; j < models.length(); j++) {
                        String m = models.optString(j, "");
                        if (m.isEmpty() || values.contains(m)) continue;
                        values.add(m);
                        String prefix = m.equals(modelName) ? "● " : "   ";
                        labels.add(prefix + m + (pName.isEmpty() ? "" : " [" + pName + "]"));
                    }
                }
            }
            if (values.isEmpty()) {
                android.widget.Toast.makeText(activity, R.string.no_models, android.widget.Toast.LENGTH_SHORT).show();
                return;
            }
            var dialog = new android.app.AlertDialog.Builder(activity)
                    .setTitle(R.string.choose_model)
                    .setItems(labels.toArray(new String[0]), (d, which) -> setModel(values.get(which), false))
                    .setNegativeButton(android.R.string.cancel, null).create();
            dialog.getWindow().addFlags(android.view.WindowManager.LayoutParams.FLAG_SECURE);
            dialog.show();
        });
    }

    private void setModel(String chosen, boolean confirmed) {
        if (left || !online || !attached) return;
        JSONObject params = fields("key", "model", "value", chosen, "session_id", id);
        if (confirmed) {
            try { params.put("confirm_expensive_model", true); } catch (org.json.JSONException ignored) {}
        }
        rpc.call("config.set", params, result -> {
            if (left || activity.isFinishing() || activity.isDestroyed()) return;
            if (result == null) {
                android.widget.Toast.makeText(activity, R.string.model_failed, android.widget.Toast.LENGTH_SHORT).show();
                return;
            }
            if (result.optBoolean("confirm_required")) {
                String msg = text(result, "confirm_message");
                if (msg.isEmpty()) msg = chosen;
                var dlg = new android.app.AlertDialog.Builder(activity)
                        .setTitle(R.string.confirm_model)
                        .setMessage(msg)
                        .setPositiveButton(android.R.string.ok, (d, w) -> setModel(chosen, true))
                        .setNegativeButton(android.R.string.cancel, null).create();
                dlg.getWindow().addFlags(android.view.WindowManager.LayoutParams.FLAG_SECURE);
                dlg.show();
                return;
            }
            String applied = text(result, "value");
            modelName = applied.isEmpty() ? chosen : applied;
            updateControlChips();
            android.widget.Toast.makeText(activity, activity.getString(R.string.model_updated, shortModelName(modelName)),
                    android.widget.Toast.LENGTH_SHORT).show();
        });
    }

    private void pickEffort() {
        if (left || !online || !attached || loading || submitting) return;
        String[] values = new String[]{"default", "off", "low", "medium", "high", "xhigh"};
        String[] labels = new String[values.length];
        String current = effortName.isEmpty() ? "default" : effortName;
        for (int i = 0; i < values.length; i++) {
            String name = values[i].equals("default") ? activity.getString(R.string.effort_auto) : values[i];
            labels[i] = (values[i].equals(current) ? "● " : "   ") + name;
        }
        var dialog = new android.app.AlertDialog.Builder(activity)
                .setTitle(R.string.choose_effort)
                .setItems(labels, (d, which) -> {
                    String level = values[which];
                    rpc.call("config.set", fields("key", "reasoning", "value", level, "session_id", id, "scope", "session"),
                            result -> {
                                if (left || activity.isFinishing() || activity.isDestroyed()) return;
                                if (result == null) {
                                    android.widget.Toast.makeText(activity, R.string.model_failed, android.widget.Toast.LENGTH_SHORT).show();
                                    return;
                                }
                                String applied = text(result, "value");
                                effortName = "default".equals(level) ? "" : (applied.isEmpty() ? level : applied);
                                updateControlChips();
                                android.widget.Toast.makeText(activity,
                                        activity.getString(R.string.effort_updated,
                                                effortName.isEmpty() ? activity.getString(R.string.effort_auto) : effortName),
                                        android.widget.Toast.LENGTH_SHORT).show();
                            });
                })
                .setNegativeButton(android.R.string.cancel, null).create();
        dialog.getWindow().addFlags(android.view.WindowManager.LayoutParams.FLAG_SECURE);
        dialog.show();
    }

    private void pickFolder() {
        if (left || !online || !attached || loading || submitting || running) return;
        rpc.call("projects.list", fields(), result -> {
            if (left || activity.isFinishing() || activity.isDestroyed()) return;
            JSONArray projects = result == null ? null : result.optJSONArray("projects");
            List<String> paths = new ArrayList<>();
            List<String> names = new ArrayList<>();
            List<String> labels = new ArrayList<>();
            if (projects != null) {
                for (int i = 0; i < projects.length(); i++) {
                    JSONObject p = projects.optJSONObject(i);
                    if (p == null || p.optBoolean("archived")) continue;
                    String pName = text(p, "name");
                    for (String dir : ChatActivity.extractFolders(p)) {
                        if (paths.contains(dir)) continue;
                        paths.add(dir);
                        names.add(pName);
                        String prefix = dir.equals(location) ? "● " : "   ";
                        labels.add(prefix + pName + " (" + dir + ")");
                    }
                }
            }
            if (paths.isEmpty()) {
                android.widget.Toast.makeText(activity, R.string.no_projects, android.widget.Toast.LENGTH_SHORT).show();
                return;
            }
            var dialog = new android.app.AlertDialog.Builder(activity)
                    .setTitle(R.string.choose_folder)
                    .setItems(labels.toArray(new String[0]), (d, which) -> {
                        String chosenPath = paths.get(which);
                        String chosenName = names.get(which);
                        rpc.call("session.cwd.set", fields("session_id", id, "cwd", chosenPath), res -> {
                            if (left || activity.isFinishing() || activity.isDestroyed()) return;
                            if (res == null) {
                                android.widget.Toast.makeText(activity, R.string.folder_failed, android.widget.Toast.LENGTH_SHORT).show();
                                return;
                            }
                            location = chosenPath;
                            projectName = chosenName;
                            branch = "";
                            updateControlChips();
                            android.widget.Toast.makeText(activity, activity.getString(R.string.folder_updated,
                                    ChatActivity.shortPath(chosenPath)), android.widget.Toast.LENGTH_SHORT).show();
                        });
                    })
                    .setNegativeButton(android.R.string.cancel, null).create();
            dialog.getWindow().addFlags(android.view.WindowManager.LayoutParams.FLAG_SECURE);
            dialog.show();
        });
    }

    private void interrupt() {
        if (left || !online || !attached || !running || stopping) return;
        stopping = true;
        controls(R.string.stopping);
        rpc.call("session.interrupt", fields("session_id", id), result -> {
            if (left) return;
            if (result == null) {
                stopping = false;
                controls(R.string.stop_failed);
                return;
            }
            sync();
        });
    }

    void attaching(boolean active) {
        attaching = active;
        controls(active ? R.string.attaching_image : 0);
    }

    void attachImage(String filename, String contentBase64) {
        if (left || !online || !attached) { attaching(false); return; }
        attaching = true;
        controls(R.string.attaching_image);
        rpc.call("image.attach_bytes", fields("session_id", id, "content_base64", contentBase64,
                "filename", filename == null || filename.isEmpty() ? "photo.jpg" : filename), result -> {
            attaching = false;
            if (left) return;
            if (result == null || !result.optBoolean("attached")) {
                controls(R.string.attach_failed);
                return;
            }
            String path = text(result, "path");
            String name = text(result, "name");
            if (name.isEmpty()) name = ChatActivity.shortPath(path);
            if (!path.isEmpty()) attachments.add(new Attachment(path, name.isEmpty() ? "image.jpg" : name));
            renderAttachments();
            controls(0);
        });
    }

    private void detachImage(Attachment item) {
        if (left || !online || !attached) return;
        rpc.call("image.detach", fields("session_id", id, "path", item.path), result -> {
            if (left) return;
            attachments.remove(item);
            renderAttachments();
            controls(0);
        });
    }

    private void renderAttachments() {
        if (attachmentsBar == null || attachmentsList == null) return;
        attachmentsList.removeAllViews();
        attachmentsBar.setVisibility(attachments.isEmpty() ? View.GONE : View.VISIBLE);
        int gap = Math.round(6 * activity.getResources().getDisplayMetrics().density);
        int padH = Math.round(10 * activity.getResources().getDisplayMetrics().density);
        int minH = Math.round(40 * activity.getResources().getDisplayMetrics().density);
        for (Attachment item : attachments) {
            android.widget.Button chip = new android.widget.Button(activity);
            chip.setAllCaps(false);
            chip.setBackgroundResource(R.drawable.keycap_secondary);
            chip.setTextColor(activity.getColor(R.color.ink_primary));
            chip.setTypeface(android.graphics.Typeface.MONOSPACE, android.graphics.Typeface.BOLD);
            chip.setTextSize(11);
            chip.setPadding(padH, 0, padH, 0);
            chip.setMinHeight(minH);
            chip.setText("IMG: " + item.name + "  ×");
            chip.setContentDescription(activity.getString(R.string.attach_remove, item.name));
            chip.setOnClickListener(v -> detachImage(item));
            android.widget.LinearLayout.LayoutParams lp = new android.widget.LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
            lp.rightMargin = gap;
            attachmentsList.addView(chip, lp);
        }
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
        boolean idle = !loading && !submitting && !attaching;
        older.setVisibility(cursor.isEmpty() ? View.GONE : View.VISIBLE);
        older.setEnabled(online && attached && idle && !paging);
        older.setText(paging ? R.string.history_wait : R.string.older);
        reviewButton.setVisibility(approval == null ? View.GONE : View.VISIBLE);
        reviewButton.setEnabled(approval != null && idle && online && attached);
        boolean question = !prompt.isEmpty();
        refresh.setEnabled(idle);
        refresh.setText(online ? R.string.refresh : R.string.reconnect);
        if (modelBtn != null) modelBtn.setEnabled(idle && online && attached);
        if (effortBtn != null) effortBtn.setEnabled(idle && online && attached);
        if (cwdBtn != null) cwdBtn.setEnabled(idle && online && attached && !running);
        if (stopBtn != null) {
            stopBtn.setVisibility(running && online && attached ? View.VISIBLE : View.GONE);
            stopBtn.setEnabled(running && online && attached && !stopping);
            stopBtn.setText(stopping ? R.string.stopping : R.string.stop);
        }
        if (attachBtn != null) {
            attachBtn.setEnabled(idle && online && attached && !question && !waiting && !running);
            attachBtn.setAlpha(attachBtn.isEnabled() ? 1 : 0.45f);
        }
        send.setEnabled(idle && online && attached && (question || !waiting && !running));
        send.setAlpha(send.isEnabled() ? 1 : 0.5f);
        send.setText(question ? R.string.reply : R.string.send);
        draft.setHint(question ? R.string.answer_hint : R.string.message_hint);
        draft.setEnabled(!submitting && (!waiting || question));
        if (info == 0) {
            if (uncertain) info = R.string.unknown_result;
            else if (stopping) info = R.string.stopping;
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
            if (stopping) {
                label = R.string.tel_stopping; color = R.color.signal_vermilion; dot = R.drawable.led_signal;
            } else if (approval != null) {
                label = R.string.tel_approval; color = R.color.signal_vermilion; dot = R.drawable.led_signal;
            } else if (question || waiting) {
                label = R.string.tel_question; color = R.color.signal_vermilion; dot = R.drawable.led_signal;
            } else if (uncertain || failed) {
                label = R.string.tel_failed; color = R.color.signal_vermilion; dot = R.drawable.led_signal;
            } else if (running || loading || submitting || attaching) {
                label = R.string.tel_running; color = R.color.led_green; dot = R.drawable.led_green;
            } else {
                label = R.string.tel_ready; color = R.color.ink_secondary; dot = R.drawable.led_muted;
            }
            taskState.setText(label);
            taskState.setTextColor(activity.getColor(color));
            taskDot.setBackgroundResource(dot);
        }
        updateControlChips();
    }

    private void submit() {
        String body = draft.getText().toString();
        boolean answer = !prompt.isEmpty();
        if (left || !send.isEnabled() || (body.trim().isEmpty() && (answer || attachments.isEmpty()))) return;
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
                if (!answer && !attachments.isEmpty()) {
                    attachments.clear();
                    renderAttachments();
                }
                running = true;
                if (!answer && !body.trim().isEmpty()) {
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
                stopping = false;
                failed = failed(payload);
                failedSequence = failed ? sequence : -2;
                sync();
            }
            case "session.info" -> applyInfo(payload);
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
        online = submitting = loading = dirty = stopping = attaching = false;
        controls(uncertain ? R.string.unknown_result : reason);
    }

    void reconnected() {
        online = true;
        loading = false;
        sync();
    }

    String id() { return id; }
    boolean attached() { return attached; }
    boolean editing() { return submitting || attaching || draft.length() > 0 || !messageDraft.isEmpty() || !attachments.isEmpty(); }
    void reload() { if (online) sync(); else reconnect.run(); }

    private void loadInlineMedia(String path, boolean retry) {
        if (left || mediaPending.contains(path) || mediaCache.containsKey(path)) return;
        if (retry) mediaFailed.remove(path);
        mediaPending.add(path);
        if (retry) transcript.notifyDataSetChanged();
        activity.fetchImage(this, path, bitmap -> {
            mediaPending.remove(path);
            if (left) return;
            if (bitmap != null) {
                if (mediaCache.size() >= 16) mediaCache.clear();
                mediaCache.put(path, bitmap);
                mediaFailed.remove(path);
            } else {
                mediaFailed.add(path);
            }
            transcript.notifyDataSetChanged();
        });
    }

    boolean leave() {
        if (submitting) return false;
        closeReview();
        loseSubscription();
        left = true;
        mediaCache.clear();
        mediaPending.clear();
        mediaFailed.clear();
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
                String fileName = path.substring(path.lastIndexOf('/') + 1);
                View card = recycled == null
                        ? activity.getLayoutInflater().inflate(R.layout.media_card, parent, false)
                        : recycled;
                TextView title = card.findViewById(R.id.media_name);
                android.widget.ImageView preview = card.findViewById(R.id.media_preview);
                android.widget.Button action = card.findViewById(R.id.media_action);
                title.setText("MEDIA // " + fileName);
                android.graphics.Bitmap cached = mediaCache.get(path);
                if (cached != null) {
                    preview.setImageBitmap(cached);
                    preview.setVisibility(View.VISIBLE);
                    preview.setOnClickListener(v -> activity.showBitmap(cached));
                    action.setVisibility(View.GONE);
                } else {
                    preview.setImageBitmap(null);
                    preview.setVisibility(View.GONE);
                    action.setVisibility(View.VISIBLE);
                    if (mediaPending.contains(path)) {
                        action.setText(R.string.media_loading);
                        action.setEnabled(false);
                    } else if (mediaFailed.contains(path)) {
                        action.setText(activity.getString(R.string.media_retry, fileName));
                        action.setEnabled(true);
                        action.setOnClickListener(v -> loadInlineMedia(path, true));
                    } else if (activity.canLoadMedia()) {
                        action.setText(R.string.media_loading);
                        action.setEnabled(false);
                        loadInlineMedia(path, false);
                    } else {
                        action.setText(activity.getString(R.string.image, fileName));
                        action.setEnabled(true);
                        action.setOnClickListener(v -> activity.openImage(Room.this, path));
                    }
                }
                return card;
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

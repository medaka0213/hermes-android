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
    private final View jumpBottom;
    private final MarkdownRenderer markdown;
    private final android.os.Handler streamUi = new android.os.Handler(android.os.Looper.getMainLooper());
    private boolean streamFlushScheduled;
    private boolean streamFollowPending;
    private long lastStreamFlushMs;
    private final EditText draft;
    private final TextView send, refresh, status, older;
    private final TextView linkState, taskState;
    private final View linkDot, taskDot;
    private final TextView modelBtn, effortBtn, cwdBtn, usageBtn, rollbackBtn, attachBtn;
    private final TextView controlsToggle, queueBanner, queueBtn, stopCompact;
    private final View controlsStrip, attachmentsBar, completionBar, errorCard, clarifyCard, approvalCard, approvalCodeScroll;
    private final android.widget.LinearLayout attachmentsList, completionList, liveWorkHost, todoHost, clarifyChoices;
    /** Scrolls the panels between the conversation and the composer. */
    private final android.widget.ScrollView dock;
    private String revealedClarify, revealedApproval;
    private final TextView clarifyQuestion, clarifyMultiSend;
    private final TextView approvalTitle, approvalDesc, approvalCwd, approvalCode;
    private final TextView approvalOnce, approvalDeny, approvalMore;
    private final TurnWork liveWork = new TurnWork();
    private boolean liveWorkExpanded;
    private List<TurnWork.TodoItem> todos = new ArrayList<>();
    private final java.util.Map<String, Double> toolDurations = new java.util.HashMap<>();
    private final java.util.Map<String, List<TurnWork.SubagentStep>> turnSubagents = new java.util.HashMap<>();
    private long todoSequence = -1;
    private String todoEpoch = "";
    private boolean todoExpanded;
    private final java.util.Set<TurnWork> expandedWork = new java.util.HashSet<>();
    private JSONObject clarifyPrompt;
    private final java.util.LinkedHashSet<String> clarifySelected = new java.util.LinkedHashSet<>();
    private int approvalQueueTotal;
    private int contextPercent = -1;
    private long revision;
    private int completionGeneration;
    private Runnable pendingCompletion;
    private android.app.AlertDialog auxDialog;
    private final TextView errorTitle, errorBody, errorSwitchModel, errorDetails, errorDismiss;
    private final Transcript transcript = new Transcript();
    private final StringBuilder stream = new StringBuilder();
    private record Delta(long seq, String epoch, String text) {}
    private record Attachment(String path, String name, android.graphics.Bitmap thumb) {}
    record TurnError(String title, String summary, String details, boolean suggestModel) {}
    private final List<Delta> refreshDeltas = new ArrayList<>();
    private final List<Attachment> attachments = new ArrayList<>();
    private final java.util.Map<String, android.graphics.Bitmap> mediaCache = new java.util.HashMap<>();
    private final java.util.Set<String> mediaPending = new java.util.HashSet<>();
    private final java.util.Set<String> mediaFailed = new java.util.HashSet<>();
    private boolean online = true, attached, hasSubscription, running, loading, submitting, dirty, left;
    private boolean failed, uncertain, waiting, stopping, attaching, pickingModel, pickingFolder, steering;
    private int queuedCount;
    private long turnGeneration = -1;
    private long failedSequence = -2;
    private long errorSequence = -2;
    private String errorEpoch = "";
    private TurnError turnError;
    private String prompt = "";
    private String messageDraft = "";
    private JSONObject approval;
    private String location = "", branch = "", projectName = "", modelName = "", effortName = "";
    private android.app.AlertDialog review, errorDialog;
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
        jumpBottom = activity.findViewById(R.id.jump_bottom);
        markdown = new MarkdownRenderer(activity);
        messages.setAdapter(transcript);
        messages.setOnScrollListener(new android.widget.AbsListView.OnScrollListener() {
            @Override public void onScrollStateChanged(android.widget.AbsListView view, int scrollState) {
                userTouchingList = scrollState == android.widget.AbsListView.OnScrollListener.SCROLL_STATE_TOUCH_SCROLL;
                if (userTouchingList) streamFollowPending = false;
                if (scrollState == android.widget.AbsListView.OnScrollListener.SCROLL_STATE_IDLE) {
                    followTail = !view.canScrollVertically(1);
                }
                updateJumpBottom();
            }
            @Override public void onScroll(android.widget.AbsListView view, int first, int visible, int total) {
                updateJumpBottom();
            }
        });
        // Panels and the keyboard resize the list, which would otherwise slide the newest reply out of view.
        messages.addOnLayoutChangeListener((v, x1, y1, x2, y2, oldX1, oldY1, oldX2, oldY2) -> {
            if (followTail && y2 - y1 != oldY2 - oldY1) v.post(() -> {
                if (!left && !userTouchingList && transcript.getCount() > 0) scrollToBottom();
            });
        });
        if (jumpBottom != null) {
            jumpBottom.setOnClickListener(v -> {
                followTail = true;
                userTouchingList = false;
                scrollToBottom();
                jumpBottom.setVisibility(View.GONE);
            });
        }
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
        usageBtn = activity.findViewById(R.id.usage_btn);
        rollbackBtn = activity.findViewById(R.id.rollback_btn);
        controlsToggle = activity.findViewById(R.id.controls_toggle);
        controlsStrip = activity.findViewById(R.id.controls_strip);
        queueBanner = activity.findViewById(R.id.queue_banner);
        queueBtn = activity.findViewById(R.id.queue_btn);
        stopCompact = activity.findViewById(R.id.stop_compact);
        attachBtn = activity.findViewById(R.id.attach);
        attachmentsBar = activity.findViewById(R.id.attachments_bar);
        attachmentsList = activity.findViewById(R.id.attachments_list);
        completionBar = activity.findViewById(R.id.completion_bar);
        completionList = activity.findViewById(R.id.completion_list);
        liveWorkHost = activity.findViewById(R.id.live_work_host);
        todoHost = activity.findViewById(R.id.todo_host);
        clarifyCard = activity.findViewById(R.id.clarify_card);
        clarifyQuestion = activity.findViewById(R.id.clarify_question);
        clarifyChoices = activity.findViewById(R.id.clarify_choices);
        clarifyMultiSend = activity.findViewById(R.id.clarify_multi_send);
        dock = activity.findViewById(R.id.dock);
        approvalCard = activity.findViewById(R.id.approval_card);
        approvalTitle = activity.findViewById(R.id.approval_title);
        approvalDesc = activity.findViewById(R.id.approval_desc);
        approvalCwd = activity.findViewById(R.id.approval_cwd);
        approvalCodeScroll = activity.findViewById(R.id.approval_code_scroll);
        approvalCode = activity.findViewById(R.id.approval_code);
        approvalOnce = activity.findViewById(R.id.approval_once);
        approvalDeny = activity.findViewById(R.id.approval_deny);
        approvalMore = activity.findViewById(R.id.approval_more);
        errorCard = activity.findViewById(R.id.error_card);
        errorTitle = activity.findViewById(R.id.error_title);
        errorBody = activity.findViewById(R.id.error_body);
        errorSwitchModel = activity.findViewById(R.id.error_switch_model);
        errorDetails = activity.findViewById(R.id.error_details);
        errorDismiss = activity.findViewById(R.id.error_dismiss);
        ((TextView)activity.findViewById(R.id.heading)).setText(title);
        activity.findViewById(R.id.up).setOnClickListener(v -> activity.leaveRoom());
        refresh.setOnClickListener(v -> {
            if (online) sync();
            else { loading = true; controls(R.string.loading); reconnect.run(); }
        });
        reviewButton = activity.findViewById(R.id.review);
        reviewButton.setOnClickListener(v -> review());
        if (approvalOnce != null) approvalOnce.setOnClickListener(v -> {
            if (approvalPreviewClipped()) review();
            else decide(approval, "once", null);
        });
        if (approvalDeny != null) approvalDeny.setOnClickListener(v -> decide(approval, "deny", null));
        if (approvalMore != null) approvalMore.setOnClickListener(v -> showApprovalMore());
        if (clarifyMultiSend != null) clarifyMultiSend.setOnClickListener(v -> {
            if (!clarifySelected.isEmpty()) submitClarifyAnswer(String.join(", ", clarifySelected));
        });
        if (errorSwitchModel != null) errorSwitchModel.setOnClickListener(v -> pickModel());
        if (errorDetails != null) errorDetails.setOnClickListener(v -> showErrorDetails());
        if (errorDismiss != null) errorDismiss.setOnClickListener(v -> {
            turnError = null;
            errorSequence = -2;
            errorEpoch = "";
            failed = false;
            failedSequence = -2;
            closeErrorDialog();
            controls(0);
        });
        if (controlsToggle != null && controlsStrip != null) {
            controlsToggle.setOnClickListener(v -> {
                boolean show = controlsStrip.getVisibility() != View.VISIBLE;
                controlsStrip.setVisibility(show ? View.VISIBLE : View.GONE);
                updateControlChips();
            });
        }
        if (modelBtn != null) modelBtn.setOnClickListener(v -> pickModel());
        if (effortBtn != null) effortBtn.setOnClickListener(v -> pickEffort());
        if (cwdBtn != null) cwdBtn.setOnClickListener(v -> pickFolder());
        if (usageBtn != null) usageBtn.setOnClickListener(v -> showUsage());
        if (rollbackBtn != null) rollbackBtn.setOnClickListener(v -> showRollback());
        if (queueBtn != null) queueBtn.setOnClickListener(v -> submit(true));
        if (stopCompact != null) stopCompact.setOnClickListener(v -> interrupt());
        if (attachBtn != null) attachBtn.setOnClickListener(v -> activity.pickImage(this));
        send.setOnClickListener(v -> onPrimaryAction());
        draft.addTextChangedListener(new android.text.TextWatcher() {
            @Override public void beforeTextChanged(CharSequence s, int start, int count, int after) {}
            @Override public void onTextChanged(CharSequence s, int start, int before, int count) {}
            @Override public void afterTextChanged(android.text.Editable s) {
                if (!left) {
                    updateComposerButtons();
                    scheduleCompletion(s == null ? "" : s.toString());
                }
            }
        });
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
                if (initial) {
                    loading = false;
                    refreshDeltas.clear();
                    extractPendingApproval(snap);
                }
                controls(R.string.rpc_failed);
                return;
            }
            if (reset) { sync(); return; }
            String next = text(page, "next_cursor");
            TurnWork[] trailing = {new TurnWork()};
            List<Message> visible = renderRows(rows, trailing);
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
                attachEarlierWork(trailing[0]);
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
        hasSubscription = false;
        activity.stopViewing(id);
    }

    private boolean isReviewableApproval(JSONObject q) {
        if (q == null || !"approval".equals(text(q, "kind")) || text(q, "prompt_id").isEmpty()
                || q.optLong("execution_generation", -1) < 0 || location.trim().isEmpty()
                || !permits(q, "once") || !permits(q, "deny")) return false;
        if (q.has("edit")) return !renderEditDiff(q.optJSONObject("edit")).isEmpty();
        return !text(q, "command").trim().isEmpty();
    }

    static String renderEditDiff(JSONObject edit) {
        if (edit == null) return "";
        String diff = text(edit, "diff");
        if (diff.isEmpty()) diff = text(edit, "patch");
        if (diff.isEmpty()) diff = text(edit, "preview");
        if (!diff.trim().isEmpty()) return diff.trim();
        String oldText = text(edit, "old_text");
        String newText = text(edit, "new_text");
        if (!oldText.isEmpty() || !newText.isEmpty()) {
            StringBuilder sb = new StringBuilder();
            if (!oldText.isEmpty()) {
                for (String l : oldText.split("\n")) sb.append("- ").append(l).append('\n');
            }
            if (!newText.isEmpty()) {
                for (String l : newText.split("\n")) sb.append("+ ").append(l).append('\n');
            }
            return sb.toString().trim();
        }
        return "";
    }

    private void extractPendingApproval(JSONObject snap) {
        if (snap == null) return;
        subscription = text(snap, "subscription_id");
        hasSubscription = !subscription.isEmpty();
        applyInfo(snap.optJSONObject("info"));
        closeReview();
        approval = null;
        approvalQueueTotal = 0;
        JSONArray prompts = snap.optJSONArray("prompts");
        if (prompts != null && prompts.length() > 0) {
            for (int i = 0; i < prompts.length(); i++) {
                if ("approval".equals(text(prompts.optJSONObject(i), "kind"))) approvalQueueTotal++;
            }
            JSONObject q = prompts.optJSONObject(0);
            if (isReviewableApproval(q)) approval = q;
        }
    }

    void apply(JSONObject snap) {
        if (!valid(snap, id)) { loseSubscription(); controls(R.string.rpc_failed); return; }
        // Advance the replay watermark now, but keep the visible reply until history arrives.
        epoch = text(snap, "replay_epoch");
        sequence = snap.optLong("last_sequence", -1);
        revision = snap.optLong("revision", revision);
        if (!snap.optBoolean("running")) endLiveWork();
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
        apply(snap, renderRows(rows != null ? rows : snap.optJSONArray("messages"), null));
    }

    /** The first reply already shown continues a turn whose earlier calls arrived with an older page. */
    private void attachEarlierWork(TurnWork earlier) {
        if (earlier.isEmpty()) return;
        for (int k = 0; k < transcript.rows.size(); k++) {
            Message m = transcript.rows.get(k);
            if (m.mine || m.alert > 0) return;
            if (m.image) continue;
            if (m.work != null) {
                earlier.absorb(m.work);
                if (expandedWork.remove(m.work)) expandedWork.add(earlier);
            }
            earlier.restoreLive(toolDurations, turnSubagents);
            transcript.rows.set(k, m.withWork(earlier));
            return;
        }
    }

    /** {@code trailing}, when given, receives the work after the last reply of these rows. */
    private List<Message> renderRows(JSONArray rows, TurnWork[] trailing) {
        List<Message> visible = new ArrayList<>();
        TurnWork pendingWork = new TurnWork();
        if (rows != null) for (int i = 0; i < rows.length(); i++) {
            JSONObject row = rows.optJSONObject(i);
            String role = text(row, "role");
            String kind = text(row, "display_kind");
            if ("hidden".equals(kind)) continue;
            if ("tool".equals(role)) {
                pendingWork.addHistoricalToolRow(row);
                continue;
            }
            if (!role.equals("user") && !role.equals("assistant") && !role.equals("error")) continue;
            if (role.equals("assistant")) pendingWork.addReasoning(row);
            String body = extractBody(row);
            if (body.trim().isEmpty()) {
                if (role.equals("assistant")) pendingWork.addToolCalls(row);
                continue;
            }
            int alert = 0;
            if (!role.equals("user")) {
                if ("error".equals(role) || "error".equals(kind)) alert = 2;
                else if ("interrupted".equals(kind) || "recovery".equals(kind)
                        || body.trim().startsWith("This turn did not complete.")) alert = 1;
            }
            TurnWork attachedWork = (!role.equals("user") && alert == 0 && !pendingWork.isEmpty()) ? pendingWork : null;
            if (attachedWork != null) pendingWork = new TurnWork();
            else if (role.equals("user")) pendingWork = new TurnWork();
            if (attachedWork != null) attachedWork.restoreLive(toolDurations, turnSubagents);
            String ts = formatRowTime(row);
            render(visible, role.equals("user"), body, alert, attachedWork, ts, row.optLong("row_id"));
            if (role.equals("assistant")) pendingWork.addToolCalls(row);
        }
        if (trailing != null) trailing[0] = pendingWork;
        return visible;
    }

    static String formatRowTime(JSONObject row) {
        if (row == null) return "";
        long ms = 0;
        for (String key : new String[]{"timestamp", "created_at", "ts"}) {
            if (!row.has(key) || row.isNull(key)) continue;
            double num = row.optDouble(key, Double.NaN);
            if (!Double.isNaN(num) && num > 0) {
                ms = num > 1_000_000_000_000d ? (long)num : (long)(num * 1000d);
                break;
            }
            String iso = text(row, key);
            if (!iso.isEmpty()) {
                try { ms = java.time.Instant.parse(iso).toEpochMilli(); break; }
                catch (RuntimeException ignored) {}
            }
        }
        return formatResetTime(ms);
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

    private boolean applySnapshotState(JSONObject snap, boolean markViewing, boolean appendClarify) {
        attached = true;
        if (markViewing) activity.viewing(id);
        subscription = text(snap, "subscription_id");
        hasSubscription = !subscription.isEmpty();
        JSONArray pendingArr = snap.optJSONArray("pending");
        queuedCount = pendingArr == null ? 0 : pendingArr.length();
        running = snap.optBoolean("running") || queuedCount > 0;
        long snapGen = snap.optLong("execution_generation", -1);
        if (snapGen >= 0) turnGeneration = snapGen;
        if (!running) {
            stopping = false;
            steering = false;
            liveWork.clear();
            liveWorkExpanded = false;
            renderLiveWork();
        }
        JSONObject todoState = snap.optJSONObject("todo_state");
        // History arrives after the snapshot, so a Todo event shown meanwhile may be newer than it.
        boolean todoStale = todoEpoch.equals(text(snap, "replay_epoch"))
                && snap.optLong("last_sequence", -1) >= 0 && todoSequence > snap.optLong("last_sequence", -1);
        if (todoState != null && !todoStale) {
            todos = TurnWork.parseTodos(todoState.optJSONArray("todos"));
            renderTodos();
        }
        long snapSeq = snap.optLong("last_sequence", -1);
        boolean newerFailed = failed && errorEpoch.equals(epoch)
                && failedSequence >= 0 && snapSeq >= 0 && snapSeq < failedSequence;
        if (!newerFailed && (running || snapSeq != failedSequence)) {
            failed = false;
            failedSequence = -2;
        }
        TurnError snapError = parseError(activity, snap.optJSONObject("inflight"));
        if (snapError == null && (snap.has("error_surface") || snap.has("billing") || !text(snap, "error").isEmpty()))
            snapError = parseError(activity, snap);
        boolean newerError = turnError != null && errorEpoch.equals(epoch)
                && errorSequence >= 0 && snapSeq >= 0 && snapSeq < errorSequence;
        boolean sameError = !running && turnError != null && errorEpoch.equals(epoch) && errorSequence == snapSeq;
        if (newerError) {
            failed = true;
            running = false;
            stopping = false;
        } else if (snapError != null) {
            turnError = snapError;
            errorSequence = snapSeq;
            errorEpoch = epoch;
            failed = true;
            failedSequence = snapSeq;
        } else if (!sameError) {
            turnError = null;
            errorSequence = -2;
            errorEpoch = "";
            closeErrorDialog();
        }
        JSONArray prompts = snap.optJSONArray("prompts");
        waiting = prompts.length() > 0;
        String previous = prompt;
        long oldGeneration = generation;
        prompt = "";
        clarifyPrompt = null;
        closeReview();
        approval = null;
        approvalQueueTotal = 0;
        applyInfo(snap.optJSONObject("info"));
        if (waiting) {
            for (int i = 0; i < prompts.length(); i++) {
                if ("approval".equals(text(prompts.optJSONObject(i), "kind"))) approvalQueueTotal++;
            }
            JSONObject q = prompts.optJSONObject(0);
            if (isReviewableApproval(q)) {
                approval = q;
            }
            if ("clarify".equals(text(q, "kind")) && !text(q, "question").isEmpty() && q.optLong("execution_generation", -1) >= 0) {
                prompt = text(q, "prompt_id");
                generation = q.optLong("execution_generation");
                clarifyPrompt = q;
                if (appendClarify) {
                    transcript.add(false, text(q, "question"));
                }
            }
        }
        boolean changed = !prompt.equals(previous) || !prompt.isEmpty() && oldGeneration != generation;
        boolean staleAnswer = changed && !previous.isEmpty() && draft.length() > 0;
        if (changed) {
            clarifySelected.clear(); // Picks belong to one question.
            if (previous.isEmpty()) messageDraft = draft.getText().toString();
            if (prompt.isEmpty()) {
                draft.setText(messageDraft);
                draft.setSelection(draft.length());
                messageDraft = "";
            } else draft.setText("");
        }
        return staleAnswer;
    }

    private void apply(JSONObject snap, List<Message> visible) {
        stream.setLength(0);
        for (Delta delta : refreshDeltas) stream.append(delta.text);
        refreshDeltas.clear();
        transcript.rows.clear();
        expandedWork.clear();
        transcript.rows.addAll(visible);
        boolean staleAnswer = applySnapshotState(snap, true, true);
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
        applyContextUsage(info.optJSONObject("usage"));
        updateControlChips();
    }

    private void updateControlChips() {
        if (modelBtn != null) {
            if (pickingModel) modelBtn.setText("…");
            else {
                String shortModel = modelName.isEmpty() ? activity.getString(R.string.tel_model)
                        : shortModelName(modelName);
                modelBtn.setText(shortModel);
            }
        }
        if (effortBtn != null) {
            String label = effortName.isEmpty() ? activity.getString(R.string.effort_auto) : effortName;
            effortBtn.setText(activity.getString(R.string.tel_effort) + ":" + label);
        }
        if (cwdBtn != null) {
            if (pickingFolder) cwdBtn.setText("…");
            else {
                String dir = !projectName.isEmpty() ? projectName : ChatActivity.shortPath(location);
                if (dir.isEmpty()) cwdBtn.setText(R.string.tel_project);
                else cwdBtn.setText(branch.isEmpty() ? dir : dir + "@" + branch);
            }
        }
        if (usageBtn != null) {
            usageBtn.setText(contextPercent >= 0 ? "CTX " + contextPercent + "%" : activity.getString(R.string.tel_usage));
        }
        if (controlsToggle != null) {
            String m = modelName.isEmpty() ? activity.getString(R.string.tel_model) : shortModelName(modelName);
            String dir = !projectName.isEmpty() ? projectName : ChatActivity.shortPath(location);
            StringBuilder summary = new StringBuilder(m);
            if (!effortName.isEmpty()) summary.append(" · ").append(effortName);
            if (!dir.isEmpty()) summary.append(" · ").append(dir);
            boolean open = controlsStrip != null && controlsStrip.getVisibility() == View.VISIBLE;
            summary.append(open ? " ▴" : " ▾");
            controlsToggle.setText(summary.toString());
        }
    }

    static String shortModelName(String model) {
        if (model == null || model.isEmpty()) return "";
        int slash = model.lastIndexOf('/');
        String s = slash >= 0 ? model.substring(slash + 1) : model;
        return s.length() > 24 ? s.substring(0, 23) + "…" : s;
    }

    private void pickModel() {
        if (left || !online || !attached || loading || submitting || pickingModel) return;
        pickingModel = true;
        controls(0);
        rpc.call("model.options", fields("session_id", id), result -> {
            pickingModel = false;
            if (left || activity.isFinishing() || activity.isDestroyed()) return;
            controls(0);
            if (result == null) {
                android.widget.Toast.makeText(activity, activity.withReason(R.string.err_load_models),
                        android.widget.Toast.LENGTH_LONG).show();
                return;
            }
            JSONArray providers = result.optJSONArray("providers");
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
                android.widget.Toast.makeText(activity, activity.withReason(R.string.model_failed),
                        android.widget.Toast.LENGTH_LONG).show();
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
                                    android.widget.Toast.makeText(activity, activity.withReason(R.string.model_failed),
                                            android.widget.Toast.LENGTH_LONG).show();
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
        if (left || !online || !attached || loading || submitting || running || pickingFolder) return;
        pickingFolder = true;
        controls(0);
        rpc.call("projects.list", fields(), result -> {
            pickingFolder = false;
            if (left || activity.isFinishing() || activity.isDestroyed()) return;
            controls(0);
            if (result == null) {
                android.widget.Toast.makeText(activity, activity.withReason(R.string.err_load_projects),
                        android.widget.Toast.LENGTH_LONG).show();
                return;
            }
            JSONArray projects = result.optJSONArray("projects");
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
                                android.widget.Toast.makeText(activity, activity.withReason(R.string.folder_failed),
                                        android.widget.Toast.LENGTH_LONG).show();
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
                String reason = activity.lastGatewayError();
                if (!reason.isEmpty())
                    android.widget.Toast.makeText(activity, activity.withReason(R.string.stop_failed),
                            android.widget.Toast.LENGTH_LONG).show();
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
                String reason = activity.lastGatewayError();
                if (!reason.isEmpty())
                    android.widget.Toast.makeText(activity, activity.withReason(R.string.attach_failed),
                            android.widget.Toast.LENGTH_LONG).show();
                return;
            }
            String path = text(result, "path");
            String name = text(result, "name");
            if (name.isEmpty()) name = ChatActivity.shortPath(path);
            if (!path.isEmpty()) {
                android.graphics.Bitmap thumb = ReplyImage.decodeThumbnailFromBase64(contentBase64);
                attachments.add(new Attachment(path, name.isEmpty() ? "image.jpg" : name, thumb));
            }
            renderAttachments();
            controls(0);
        });
    }

    private void detachImage(Attachment item) {
        if (left || !online || !attached) return;
        rpc.call("image.detach", fields("session_id", id, "path", item.path), result -> {
            if (left) return;
            if (result == null || (result.has("detached") && !result.optBoolean("detached", true))) {
                android.widget.Toast.makeText(activity, activity.withReason(R.string.err_detach_failed),
                        android.widget.Toast.LENGTH_LONG).show();
                return;
            }
            attachments.remove(item);
            if (item.thumb != null && !item.thumb.isRecycled()) item.thumb.recycle();
            renderAttachments();
            controls(0);
        });
    }

    private void renderAttachments() {
        if (attachmentsBar == null || attachmentsList == null) return;
        attachmentsList.removeAllViews();
        attachmentsBar.setVisibility(attachments.isEmpty() ? View.GONE : View.VISIBLE);
        float d = activity.getResources().getDisplayMetrics().density;
        int gap = Math.round(6 * d);
        int padH = Math.round(8 * d);
        int padV = Math.round(4 * d);
        int minH = Math.round(48 * d);
        int thumbSize = Math.round(36 * d);
        for (Attachment item : attachments) {
            android.widget.LinearLayout chip = new android.widget.LinearLayout(activity);
            chip.setOrientation(android.widget.LinearLayout.HORIZONTAL);
            chip.setGravity(Gravity.CENTER_VERTICAL);
            chip.setBackgroundResource(R.drawable.keycap_secondary);
            chip.setPadding(padH, padV, padH, padV);
            chip.setMinimumHeight(minH);
            chip.setClickable(true);
            chip.setFocusable(true);
            chip.setContentDescription(activity.getString(R.string.attach_remove, item.name));
            if (item.thumb != null && !item.thumb.isRecycled()) {
                android.widget.ImageView preview = new android.widget.ImageView(activity);
                preview.setScaleType(android.widget.ImageView.ScaleType.CENTER_CROP);
                preview.setImageBitmap(item.thumb);
                android.widget.LinearLayout.LayoutParams ip = new android.widget.LinearLayout.LayoutParams(thumbSize, thumbSize);
                ip.rightMargin = gap;
                chip.addView(preview, ip);
            }
            TextView label = new TextView(activity);
            label.setTextColor(activity.getColor(R.color.ink_primary));
            label.setTypeface(android.graphics.Typeface.MONOSPACE, android.graphics.Typeface.BOLD);
            label.setTextSize(11);
            label.setMaxLines(1);
            label.setEllipsize(android.text.TextUtils.TruncateAt.END);
            label.setMaxWidth(Math.round(140 * d));
            label.setText((item.thumb == null ? "IMG: " : "") + item.name + "  ×");
            chip.addView(label);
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

    private void closeErrorDialog() {
        if (errorDialog != null) { errorDialog.dismiss(); errorDialog = null; }
    }

    private void showErrorDetails() {
        TurnError err = turnError;
        if (err == null || left || activity.isFinishing() || activity.isDestroyed()) return;
        closeErrorDialog();
        String body = err.details.isEmpty() ? err.summary : err.details;
        errorDialog = new android.app.AlertDialog.Builder(activity)
                .setTitle(R.string.err_details_title)
                .setMessage(body)
                .setPositiveButton(android.R.string.ok, null).create();
        errorDialog.getWindow().addFlags(android.view.WindowManager.LayoutParams.FLAG_SECURE);
        errorDialog.show();
    }

    private void review() {
        JSONObject current = approval;
        if (current == null || !reviewButton.isEnabled() || left) return;
        closeReview();
        review = new android.app.AlertDialog.Builder(activity).setTitle(R.string.review)
                .setMessage(activity.getString(R.string.review_details, activity.server(), location,
                        text(current, "description"), approvalDetail(current)))
                .setPositiveButton(R.string.allow_once, (dialog, which) -> decide(current, "once", null))
                .setNegativeButton(R.string.deny, (dialog, which) -> decide(current, "deny", null))
                .setNeutralButton(android.R.string.cancel, null).create();
        review.getWindow().addFlags(android.view.WindowManager.LayoutParams.FLAG_SECURE);
        review.show();
    }

    /** The command or edit a decision applies to, in full. */
    private String approvalDetail(JSONObject q) {
        if (!q.has("edit")) return text(q, "command");
        String target = editTarget(q.optJSONObject("edit"));
        String diff = renderEditDiff(q.optJSONObject("edit"));
        return target.isEmpty() ? diff : target + "\n\n" + diff;
    }

    private String editTarget(JSONObject edit) {
        String path = text(edit, "path");
        return path.isEmpty() ? "" : activity.getString(R.string.edit_preview_label, path);
    }

    /** A new question starts at the top of the panel area, so it is read before it is answered. */
    private void reveal(View card) {
        if (dock != null) card.post(() -> dock.scrollTo(0, card.getTop()));
    }

    private boolean approvalPreviewClipped() {
        // Scrolled past the top of the card, part of what is being approved is off screen.
        android.graphics.Rect seen = new android.graphics.Rect();
        if (approvalCard != null && approvalCard.getHeight() > 0
                && (!approvalCard.getLocalVisibleRect(seen) || seen.top > 0)) return true;
        if (approvalCode == null) return false;
        int shown = approvalCode.getMaxLines();
        return approvalCode.getText().toString().split("\n", -1).length > shown || approvalCode.getLineCount() > shown;
    }

    private void showApprovalMore() {
        JSONObject current = approval;
        if (current == null || !reviewButton.isEnabled() || left) return;
        List<String> labels = new ArrayList<>();
        List<String> actions = new ArrayList<>();
        if (permits(current, "session")) {
            labels.add(activity.getString(R.string.allow_session));
            actions.add("session");
        }
        if (permits(current, "always")) {
            labels.add(activity.getString(R.string.allow_always));
            actions.add("always");
        }
        labels.add(activity.getString(R.string.deny_with_reason));
        actions.add("deny_reason");
        closeReview();
        review = new android.app.AlertDialog.Builder(activity)
                .setTitle(R.string.review)
                .setItems(labels.toArray(new String[0]), (d, which) -> {
                    String act = actions.get(which);
                    if ("deny_reason".equals(act)) {
                        promptDenyReason(current);
                    } else {
                        confirmBroaderApproval(current, act, labels.get(which));
                    }
                })
                .setNegativeButton(android.R.string.cancel, null).create();
        review.getWindow().addFlags(android.view.WindowManager.LayoutParams.FLAG_SECURE);
        review.show();
    }

    private void confirmBroaderApproval(JSONObject current, String scope, String scopeLabel) {
        if (left || current != approval) return;
        closeReview();
        review = new android.app.AlertDialog.Builder(activity)
                .setTitle(R.string.approval_confirm_scope)
                .setMessage(scopeLabel + "\n\n" + approvalDetail(current))
                .setPositiveButton(scopeLabel, (d, w) -> decide(current, scope, null))
                .setNegativeButton(android.R.string.cancel, null).create();
        review.getWindow().addFlags(android.view.WindowManager.LayoutParams.FLAG_SECURE);
        review.show();
    }

    private void promptDenyReason(JSONObject current) {
        if (left || current != approval) return;
        closeReview();
        EditText input = new EditText(activity);
        input.setHint(R.string.deny_reason_hint);
        input.setSingleLine(false);
        input.setMaxLines(3);
        int pad = Math.round(16 * activity.getResources().getDisplayMetrics().density);
        android.widget.FrameLayout box = new android.widget.FrameLayout(activity);
        box.setPadding(pad, pad / 2, pad, 0);
        box.addView(input);
        review = new android.app.AlertDialog.Builder(activity)
                .setTitle(R.string.deny_with_reason)
                .setView(box)
                .setPositiveButton(R.string.deny, (d, w) -> decide(current, "deny", input.getText().toString().trim()))
                .setNegativeButton(android.R.string.cancel, null).create();
        review.getWindow().addFlags(android.view.WindowManager.LayoutParams.FLAG_SECURE);
        review.show();
    }

    private void decide(JSONObject current, String choice, String reason) {
        if (left || current == null || current != approval || !reviewButton.isEnabled()) return;
        submitting = true;
        controls(R.string.sent_pending);
        JSONObject params = fields("session_id", id, "execution_generation", current.optLong("execution_generation"),
                "prompt_id", text(current, "prompt_id"), "choice", choice);
        // The gateway refuses approval.respond with any other key, so a reason follows as a correction.
        rpc.call("approval.respond", params, result -> {
            submitting = false;
            uncertain = result == null;
            approval = null;
            boolean explained = reason != null && !reason.isEmpty();
            if (explained && result != null) {
                sendDenyReason(current, reason);
            } else {
                if (explained) keepDenyReason(reason);
                sync();
            }
        });
    }

    /**
     * Leaves an unsent reason with the message draft, after anything already typed there. While a question
     * is open the composer holds its answer, so the reason waits with the draft that returns afterwards.
     */
    private void keepDenyReason(String reason) {
        String unsent = currentDraft();
        String kept = unsent.trim().isEmpty() ? reason : unsent + "\n" + reason;
        if (prompt.isEmpty()) {
            draft.setText(kept);
            draft.setSelection(draft.length());
        } else {
            messageDraft = kept;
        }
    }

    private void sendDenyReason(JSONObject denied, String reason) {
        steering = true;
        rpc.call("session.steer", fields("session_id", id, "text", reason,
                "execution_generation", denied.optLong("execution_generation")), result -> {
            steering = false;
            if (left) return;
            if (result == null || "rejected".equals(text(result, "status"))) {
                keepDenyReason(reason);
                android.widget.Toast.makeText(activity, activity.withReason(R.string.steer_failed),
                        android.widget.Toast.LENGTH_LONG).show();
            }
            sync();
        });
    }

    private void submitClarifyAnswer(String answerText) {
        if (left || prompt.isEmpty() || submitting || loading || !online || !attached) return;
        if (answerText == null || answerText.trim().isEmpty()) return;
        submitting = true;
        failed = uncertain = false;
        controls(R.string.sent_pending);
        JSONObject params = fields("session_id", id, "prompt_id", prompt,
                "execution_generation", generation, "answer", answerText.trim());
        rpc.call("clarify.respond", params, result -> {
            submitting = false;
            String state = text(result, "status");
            if ("resolved".equals(state)) {
                clarifySelected.clear();
                running = true;
            }
            sync();
        });
    }

    private void renderClarifyCard(boolean canInteract) {
        if (clarifyCard == null) return;
        if (clarifyPrompt == null || prompt.isEmpty()) {
            clarifyCard.setVisibility(View.GONE);
            return;
        }
        clarifyCard.setVisibility(View.VISIBLE);
        if (!text(clarifyPrompt, "prompt_id").equals(revealedClarify)) {
            revealedClarify = text(clarifyPrompt, "prompt_id");
            reveal(clarifyCard);
        }
        if (clarifyQuestion != null) clarifyQuestion.setText(text(clarifyPrompt, "question"));
        JSONArray choices = clarifyPrompt.optJSONArray("choices");
        boolean multi = clarifyPrompt.optBoolean("multi_select");
        if (clarifyChoices != null) {
            clarifyChoices.removeAllViews();
            if (choices != null && choices.length() > 0) {
                clarifyChoices.setVisibility(View.VISIBLE);
                float d = activity.getResources().getDisplayMetrics().density;
                int gap = Math.round(6 * d);
                for (int i = 0; i < choices.length(); i++) {
                    String option = choices.optString(i, "").trim();
                    if (option.isEmpty()) continue;
                    android.widget.Button btn = new android.widget.Button(activity);
                    btn.setAllCaps(false);
                    btn.setGravity(Gravity.START | Gravity.CENTER_VERTICAL);
                    btn.setMinHeight(Math.round(48 * d));
                    btn.setPadding(Math.round(12 * d), Math.round(6 * d), Math.round(12 * d), Math.round(6 * d));
                    btn.setTextSize(13.5f);
                    boolean picked = clarifySelected.contains(option);
                    btn.setBackgroundResource(picked ? R.drawable.primary : R.drawable.keycap_secondary);
                    btn.setTextColor(activity.getColor(picked ? R.color.bezel_ink : R.color.ink_primary));
                    btn.setText((multi ? (picked ? "☑ " : "☐ ") : "▸ ") + option);
                    btn.setEnabled(canInteract);
                    btn.setOnClickListener(v -> {
                        if (multi) {
                            if (!clarifySelected.add(option)) clarifySelected.remove(option);
                            renderClarifyCard(canInteract);
                        } else {
                            submitClarifyAnswer(option);
                        }
                    });
                    android.widget.LinearLayout.LayoutParams lp = new android.widget.LinearLayout.LayoutParams(
                            ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
                    if (i > 0) lp.topMargin = gap;
                    clarifyChoices.addView(btn, lp);
                }
            } else {
                clarifyChoices.setVisibility(View.GONE);
            }
        }
        if (clarifyMultiSend != null) {
            boolean showSend = multi && !clarifySelected.isEmpty();
            clarifyMultiSend.setVisibility(showSend ? View.VISIBLE : View.GONE);
            clarifyMultiSend.setEnabled(showSend && canInteract);
            if (showSend) clarifyMultiSend.setText(activity.getString(R.string.clarify_submit_selected, clarifySelected.size()));
        }
    }

    private void renderApprovalCard(boolean canApprove) {
        if (approvalCard == null) {
            reviewButton.setVisibility(approval == null ? View.GONE : View.VISIBLE);
            reviewButton.setEnabled(canApprove);
            return;
        }
        if (approval == null) {
            approvalCard.setVisibility(View.GONE);
            reviewButton.setVisibility(View.GONE);
            reviewButton.setEnabled(false);
            return;
        }
        approvalCard.setVisibility(View.VISIBLE);
        if (!text(approval, "prompt_id").equals(revealedApproval)) {
            revealedApproval = text(approval, "prompt_id");
            reveal(approvalCard);
        }
        reviewButton.setVisibility(View.VISIBLE);
        reviewButton.setEnabled(canApprove);
        if (approvalTitle != null) {
            approvalTitle.setText(approvalQueueTotal > 1
                    ? activity.getString(R.string.approval_queue_count, 1, approvalQueueTotal)
                    : activity.getString(R.string.approval_header));
        }
        String desc = text(approval, "description");
        JSONObject edit = approval.optJSONObject("edit");
        String target = editTarget(edit);
        if (!target.isEmpty()) desc = desc.isEmpty() ? target : target + "\n" + desc;
        if (approvalDesc != null) {
            approvalDesc.setText(desc);
            approvalDesc.setVisibility(desc.isEmpty() ? View.GONE : View.VISIBLE);
        }
        if (approvalCwd != null) {
            approvalCwd.setText(location);
            approvalCwd.setVisibility(location.isEmpty() ? View.GONE : View.VISIBLE);
        }
        String codeText = edit != null ? renderEditDiff(edit) : text(approval, "command");
        if (approvalCodeScroll != null && approvalCode != null) {
            if (codeText.isEmpty()) {
                approvalCodeScroll.setVisibility(View.GONE);
            } else {
                approvalCodeScroll.setVisibility(View.VISIBLE);
                approvalCode.setText(edit != null
                        ? SyntaxHighlighter.highlight(codeText, "diff")
                        : codeText);
            }
        }
        if (approvalOnce != null) approvalOnce.setEnabled(canApprove);
        if (approvalDeny != null) approvalDeny.setEnabled(canApprove);
        if (approvalMore != null) {
            approvalMore.setVisibility(View.VISIBLE);
            approvalMore.setEnabled(canApprove);
        }
    }

    private void controls(int info) {
        boolean idle = !loading && !submitting && !attaching;
        older.setVisibility(cursor.isEmpty() ? View.GONE : View.VISIBLE);
        older.setEnabled(online && attached && idle && !paging);
        older.setText(paging ? R.string.history_wait : R.string.older);
        boolean canApprove = approval != null && idle && online && (attached || hasSubscription);
        renderApprovalCard(canApprove);
        renderClarifyCard(idle && online && attached);
        boolean question = !prompt.isEmpty();
        refresh.setEnabled(idle);
        refresh.setText(online ? R.string.refresh : R.string.reconnect);
        if (modelBtn != null) modelBtn.setEnabled(idle && online && attached && !pickingModel);
        if (effortBtn != null) effortBtn.setEnabled(idle && online && attached);
        if (cwdBtn != null) cwdBtn.setEnabled(idle && online && attached && !running && !pickingFolder);
        if (usageBtn != null) usageBtn.setEnabled(idle && online && attached);
        if (rollbackBtn != null) rollbackBtn.setEnabled(idle && online && attached && !running);
        if (errorCard != null) {
            boolean showErr = turnError != null;
            errorCard.setVisibility(showErr ? View.VISIBLE : View.GONE);
            if (showErr) {
                if (errorTitle != null) errorTitle.setText(turnError.title);
                if (errorBody != null) {
                    errorBody.setText(turnError.summary);
                    errorBody.setVisibility(turnError.summary.isEmpty() ? View.GONE : View.VISIBLE);
                }
                if (errorSwitchModel != null) {
                    errorSwitchModel.setVisibility(turnError.suggestModel ? View.VISIBLE : View.GONE);
                    errorSwitchModel.setEnabled(idle && online && attached && !pickingModel);
                }
                if (errorDetails != null) {
                    errorDetails.setVisibility(turnError.details.isEmpty() ? View.GONE : View.VISIBLE);
                }
            }
        }
        if (controlsToggle != null) controlsToggle.setEnabled(idle && online && attached);
        if (queueBanner != null) {
            queueBanner.setVisibility(queuedCount > 0 ? View.VISIBLE : View.GONE);
            if (queuedCount > 0) queueBanner.setText(activity.getString(R.string.queued_count, queuedCount));
        }
        updateComposerButtons();
        draft.setHint(question ? R.string.answer_hint : R.string.message_hint);
        draft.setEnabled(!submitting && !steering && (!waiting || question));
        boolean latestAlert = !running && stream.length() == 0 && !transcript.rows.isEmpty()
                && transcript.rows.get(transcript.rows.size() - 1).alert > 0;
        if (info == 0) {
            if (uncertain) info = R.string.unknown_result;
            else if (stopping) info = R.string.stopping;
            else if (approval != null) info = R.string.review_current;
            else if (waiting && !question) info = R.string.waiting;
            else if (failed && turnError == null) info = R.string.turn_failed;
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
            } else if (uncertain || failed || turnError != null || latestAlert) {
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

    private boolean hasComposerText() {
        return !draft.getText().toString().trim().isEmpty();
    }

    private boolean hasComposerPayload() {
        return hasComposerText() || !attachments.isEmpty();
    }

    private boolean isStopPrimaryMode() {
        return running && prompt.isEmpty() && !waiting && !hasComposerPayload();
    }

    private boolean isSteerPrimaryMode() {
        return running && prompt.isEmpty() && !waiting && hasComposerText() && attachments.isEmpty();
    }

    private boolean isQueuePrimaryMode() {
        return running && prompt.isEmpty() && !waiting && !attachments.isEmpty();
    }

    private void updateComposerButtons() {
        boolean idle = !loading && !submitting && !attaching && !steering;
        boolean question = !prompt.isEmpty();
        boolean canInteract = idle && online && attached;
        if (attachBtn != null) {
            attachBtn.setEnabled(canInteract && !question && !waiting);
            attachBtn.setAlpha(attachBtn.isEnabled() ? 1 : 0.45f);
        }
        if (isStopPrimaryMode()) {
            send.setBackgroundResource(R.drawable.keycap_signal);
            send.setTextColor(0xFFFFFFFF);
            send.setText(stopping ? R.string.stopping : R.string.stop_symbol);
            send.setEnabled(online && attached && !loading && !stopping);
            send.setAlpha(send.isEnabled() ? 1 : 0.5f);
        } else if (isSteerPrimaryMode()) {
            send.setBackgroundResource(R.drawable.primary);
            send.setTextColor(activity.getColor(R.color.bezel_ink));
            send.setText(R.string.steer);
            send.setEnabled(canInteract && !stopping);
            send.setAlpha(send.isEnabled() ? 1 : 0.5f);
        } else if (isQueuePrimaryMode()) {
            send.setBackgroundResource(R.drawable.primary);
            send.setTextColor(activity.getColor(R.color.bezel_ink));
            send.setText(R.string.queue_send);
            send.setEnabled(canInteract && !stopping);
            send.setAlpha(send.isEnabled() ? 1 : 0.5f);
        } else {
            send.setBackgroundResource(R.drawable.primary);
            send.setTextColor(activity.getColor(R.color.bezel_ink));
            send.setText(question ? R.string.reply : R.string.send);
            send.setEnabled(canInteract && (question || (!waiting && !running)));
            send.setAlpha(send.isEnabled() ? 1 : 0.5f);
        }
        if (queueBtn != null) {
            boolean showQueue = isSteerPrimaryMode();
            queueBtn.setVisibility(showQueue ? View.VISIBLE : View.GONE);
            queueBtn.setEnabled(showQueue && canInteract && !stopping);
            queueBtn.setAlpha(queueBtn.isEnabled() ? 1 : 0.5f);
        }
        if (stopCompact != null) {
            boolean showCompactStop = running && !isStopPrimaryMode();
            stopCompact.setVisibility(showCompactStop ? View.VISIBLE : View.GONE);
            stopCompact.setEnabled(showCompactStop && online && attached && !loading && !stopping);
            stopCompact.setAlpha(stopCompact.isEnabled() ? 1 : 0.5f);
        }
    }

    private void onPrimaryAction() {
        if (isStopPrimaryMode()) interrupt();
        else if (isSteerPrimaryMode()) steer();
        else if (isQueuePrimaryMode()) submit(true);
        else submit(false);
    }

    private void steer() {
        if (handleCommand()) return;
        String body = draft.getText().toString().trim();
        if (left || !online || !attached || !running || stopping || steering || submitting || body.isEmpty()) return;
        steering = true;
        controls(R.string.sent_pending);
        JSONObject params = fields("session_id", id, "text", body,
                "execution_generation", Math.max(0L, turnGeneration));
        rpc.call("session.steer", params, result -> {
            steering = false;
            if (left) return;
            String st = text(result, "status");
            boolean ok = result != null && !"rejected".equals(st);
            if (ok) {
                draft.setText("");
                android.widget.Toast.makeText(activity, R.string.steer_sent, android.widget.Toast.LENGTH_SHORT).show();
                if (dirty) sync(); else controls(0);
            } else {
                if (dirty) sync(); else controls(0);
                android.widget.Toast.makeText(activity, activity.withReason(R.string.steer_failed),
                        android.widget.Toast.LENGTH_LONG).show();
            }
        });
    }

    /** "/name args". A path such as "/etc/hosts" is ordinary text. */
    private static final java.util.regex.Pattern SLASH_COMMAND =
            java.util.regex.Pattern.compile("/[A-Za-z0-9_:-]+(\\s[\\s\\S]*)?");

    /**
     * Runs a slash command typed in the composer, or says why it cannot run now, so it never reaches the
     * model as text. An answer to a question, or a path such as "/etc/hosts", is not a command.
     */
    private boolean handleCommand() {
        String command = draft.getText().toString().trim();
        if (!prompt.isEmpty() || !SLASH_COMMAND.matcher(command).matches()) return false;
        if (left || !online || !attached || loading || submitting || steering) return true;
        hideCompletions();
        if ("/usage".equals(command)) {
            draft.setText("");
            showUsage();
        } else if (running || !attachments.isEmpty()) {
            notice(R.string.command_needs_idle);
        } else if ("/compact".equals(command)) {
            draft.setText("");
            compactSession();
        } else if ("/rollback".equals(command)) {
            draft.setText("");
            showRollback();
        } else {
            runSlashCommand(command, true);
        }
        return true;
    }

    private void notice(int message) {
        android.widget.Toast.makeText(activity, message, android.widget.Toast.LENGTH_LONG).show();
    }

    private void runSlashCommand(String command, boolean followAlias) {
        submitting = true;
        controls(R.string.sent_pending);
        long started = android.os.SystemClock.uptimeMillis();
        rpc.call("slash.exec", fields("session_id", id, "command", command), result -> {
            // A timed-out command may still be running, so only a refusal moves on to command.dispatch.
            if (result != null || timedOut(started)) {
                finishSlashCommand(command, result, followAlias, started);
                return;
            }
            String[] parts = command.substring(1).split("\\s+", 2);
            rpc.call("command.dispatch", fields("session_id", id, "name", parts[0],
                    "arg", parts.length > 1 ? parts[1] : ""),
                    reply -> finishSlashCommand(command, reply, followAlias, started));
        });
    }

    private void finishSlashCommand(String command, JSONObject result, boolean followAlias, long started) {
        submitting = false;
        if (left || activity.isFinishing() || activity.isDestroyed()) return;
        if (result == null && timedOut(started)) { draft.setText(""); reportUnfinished(); return; }
        if (result == null) {
            controls(0);
            android.widget.Toast.makeText(activity, activity.withReason(R.string.command_failed),
                    android.widget.Toast.LENGTH_LONG).show();
            return;
        }
        String type = text(result, "type");
        String target = text(result, "target");
        if ("alias".equals(type) && followAlias && !target.isEmpty()) {
            String[] parts = command.split("\\s+", 2);
            String next = (target.startsWith("/") ? target : "/" + target) + (parts.length > 1 ? " " + parts[1] : "");
            runSlashCommand(next, false);
            return;
        }
        draft.setText("");
        controls(0);
        String output = text(result, "output");
        if (output.isEmpty()) output = text(result, "notice");
        if (!output.isEmpty()) showCommandOutput(command, output);
        String message = text(result, "message");
        if (("send".equals(type) || "skill".equals(type)) && !message.isEmpty()) {
            submitText(message, false, false);
            return;
        }
        if ("prefill".equals(type)) draft.setText(message);
        sync();
    }

    /** The gateway client gives up on auxiliary requests after 30 seconds. */
    private boolean timedOut(long started) {
        return android.os.SystemClock.uptimeMillis() - started >= 29000 && activity.lastGatewayError().isEmpty();
    }

    private void reportUnfinished() {
        android.widget.Toast.makeText(activity, R.string.still_running, android.widget.Toast.LENGTH_LONG).show();
        controls(0);
        sync();
    }

    private void showCommandOutput(String command, String output) {
        closeAuxDialog();
        auxDialog = new android.app.AlertDialog.Builder(activity)
                .setTitle(command)
                .setMessage(output.replaceAll("\u001B\\[[0-9;]*m", ""))
                .setPositiveButton(android.R.string.ok, null).create();
        auxDialog.getWindow().addFlags(android.view.WindowManager.LayoutParams.FLAG_SECURE);
        auxDialog.show();
    }

    private void submit(boolean queued) {
        if (handleCommand()) return;
        submitText(draft.getText().toString(), queued, true);
    }

    private void submitText(String body, boolean queued, boolean clearDraft) {
        boolean answer = !prompt.isEmpty();
        boolean buttonAllowed = queued ? (queueBtn != null && queueBtn.isEnabled() || send.isEnabled()) : send.isEnabled();
        if (left || !buttonAllowed || (body.trim().isEmpty() && (answer || attachments.isEmpty()))) return;
        hideCompletions();
        JSONObject params = answer
                ? fields("session_id", id, "prompt_id", prompt, "execution_generation", generation, "answer", body)
                : fields("session_id", id, "input_id", UUID.randomUUID().toString(), "text", body);
        if (!answer && queued) {
            try { params.put("queued", true); } catch (org.json.JSONException ignored) {}
        }
        submitting = true;
        failed = uncertain = false;
        turnError = null;
        errorSequence = -2;
        errorEpoch = "";
        closeErrorDialog();
        controls(R.string.sent_pending);
        rpc.call(answer ? "clarify.respond" : "prompt.submit", params, result -> {
            submitting = false;
            String state = text(result, "status");
            boolean accepted = answer ? state.equals("resolved") : !text(result, "admission_id").isEmpty()
                    && (state.equals("started") || state.equals("queued") || state.equals("terminal"));
            if (accepted) {
                if (clearDraft) draft.setText("");
                if (clearDraft && !answer && !attachments.isEmpty()) {
                    clearAttachments();
                }
                running = true;
                if (state.equals("queued")) {
                    queuedCount++;
                    android.widget.Toast.makeText(activity, R.string.queued_sent, android.widget.Toast.LENGTH_SHORT).show();
                }
                if (!answer && !body.trim().isEmpty() && !state.equals("queued")) {
                    transcript.add(true, body);
                    transcript.notifyDataSetChanged();
                    followTail = true;
                    scrollToBottom();
                }
            } else {
                uncertain = !answer;
                loseSubscription();
            }
            if (answer || dirty || state.equals("terminal")) sync();
            else controls(accepted ? 0 : R.string.unknown_result);
        });
    }

    private void clearAttachments() {
        for (Attachment item : attachments) {
            if (item.thumb != null && !item.thumb.isRecycled()) item.thumb.recycle();
        }
        attachments.clear();
        renderAttachments();
    }

    private void sync() {
        if (!online || left) return;
        closeReview();
        if (loading || submitting || steering) { dirty = true; return; }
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
        long evGen = event.optLong("execution_generation", -1);
        if (evGen >= 0) turnGeneration = evGen;
        JSONObject payload = event.optJSONObject("payload");
        switch (type) {
            case "message.start" -> {
                failed = false;
                turnError = null;
                errorSequence = -2;
                errorEpoch = "";
                liveWork.clear();
                liveWorkExpanded = false;
                renderLiveWork();
                closeErrorDialog();
                // While loading, running still describes the previous turn, not the pending snapshot.
                if (loading || queuedCount > 0 || (!running && !submitting)) sync();
            }
            case "thinking.delta" -> {
                liveWork.setStatus(text(payload, "text"));
                renderLiveWork();
            }
            case "reasoning.delta" -> {
                liveWork.appendThinking(text(payload, "text"));
                renderLiveWork();
            }
            case "reasoning.available" -> {
                liveWork.offerThinking(text(payload, "text"));
                renderLiveWork();
            }
            case "tool.start" -> {
                liveWork.onToolStart(payload);
                renderLiveWork();
            }
            case "tool.progress" -> {
                liveWork.onToolProgress(payload);
                renderLiveWork();
            }
            case "tool.complete" -> {
                liveWork.onToolComplete(payload);
                if (payload != null && !text(payload, "tool_id").isEmpty() && payload.has("duration_s")) {
                    toolDurations.put(text(payload, "tool_id"), payload.optDouble("duration_s", -1));
                }
                if (payload != null && payload.optJSONArray("todos") != null) {
                    liveTodos(event, payload);
                }
                renderLiveWork();
            }
            case "subagent.start", "subagent.tool", "subagent.progress", "subagent.thinking", "subagent.complete" -> {
                liveWork.onSubagentEvent(type, payload);
                renderLiveWork();
            }
            case "todo.updated" -> {
                if (payload != null) liveTodos(event, payload);
            }
            case "message.delta" -> {
                String part = text(payload, "text");
                if (part.isEmpty() || stream.length() > 128000) return;
                boolean wasEmpty = stream.length() == 0;
                boolean follow = !messages.canScrollVertically(1);
                if (loading)
                    refreshDeltas.add(new Delta(seq, text(event, "replay_epoch"), part));
                stream.append(part);
                scheduleStreamFlush(wasEmpty, follow);
            }
            case "message.complete" -> {
                stopping = false;
                endLiveWork();
                String evEpoch = text(event, "replay_epoch");
                if (evEpoch.isEmpty()) evEpoch = epoch == null ? "" : epoch;
                TurnError parsed = parseError(activity, payload);
                if (parsed != null) {
                    turnError = parsed;
                    errorSequence = sequence;
                    errorEpoch = evEpoch;
                } else if (turnError != null && failed(payload)) {
                    errorSequence = sequence;
                    errorEpoch = evEpoch;
                }
                failed = failed(payload) || parsed != null;
                failedSequence = failed ? sequence : -2;
                if (failed) errorEpoch = evEpoch;
                sync();
            }
            case "error" -> {
                stopping = false;
                endLiveWork();
                String evEpoch = text(event, "replay_epoch");
                if (evEpoch.isEmpty()) evEpoch = epoch == null ? "" : epoch;
                TurnError parsed = parseError(activity, payload != null ? payload : event);
                if (parsed != null) {
                    turnError = parsed;
                    errorSequence = sequence;
                }
                errorEpoch = evEpoch;
                failed = true;
                failedSequence = sequence;
                controls(0);
            }
            case "session.info" -> applyInfo(payload);
            case "session.usage" -> {
                JSONObject usage = payload == null ? null : payload.optJSONObject("usage");
                applyContextUsage(usage != null ? usage : payload);
                updateControlChips();
            }
            case "clarify.request", "clarify.settled", "approval.request", "approval.settled" -> sync();
            default -> { }
        }
    }

    static boolean failed(JSONObject payload) {
        if (payload == null) return false;
        String state = text(payload, "status");
        String outcome = text(payload, "outcome");
        return "failed".equals(outcome) || "interrupted".equals(outcome) || "cancelled".equals(outcome)
                || "error".equals(state) || "failed".equals(state) || "interrupted".equals(state)
                || "cancelled".equals(state) || !text(payload, "error").isEmpty()
                || payload.optJSONObject("error_surface") != null
                || payload.optJSONObject("billing") != null
                || !text(payload, "failure_reason").isEmpty();
    }

    static String providerLabel(String raw) {
        if (raw == null || raw.trim().isEmpty()) return "";
        String s = raw.trim();
        return switch (s.toLowerCase(java.util.Locale.ROOT)) {
            case "anthropic" -> "Anthropic";
            case "openai" -> "OpenAI";
            case "openrouter" -> "OpenRouter";
            case "google", "gemini" -> "Google";
            case "nous" -> "Nous";
            case "xai" -> "xAI";
            default -> Character.toUpperCase(s.charAt(0)) + s.substring(1);
        };
    }

    static String formatResetTime(long epochMs) {
        if (epochMs <= 0) return "";
        var instant = java.time.Instant.ofEpochMilli(epochMs);
        var zdt = instant.atZone(java.time.ZoneId.systemDefault());
        long diffMs = Math.abs(epochMs - System.currentTimeMillis());
        var fmt = diffMs > 20L * 3600_000L
                ? java.time.format.DateTimeFormatter.ofPattern("MM/dd HH:mm")
                : java.time.format.DateTimeFormatter.ofPattern("HH:mm");
        return fmt.format(zdt);
    }

    private static long parseResetMillis(JSONObject surface, JSONObject usageLimit) {
        if (usageLimit != null) {
            long ms = usageLimit.optLong("resets_at_ms", 0);
            if (ms > 0) return ms;
        }
        if (surface != null && surface.has("resets_at") && !surface.isNull("resets_at")) {
            double num = surface.optDouble("resets_at", Double.NaN);
            if (!Double.isNaN(num) && num > 0) {
                return num > 1_000_000_000_000d ? (long)num : (long)(num * 1000d);
            }
            String iso = text(surface, "resets_at");
            if (!iso.isEmpty()) {
                try { return java.time.Instant.parse(iso).toEpochMilli(); }
                catch (RuntimeException ignored) {}
            }
        }
        return 0;
    }

    static TurnError parseError(android.content.Context ctx, JSONObject obj) {
        if (obj == null) return null;
        JSONObject surface = obj.optJSONObject("error_surface");
        JSONObject billing = obj.optJSONObject("billing");
        JSONObject usageLimit = surface != null ? surface.optJSONObject("usage_limit") : obj.optJSONObject("usage_limit");
        String rawError = text(obj, "error");
        if (rawError.isEmpty()) {
            JSONObject errObj = obj.optJSONObject("error");
            if (errObj != null) rawError = text(errObj, "message");
        }
        String msg = text(obj, "message");
        String failureReason = text(obj, "failure_reason");
        String warning = text(obj, "warning");
        String surfaceMsg = text(surface, "message");
        String billingMsg = text(billing, "message");
        String usageMsg = text(usageLimit, "message");

        if (surface == null && billing == null && usageLimit == null
                && rawError.isEmpty() && msg.isEmpty() && failureReason.isEmpty() && warning.isEmpty()) {
            return null;
        }

        String layer = text(surface, "layer").toLowerCase(java.util.Locale.ROOT);
        String code = text(surface, "code").toLowerCase(java.util.Locale.ROOT);
        if (code.isEmpty()) code = text(obj, "code").toLowerCase(java.util.Locale.ROOT);
        String provider = text(billing, "provider_label");
        if (provider.isEmpty()) provider = providerLabel(text(surface, "provider"));
        if (provider.isEmpty()) provider = providerLabel(text(billing, "provider"));
        String model = text(surface, "model");
        if (model.isEmpty()) model = text(billing, "model");
        if (model.isEmpty()) model = text(usageLimit, "current_model");

        String rawText = !rawError.isEmpty() ? rawError
                : !msg.isEmpty() ? msg
                : !failureReason.isEmpty() ? failureReason
                : !surfaceMsg.isEmpty() ? surfaceMsg
                : warning;
        String lower = rawText.toLowerCase(java.util.Locale.ROOT);
        if (provider.isEmpty()) {
            if (lower.contains("anthropic") || lower.contains("claude")) provider = "Anthropic";
            else if (lower.contains("openai") || lower.contains("gpt-")) provider = "OpenAI";
            else if (lower.contains("google") || lower.contains("gemini")) provider = "Google";
            else if (lower.contains("openrouter")) provider = "OpenRouter";
        }

        boolean isBilling = billing != null || "billing".equals(layer)
                || "billing".equals(code) || "free_plan_limit".equals(code) || "insufficient_credits".equals(code)
                || lower.contains("insufficient_quota") || lower.contains("credit") || lower.contains("billing");
        boolean isUsage = usageLimit != null
                || "usage_limit".equals(code) || "token_limit".equals(code) || "quota_exceeded".equals(code)
                || lower.contains("usage limit") || lower.contains("token limit") || lower.contains("weekly limit") || lower.contains("5-hour");
        boolean isRateLimit = "rate_limit".equals(code) || "overloaded".equals(code) || "at_capacity".equals(code)
                || lower.contains("rate limit") || lower.contains("rate_limit") || lower.contains("429")
                || lower.contains("too many requests") || lower.contains("overloaded") || lower.contains("at capacity");
        boolean isAuth = "auth".equals(layer) || code.startsWith("auth") || "invalid_api_key".equals(code)
                || lower.contains("unauthorized") || lower.contains("invalid api key") || lower.contains("authentication")
                || lower.contains("expired token");
        boolean isContext = code.contains("context") || lower.contains("context length") || lower.contains("context window")
                || lower.contains("maximum context") || lower.contains("prompt is too long");

        String title;
        if (isBilling) title = ctx.getString(R.string.err_billing);
        else if (isUsage) title = ctx.getString(R.string.err_usage_limit);
        else if (isRateLimit) title = provider.isEmpty()
                ? ctx.getString(R.string.err_rate_limit_generic)
                : ctx.getString(R.string.err_rate_limit, provider);
        else if (isAuth) title = ctx.getString(R.string.err_auth);
        else if (isContext) title = ctx.getString(R.string.err_context);
        else title = ctx.getString(R.string.err_generic);

        long resetMs = parseResetMillis(surface, usageLimit);
        String resetAt = formatResetTime(resetMs);

        String primary = !usageMsg.isEmpty() ? usageMsg
                : !billingMsg.isEmpty() ? billingMsg
                : !surfaceMsg.isEmpty() ? surfaceMsg
                : rawText;
        String summary = primary.trim();
        if (summary.length() > 180) summary = summary.substring(0, 179) + "…";
        if (!resetAt.isEmpty()) {
            String resetNote = ctx.getString(R.string.err_resets_at, resetAt);
            if (summary.isEmpty()) summary = resetNote;
            else if (!summary.contains(resetAt)) summary = summary + "\n" + resetNote;
        }
        if (summary.isEmpty()) summary = ctx.getString(R.string.turn_failed);

        StringBuilder details = new StringBuilder();
        if (!provider.isEmpty()) details.append("Provider: ").append(provider).append('\n');
        if (!model.isEmpty()) details.append("Model: ").append(model).append('\n');
        if (!layer.isEmpty() || !code.isEmpty()) {
            details.append("Code: ");
            if (!layer.isEmpty()) details.append(layer);
            if (!layer.isEmpty() && !code.isEmpty()) details.append(" / ");
            if (!code.isEmpty()) details.append(code);
            details.append('\n');
        }
        if (!resetAt.isEmpty()) details.append(ctx.getString(R.string.err_resets_at, resetAt)).append('\n');
        String limitName = text(usageLimit, "limit_name");
        if (!limitName.isEmpty()) details.append("Limit: ").append(limitName).append('\n');
        String billingUrl = text(billing, "billing_url");
        if (billingUrl.isEmpty()) billingUrl = text(surface, "billing_url");
        if (!billingUrl.isEmpty()) details.append("Billing: ").append(billingUrl).append('\n');
        if (!rawText.isEmpty()) {
            if (details.length() > 0) details.append('\n');
            details.append(rawText.trim());
        } else if (!primary.isEmpty()) {
            if (details.length() > 0) details.append('\n');
            details.append(primary.trim());
        }

        boolean suggestModel = isBilling || isUsage || isRateLimit || isAuth || isContext
                || "provider".equals(layer) || "endpoint".equals(layer) || "streaming".equals(layer);
        return new TurnError(title, summary, details.toString().trim(), suggestModel);
    }

    private void closeAuxDialog() {
        if (auxDialog != null) { auxDialog.dismiss(); auxDialog = null; }
    }

    private void hideCompletions() {
        completionGeneration++;
        if (pendingCompletion != null) { streamUi.removeCallbacks(pendingCompletion); pendingCompletion = null; }
        if (completionList != null) completionList.removeAllViews();
        if (completionBar != null) completionBar.setVisibility(View.GONE);
    }

    private void scheduleCompletion(String textValue) {
        hideCompletions(); // Chips for the previous text no longer apply.
        if (completionBar == null || completionList == null || !online || !attached || !prompt.isEmpty()) {
            return;
        }
        if (textValue.startsWith("/") && !textValue.contains("\n") && !textValue.contains(" ")) {
            int req = ++completionGeneration;
            pendingCompletion = () -> querySlashCompletions(req, textValue);
            streamUi.postDelayed(pendingCompletion, 120L);
            return;
        }
        int sel = draft.getSelectionStart();
        int cursorPos = sel < 0 ? textValue.length() : Math.min(sel, textValue.length());
        int at = findAtTokenStart(textValue, cursorPos);
        if (at >= 0) {
            String word = textValue.substring(at, cursorPos);
            int req = ++completionGeneration;
            pendingCompletion = () -> queryPathCompletions(req, at, word);
            streamUi.postDelayed(pendingCompletion, 150L);
        }
    }

    static int findAtTokenStart(String text, int cursorPos) {
        if (text == null || cursorPos <= 0 || cursorPos > text.length()) return -1;
        int i = cursorPos - 1;
        while (i >= 0) {
            char c = text.charAt(i);
            if (Character.isWhitespace(c)) return -1;
            if (c == '@') {
                return (i == 0 || Character.isWhitespace(text.charAt(i - 1))) ? i : -1;
            }
            i--;
        }
        return -1;
    }

    private void querySlashCompletions(int req, String prefix) {
        List<String> builtins = new ArrayList<>();
        for (String c : new String[]{"/compact", "/usage", "/rollback"}) {
            if (c.startsWith(prefix)) builtins.add(c);
        }
        rpc.call("complete.slash", fields("session_id", id, "text", prefix), result -> {
            if (left || req != completionGeneration) return;
            List<String> items = new ArrayList<>();
            JSONArray arr = result == null ? null : result.optJSONArray("items");
            if (arr != null) {
                for (int i = 0; i < arr.length() && items.size() < 12; i++) {
                    JSONObject it = arr.optJSONObject(i);
                    String val = text(it, "text");
                    if (!val.isEmpty() && !items.contains(val)) items.add(val);
                }
            }
            for (String b : builtins) if (!items.contains(b)) items.add(b);
            renderCompletionChips(items, chosen -> {
                String insert = chosen.startsWith("/") ? chosen : "/" + chosen;
                draft.setText(insert + " ");
                draft.setSelection(draft.length());
                hideCompletions();
            });
        });
    }

    private void queryPathCompletions(int req, int at, String word) {
        JSONObject params = fields("session_id", id, "word", word);
        if (!location.isEmpty()) {
            try { params.put("cwd", location); } catch (org.json.JSONException ignored) {}
        }
        rpc.call("complete.path", params, result -> {
            if (left || req != completionGeneration) return;
            List<String> items = new ArrayList<>();
            JSONArray arr = result == null ? null : result.optJSONArray("items");
            if (arr != null) {
                for (int i = 0; i < arr.length() && items.size() < 12; i++) {
                    JSONObject it = arr.optJSONObject(i);
                    String val = text(it, "text");
                    if (!val.isEmpty() && !items.contains(val)) items.add(val);
                }
            }
            renderCompletionChips(items, chosen -> {
                String cur = draft.getText().toString();
                int cursor = Math.max(0, Math.min(draft.getSelectionStart(), cur.length()));
                // The cursor may have moved to another word since the chips were asked for.
                if (findAtTokenStart(cur, cursor) != at) { hideCompletions(); return; }
                int end = cursor;
                while (end < cur.length() && !Character.isWhitespace(cur.charAt(end))) end++;
                String reference = chosen.startsWith("@") ? chosen : "@" + chosen;
                // A folder or a kind such as "@file:" goes on completing.
                String replacement = reference.endsWith("/") || reference.endsWith(":") ? reference : reference + " ";
                if (replacement.endsWith(" ") && end < cur.length() && cur.charAt(end) == ' ') end++;
                String next = cur.substring(0, at) + replacement + cur.substring(end);
                hideCompletions();
                draft.setText(next);
                draft.setSelection(Math.min(next.length(), at + replacement.length()));
                // The text watcher ran before the cursor moved, so ask again from here.
                if (!replacement.endsWith(" ")) scheduleCompletion(draft.getText().toString());
            });
        });
    }

    private void renderCompletionChips(List<String> items, Consumer<String> onPick) {
        if (completionBar == null || completionList == null) return;
        completionList.removeAllViews();
        if (items.isEmpty()) {
            completionBar.setVisibility(View.GONE);
            return;
        }
        completionBar.setVisibility(View.VISIBLE);
        float d = activity.getResources().getDisplayMetrics().density;
        int gap = Math.round(6 * d);
        int padH = Math.round(10 * d);
        for (String item : items) {
            android.widget.Button chip = new android.widget.Button(activity);
            chip.setAllCaps(false);
            chip.setBackgroundResource(R.drawable.keycap_secondary);
            chip.setTextColor(activity.getColor(R.color.ink_primary));
            chip.setTypeface(android.graphics.Typeface.MONOSPACE, android.graphics.Typeface.BOLD);
            chip.setTextSize(11.5f);
            chip.setMinHeight(Math.round(40 * d));
            chip.setPadding(padH, 0, padH, 0);
            chip.setText(item);
            chip.setOnClickListener(v -> onPick.accept(item));
            android.widget.LinearLayout.LayoutParams lp = new android.widget.LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
            lp.rightMargin = gap;
            completionList.addView(chip, lp);
        }
    }

    private void applyContextUsage(JSONObject usage) {
        if (usage == null) return;
        double percent = usage.optDouble("context_percent", -1);
        long max = usage.optLong("context_max", usage.optLong("context_length", 0));
        boolean counted = usage.has("context_used") || usage.has("last_prompt_tokens");
        long used = usage.optLong("context_used", usage.optLong("last_prompt_tokens", 0));
        if (percent < 0 && max > 0 && counted) percent = used * 100.0 / max;
        if (percent >= 0) contextPercent = (int)Math.min(100, Math.round(percent));
    }

    private void showUsage() {
        if (left || !online || !attached) return;
        rpc.call("session.stats", fields("session_id", id), result -> {
            if (left || activity.isFinishing() || activity.isDestroyed()) return;
            if (result == null) {
                android.widget.Toast.makeText(activity, activity.withReason(R.string.usage_failed),
                        android.widget.Toast.LENGTH_LONG).show();
                return;
            }
            applyContextUsage(result);
            updateControlChips();
            StringBuilder sb = new StringBuilder();
            String m = text(result, "model");
            if (!m.isEmpty()) sb.append(activity.getString(R.string.usage_model, m)).append('\n');
            long input = result.optLong("input_tokens", result.optLong("prompt_tokens", 0));
            long output = result.optLong("output_tokens", result.optLong("completion_tokens", 0));
            long reasoning = result.optLong("reasoning_tokens", 0);
            long total = result.optLong("total_tokens", input + output);
            sb.append(activity.getString(R.string.usage_input, input)).append('\n');
            sb.append(activity.getString(R.string.usage_output, output)).append('\n');
            if (reasoning > 0) sb.append(activity.getString(R.string.usage_reasoning, reasoning)).append('\n');
            sb.append(activity.getString(R.string.usage_total, total));
            if (contextPercent >= 0) sb.append(" (").append(contextPercent).append("%)");
            closeAuxDialog();
            var b = new android.app.AlertDialog.Builder(activity)
                    .setTitle(R.string.usage_title)
                    .setMessage(sb.toString())
                    .setPositiveButton(android.R.string.ok, null);
            if (!running) b.setNeutralButton(R.string.compact_action, (d, w) -> compactSession());
            auxDialog = b.create();
            auxDialog.getWindow().addFlags(android.view.WindowManager.LayoutParams.FLAG_SECURE);
            auxDialog.show();
        });
    }

    private void compactSession() {
        if (left || !online || !attached || running) return;
        long started = android.os.SystemClock.uptimeMillis();
        mutate("compress", new JSONObject(), result -> {
            if (left || activity.isFinishing() || activity.isDestroyed()) return;
            if (result == null && timedOut(started)) { reportUnfinished(); return; }
            if (result == null) {
                android.widget.Toast.makeText(activity, activity.withReason(R.string.compact_failed),
                        android.widget.Toast.LENGTH_LONG).show();
                return;
            }
            android.widget.Toast.makeText(activity, R.string.compact_done, android.widget.Toast.LENGTH_SHORT).show();
            sync();
        });
    }

    private void mutate(String operation, JSONObject payload, Consumer<JSONObject> done) {
        SessionMutation.run(rpc, activity::lastGatewayErrorData, id, operation, payload,
                revision, Math.max(0L, turnGeneration), result -> {
                    if (result != null) revision = result.optLong("revision", revision);
                    done.accept(result);
                });
    }

    private void showRollback() {
        if (left || !online || !attached || running) return;
        rpc.call("rollback.list", fields("session_id", id), result -> {
            if (left || activity.isFinishing() || activity.isDestroyed()) return;
            if (result == null) {
                android.widget.Toast.makeText(activity, activity.withReason(R.string.rollback_failed),
                        android.widget.Toast.LENGTH_LONG).show();
                return;
            }
            JSONArray checkpoints = result.optJSONArray("checkpoints");
            if (checkpoints == null || checkpoints.length() == 0) {
                android.widget.Toast.makeText(activity, R.string.rollback_empty, android.widget.Toast.LENGTH_SHORT).show();
                return;
            }
            List<String> labels = new ArrayList<>();
            List<String> refs = new ArrayList<>();
            for (int i = 0; i < checkpoints.length(); i++) {
                JSONObject cp = checkpoints.optJSONObject(i);
                if (cp == null) continue;
                String ref = text(cp, "hash");
                if (ref.isEmpty()) ref = text(cp, "id");
                if (ref.isEmpty()) ref = String.valueOf(i + 1);
                String msg = text(cp, "message");
                if (msg.isEmpty()) msg = text(cp, "label");
                if (msg.isEmpty()) msg = ref;
                labels.add("#" + (i + 1) + " · " + msg);
                refs.add(ref);
            }
            if (refs.isEmpty()) {
                android.widget.Toast.makeText(activity, R.string.rollback_empty, android.widget.Toast.LENGTH_SHORT).show();
                return;
            }
            closeAuxDialog();
            auxDialog = new android.app.AlertDialog.Builder(activity)
                    .setTitle(R.string.rollback_title)
                    .setItems(labels.toArray(new String[0]), (d, which) -> showCheckpointConfirm(refs.get(which), labels.get(which)))
                    .setNegativeButton(android.R.string.cancel, null).create();
            auxDialog.getWindow().addFlags(android.view.WindowManager.LayoutParams.FLAG_SECURE);
            auxDialog.show();
        });
    }

    private void showCheckpointConfirm(String ref, String label) {
        if (left || !online || !attached) return;
        closeAuxDialog();
        auxDialog = new android.app.AlertDialog.Builder(activity)
                .setTitle(R.string.rollback_confirm)
                .setMessage(label)
                .setPositiveButton(R.string.rollback_restore, (d, w) -> {
                        if (running || submitting || !online || !attached) { notice(R.string.command_needs_idle); return; }
                        long started = android.os.SystemClock.uptimeMillis();
                        rpc.call("rollback.restore", fields("session_id", id, "hash", ref), res -> {
                            if (left || activity.isFinishing() || activity.isDestroyed()) return;
                            if (res == null && timedOut(started)) { reportUnfinished(); return; }
                            if (res == null || Boolean.FALSE.equals(res.opt("success"))) {
                                String why = text(res, "error");
                                android.widget.Toast.makeText(activity, why.isEmpty()
                                        ? activity.withReason(R.string.rollback_failed)
                                        : activity.getString(R.string.rollback_failed) + " (" + why + ")",
                                        android.widget.Toast.LENGTH_LONG).show();
                            } else {
                                android.widget.Toast.makeText(activity, R.string.rollback_done,
                                        android.widget.Toast.LENGTH_SHORT).show();
                                sync();
                            }
                        });
                })
                .setNeutralButton(R.string.rollback_diff, null)
                .setNegativeButton(android.R.string.cancel, null).create();
        auxDialog.getWindow().addFlags(android.view.WindowManager.LayoutParams.FLAG_SECURE);
        auxDialog.show();
        android.app.AlertDialog confirm = auxDialog;
        confirm.getButton(android.app.AlertDialog.BUTTON_NEUTRAL).setOnClickListener(v ->
                rpc.call("rollback.diff", fields("session_id", id, "hash", ref), res -> {
                    if (left || activity.isFinishing() || activity.isDestroyed() || auxDialog != confirm) return;
                    if (res == null) {
                        android.widget.Toast.makeText(activity, activity.withReason(R.string.rollback_failed),
                                android.widget.Toast.LENGTH_LONG).show();
                        return;
                    }
                    String diff = text(res, "diff");
                    if (diff.isEmpty()) diff = text(res, "text");
                    if (diff.isEmpty()) diff = activity.getString(R.string.rollback_no_diff);
                    closeAuxDialog();
                    auxDialog = new android.app.AlertDialog.Builder(activity)
                            .setTitle(label).setMessage(diff)
                            .setPositiveButton(android.R.string.ok, null).create();
                    auxDialog.getWindow().addFlags(android.view.WindowManager.LayoutParams.FLAG_SECURE);
                    auxDialog.show();
                }));
    }

    private void branchConversation(long throughRow) {
        if (left || !online || !attached || submitting) return;
        long started = android.os.SystemClock.uptimeMillis();
        mutate("branch", throughRow > 0 ? fields("through_message_id", throughRow) : new JSONObject(), result -> {
            if (left || activity.isFinishing() || activity.isDestroyed()) return;
            String newId = text(result, "branched_session_id");
            if (newId.isEmpty()) {
                if (result == null && timedOut(started)) notice(R.string.branch_unknown);
                else android.widget.Toast.makeText(activity, activity.withReason(R.string.branch_failed),
                        android.widget.Toast.LENGTH_LONG).show();
                return;
            }
            if (submitting || steering) {
                offerBranch(newId);
                return;
            }
            android.widget.Toast.makeText(activity, R.string.branch_created, android.widget.Toast.LENGTH_SHORT).show();
            activity.openBranchedSession(newId);
        });
    }

    /** This chat cannot be left while something is being sent, so the branch is offered instead. */
    private void offerBranch(String branch) {
        closeAuxDialog();
        auxDialog = new android.app.AlertDialog.Builder(activity)
                .setMessage(R.string.branch_ready)
                .setPositiveButton(R.string.branch_open, null)
                .setNegativeButton(android.R.string.cancel, null).create();
        auxDialog.show();
        auxDialog.getButton(android.app.AlertDialog.BUTTON_POSITIVE).setOnClickListener(v -> {
            if (submitting || steering) {
                notice(R.string.branch_busy);
                return;
            }
            closeAuxDialog();
            activity.openBranchedSession(branch);
        });
    }

    private void retryPrecedingUserMessage(int assistantIndex) {
        if (left || !online || !attached || running || submitting || loading || waiting || !prompt.isEmpty()) return;
        String userPrompt = "";
        for (int i = Math.min(assistantIndex - 1, transcript.rows.size() - 1); i >= 0; i--) {
            Message m = transcript.rows.get(i);
            if (m.mine && !m.body.trim().isEmpty()) { userPrompt = m.body; break; }
        }
        if (userPrompt.isEmpty()) {
            notice(R.string.retry_needs_history);
            return;
        }
        if (!attachments.isEmpty()) {
            android.widget.Toast.makeText(activity, R.string.retry_attachments, android.widget.Toast.LENGTH_LONG).show();
            return;
        }
        submitText(userPrompt, false, false);
    }

    private void copyMessageText(String textToCopy) {
        android.content.ClipboardManager cm = activity.getSystemService(android.content.ClipboardManager.class);
        if (cm != null) {
            cm.setPrimaryClip(android.content.ClipData.newPlainText("message", textToCopy));
            android.widget.Toast.makeText(activity, R.string.copied, android.widget.Toast.LENGTH_SHORT).show();
        }
    }

    void offline(int reason) {
        pageGeneration++;
        closeReview();
        closeErrorDialog();
        closeAuxDialog();
        hideCompletions();
        if (submitting) uncertain = true;
        loseSubscription();
        refreshDeltas.clear();
        mediaPending.clear();
        online = submitting = loading = dirty = stopping = steering = attaching = pickingModel = pickingFolder = false;
        transcript.notifyDataSetChanged();
        controls(uncertain ? R.string.unknown_result : reason);
    }

    void reconnected() {
        online = true;
        loading = false;
        sync();
    }

    String id() { return id; }
    boolean attached() { return attached; }
    boolean editing() { return submitting || steering || attaching || draft.length() > 0 || !messageDraft.isEmpty() || !attachments.isEmpty(); }
    String currentDraft() { return prompt.isEmpty() ? draft.getText().toString() : messageDraft; }
    void restoreDraft(String saved) {
        if (saved == null || saved.isEmpty()) return;
        if (prompt.isEmpty()) {
            draft.setText(saved);
            draft.setSelection(draft.length());
        } else {
            messageDraft = saved;
        }
    }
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
        if (submitting || steering) return false;
        closeReview();
        closeErrorDialog();
        closeAuxDialog();
        hideCompletions();
        loseSubscription();
        left = true;
        streamUi.removeCallbacksAndMessages(null);
        streamFlushScheduled = false;
        pickingModel = pickingFolder = steering = false;
        clearAttachments();
        mediaCache.clear();
        mediaPending.clear();
        mediaFailed.clear();
        if (online && subscription != null && !subscription.isEmpty())
            rpc.call("session.detach", fields("session_id", id, "subscription_id", subscription), ignored -> {});
        return true;
    }

    private boolean userTouchingList;
    /** The reader was at the newest message when last scrolling. */
    private boolean followTail = true;

    private void updateJumpBottom() {
        if (jumpBottom == null) return;
        boolean canDown = transcript.getCount() > 0 && messages.canScrollVertically(1);
        jumpBottom.setVisibility(canDown ? View.VISIBLE : View.GONE);
    }

    private void scrollToBottom() {
        int count = transcript.getCount();
        if (count <= 0) return;
        int last = count - 1;
        messages.setSelection(last);
        alignLastItemBottom(last);
        messages.post(() -> {
            if (left || userTouchingList || transcript.getCount() == 0) return;
            int currentLast = transcript.getCount() - 1;
            if (messages.getLastVisiblePosition() < currentLast) {
                messages.setSelection(currentLast);
                messages.post(() -> {
                    if (!left && !userTouchingList && transcript.getCount() > 0) {
                        alignLastItemBottom(transcript.getCount() - 1);
                        updateJumpBottom();
                    }
                });
            } else {
                alignLastItemBottom(currentLast);
                updateJumpBottom();
            }
        });
    }

    private void alignLastItemBottom(int last) {
        int listBottom = messages.getHeight() - messages.getPaddingBottom();
        if (listBottom <= 0) return;
        for (int iter = 0; iter < 4096; iter++) {
            if (messages.getChildCount() == 0 || messages.getLastVisiblePosition() != last) return;
            View lastChild = messages.getChildAt(messages.getChildCount() - 1);
            if (lastChild == null) return;
            int before = lastChild.getBottom();
            int overflow = before - listBottom;
            if (overflow <= 0) return;
            int maxStep = Math.max(1, messages.getHeight() - 1);
            messages.scrollListBy(Math.min(overflow, maxStep));
            if (messages.getChildCount() == 0 || messages.getLastVisiblePosition() != last) return;
            View afterChild = messages.getChildAt(messages.getChildCount() - 1);
            if (afterChild == null || afterChild.getBottom() >= before) return;
        }
    }

    private final Runnable streamFlushRunnable = this::flushStreamNow;

    private void scheduleStreamFlush(boolean immediate, boolean follow) {
        if (follow) streamFollowPending = true;
        long now = android.os.SystemClock.uptimeMillis();
        if (immediate || now - lastStreamFlushMs >= 90L) {
            flushStreamNow();
            return;
        }
        if (streamFlushScheduled) return;
        streamFlushScheduled = true;
        streamUi.postDelayed(streamFlushRunnable, Math.max(16L, 90L - (now - lastStreamFlushMs)));
    }

    private void flushStreamNow() {
        streamUi.removeCallbacks(streamFlushRunnable);
        streamFlushScheduled = false;
        if (left) return;
        lastStreamFlushMs = android.os.SystemClock.uptimeMillis();
        boolean follow = streamFollowPending;
        streamFollowPending = false;
        transcript.notifyDataSetChanged();
        if (follow && !userTouchingList && transcript.getCount() > 0) scrollToBottom();
        updateJumpBottom();
    }

    private void liveTodos(JSONObject event, JSONObject payload) {
        todoSequence = event.optLong("seq", -1);
        todoEpoch = text(event, "replay_epoch");
        todos = TurnWork.parseTodos(payload.optJSONArray("todos"));
        renderTodos();
    }

    private void endLiveWork() {
        liveWork.keepSubagents(turnSubagents);
        liveWork.clear();
        liveWorkExpanded = false;
        renderLiveWork();
    }

    private void renderLiveWork() {
        if (liveWorkHost == null) return;
        if (liveWork.isEmpty()) {
            liveWorkHost.removeAllViews();
            liveWorkHost.setVisibility(View.GONE);
            return;
        }
        liveWorkHost.setVisibility(View.VISIBLE);
        if (liveWorkHost.getChildCount() > 0) {
            liveWork.bind(liveWorkHost.getChildAt(0), true, liveWorkExpanded);
            return;
        }
        liveWorkHost.addView(liveWork.buildView(activity, true, liveWorkExpanded, () -> {
            liveWorkExpanded = !liveWorkExpanded;
            renderLiveWork();
        }));
    }

    private void renderTodos() {
        if (todoHost == null) return;
        todoHost.removeAllViews();
        if (todos.isEmpty()) {
            todoHost.setVisibility(View.GONE);
            return;
        }
        todoHost.setVisibility(View.VISIBLE);
        float d = activity.getResources().getDisplayMetrics().density;
        int done = 0;
        for (TurnWork.TodoItem item : todos) if (item.done()) done++;
        android.widget.LinearLayout card = new android.widget.LinearLayout(activity);
        card.setOrientation(android.widget.LinearLayout.VERTICAL);
        card.setBackgroundResource(R.drawable.module_panel);
        card.setTag("todo_card");

        TextView head = new TextView(activity);
        head.setTag("todo_toggle");
        head.setTypeface(android.graphics.Typeface.MONOSPACE, android.graphics.Typeface.BOLD);
        head.setTextSize(11);
        head.setTextColor(activity.getColor(R.color.ink_primary));
        head.setBackgroundResource(R.drawable.module_header);
        head.setPadding(Math.round(10 * d), Math.round(7 * d), Math.round(10 * d), Math.round(7 * d));
        head.setMinHeight(Math.round(40 * d));
        head.setGravity(Gravity.CENTER_VERTICAL);
        head.setText(activity.getString(R.string.todo_summary, done, todos.size()) + (todoExpanded ? " ▴" : " ▾"));
        head.setOnClickListener(v -> { todoExpanded = !todoExpanded; renderTodos(); });
        card.addView(head);

        if (todoExpanded) {
            android.widget.LinearLayout list = new android.widget.LinearLayout(activity);
            list.setOrientation(android.widget.LinearLayout.VERTICAL);
            list.setPadding(Math.round(10 * d), Math.round(6 * d), Math.round(10 * d), Math.round(8 * d));
            for (TurnWork.TodoItem item : todos) {
                TextView row = new TextView(activity);
                row.setTextSize(12.5f);
                row.setTextColor(activity.getColor(item.done() ? R.color.ink_hint
                        : item.inProgress() ? R.color.led_green : R.color.ink_primary));
                String mark = item.done() ? "☑ " : item.inProgress() ? "▸ " : "☐ ";
                row.setText(mark + item.text());
                row.setPadding(0, Math.round(2 * d), 0, Math.round(2 * d));
                list.addView(row);
            }
            BoundedScrollView scroll = new BoundedScrollView(activity);
            scroll.addView(list);
            card.addView(scroll);
        }
        todoHost.addView(card);
    }

    private record Message(boolean mine, String body, boolean image, int alert, TurnWork work, String time, long rowId) {
        Message withWork(TurnWork next) { return new Message(mine, body, image, alert, next, time, rowId); }
    }
    private static void render(List<Message> rows, boolean mine, String body, int alert, TurnWork work, String time, long rowId) {
        if (mine || alert > 0) { rows.add(new Message(mine, body, false, alert, null, time, rowId)); return; }
        var markers = ReplyImage.MARKER.matcher(body);
        if (!markers.find()) { rows.add(new Message(false, body, false, 0, work, time, rowId)); return; }
        TurnWork firstWork = work;
        int first = rows.size();
        int start = 0;
        do {
            String before = body.substring(start, markers.start()).trim();
            if (!before.isEmpty()) { rows.add(new Message(false, before, false, 0, firstWork, time, rowId)); firstWork = null; }
            rows.add(new Message(false, markers.group(1), true, 0, null, time, rowId));
            start = markers.end();
        } while (markers.find());
        String after = body.substring(start).trim();
        if (!after.isEmpty()) rows.add(new Message(false, after, false, 0, firstWork, time, rowId));
        else if (firstWork != null) rows.add(first, new Message(false, "", false, 0, firstWork, time, rowId));
    }

    private final class Transcript extends BaseAdapter {
        private final List<Message> rows = new ArrayList<>();
        void add(boolean mine, String body) { rows.add(new Message(mine, body, false, 0, null, "", 0)); }
        public int getCount() { return rows.size() + (stream.length() == 0 ? 0 : 1); }
        public Message getItem(int i) { return i < rows.size() ? rows.get(i) : new Message(false, stream.toString(), false, 0, null, "", 0); }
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
            View card = v.findViewById(R.id.card);
            View bar = v.findViewById(R.id.speaker_bar);
            TextView speaker = v.findViewById(R.id.speaker);
            TextView timeView = v.findViewById(R.id.msg_time);
            TextView content = v.findViewById(R.id.content);
            android.widget.LinearLayout blocks = v.findViewById(R.id.blocks);
            android.widget.LinearLayout workFold = v.findViewById(R.id.work_fold);
            View actionsBar = v.findViewById(R.id.msg_actions);
            View copyBtn = v.findViewById(R.id.msg_copy);
            View editBtn = v.findViewById(R.id.msg_edit);
            View regenBtn = v.findViewById(R.id.msg_regen);
            View branchBtn = v.findViewById(R.id.msg_branch);
            speaker.setGravity(Gravity.START);
            boolean streamingRow = i >= rows.size();
            if (timeView != null) {
                boolean hasTime = message.time != null && !message.time.isEmpty();
                timeView.setVisibility(hasTime ? View.VISIBLE : View.GONE);
                if (hasTime) {
                    timeView.setText(message.time);
                    timeView.setTextColor(activity.getColor(message.mine ? R.color.bezel_muted : R.color.ink_hint));
                }
            }
            if (actionsBar != null) {
                boolean showActions = !streamingRow && message.alert == 0 && !message.body.trim().isEmpty();
                actionsBar.setVisibility(showActions ? View.VISIBLE : View.GONE);
                if (showActions) {
                    final int pos = i;
                    if (copyBtn != null) copyBtn.setOnClickListener(x -> copyMessageText(message.body));
                    if (editBtn != null) {
                        editBtn.setVisibility(message.mine ? View.VISIBLE : View.GONE);
                        editBtn.setOnClickListener(x -> {
                            if (!draft.isEnabled()) return;
                            if (!prompt.isEmpty()) { notice(R.string.edit_after_answer); return; }
                            String unsent = draft.getText().toString();
                            draft.setText(unsent.trim().isEmpty() || unsent.equals(message.body)
                                    ? message.body : unsent + "\n" + message.body);
                            draft.setSelection(draft.length());
                        });
                    }
                    if (regenBtn != null) {
                        boolean canRegen = !message.mine && !running && online && attached;
                        regenBtn.setVisibility(!message.mine ? View.VISIBLE : View.GONE);
                        regenBtn.setEnabled(canRegen);
                        regenBtn.setOnClickListener(x -> retryPrecedingUserMessage(pos));
                    }
                    if (branchBtn != null) {
                        boolean canBranch = !message.mine && online && attached;
                        branchBtn.setVisibility(!message.mine ? View.VISIBLE : View.GONE);
                        branchBtn.setEnabled(canBranch);
                        branchBtn.setOnClickListener(x -> branchConversation(message.rowId));
                    }
                }
            }
            if (workFold != null) {
                workFold.removeAllViews();
                if (message.work != null && !message.work.isEmpty()) {
                    workFold.setVisibility(View.VISIBLE);
                    TurnWork work = message.work;
                    workFold.addView(work.buildView(activity, false, expandedWork.contains(work), () -> {
                        if (!expandedWork.add(work)) expandedWork.remove(work);
                        notifyDataSetChanged();
                    }));
                } else {
                    workFold.setVisibility(View.GONE);
                }
            }
            if (message.alert > 0) {
                if (card != null) card.setBackgroundResource(R.drawable.alert_banner);
                if (bar != null) bar.setBackgroundColor(activity.getColor(R.color.signal_vermilion_tint));
                speaker.setText(message.alert == 2 ? R.string.err_error_tag : R.string.err_interrupted_tag);
                speaker.setTextColor(activity.getColor(R.color.signal_vermilion_dark));
                content.setBackgroundColor(activity.getColor(R.color.signal_vermilion_tint));
                if (blocks != null) blocks.setBackgroundColor(activity.getColor(R.color.signal_vermilion_tint));
            } else {
                if (card != null) card.setBackgroundResource(R.drawable.msg_card);
                if (bar != null) bar.setBackgroundColor(activity.getColor(message.mine ? R.color.user_header_bg : R.color.panel_header));
                speaker.setText(message.mine ? R.string.me : R.string.app_title);
                speaker.setTextColor(activity.getColor(message.mine ? R.color.bezel_ink : R.color.ink_secondary));
                int bodyBg = activity.getColor(message.mine ? R.color.surface_elevated : R.color.panel_bg);
                content.setBackgroundColor(bodyBg);
                if (blocks != null) blocks.setBackgroundColor(bodyBg);
            }
            markdown.bind(content, blocks, message.body, !message.mine && message.alert == 0, streamingRow);
            return v;
        }
    }
}

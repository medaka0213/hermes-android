package io.github.medaka0213.hermes;

import android.content.Context;
import android.graphics.Typeface;
import android.text.TextUtils;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import java.util.ArrayList;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Set;
import org.json.JSONArray;
import org.json.JSONObject;
import static io.github.medaka0213.hermes.ChatActivity.text;

/** Structured per-turn and live agent activity: thinking, tool calls, subagents, changed files, and todos. */
final class TurnWork {
    enum StepState { RUNNING, DONE, ERROR }

    static final class ToolStep {
        final String id;
        final String name;
        String argsSummary = "";
        /** The call's arguments, kept for the result row when it does not repeat them. */
        JSONObject args;
        String outputSummary = "";
        String progress = "";
        double durationS = -1;
        StepState state = StepState.RUNNING;

        ToolStep(String id, String name) {
            this.id = id == null ? "" : id;
            this.name = name == null || name.isEmpty() ? "tool" : name;
        }
    }

    static final class SubagentStep {
        final String id;
        String label;
        String detail = "";
        String callId = "";
        StepState state = StepState.RUNNING;

        SubagentStep(String id, String label) {
            this.id = id == null ? "" : id;
            this.label = label == null || label.isEmpty() ? "subagent" : label;
        }
    }

    record TodoItem(String text, boolean done, boolean inProgress) {}

    private static final int MAX_THINKING = 16000;

    private final StringBuilder thinking = new StringBuilder();
    private String status = "";
    final List<ToolStep> tools = new ArrayList<>();
    final List<SubagentStep> subagents = new ArrayList<>();
    final Set<String> changedFiles = new LinkedHashSet<>();

    void clear() {
        thinking.setLength(0);
        status = "";
        tools.clear();
        subagents.clear();
        changedFiles.clear();
    }

    /** Appends the later part of the same turn; a call present in both keeps its later state. */
    void absorb(TurnWork later) {
        appendThinking(later.thinking.toString());
        for (ToolStep step : later.tools) {
            int at = indexOfCall(step.id);
            if (at < 0) {
                tools.add(step);
                continue;
            }
            ToolStep call = tools.set(at, step);
            if (step.args == null) step.args = call.args;
            if (step.argsSummary.isEmpty()) step.argsSummary = call.argsSummary;
            if (step.durationS < 0) step.durationS = call.durationS;
            addChanged(step.name, step.state == StepState.ERROR, step.args, null);
        }
        subagents.addAll(later.subagents);
        changedFiles.addAll(later.changedFiles);
    }

    private int indexOfCall(String id) {
        for (int i = 0; i < tools.size(); i++) {
            if (!id.isEmpty() && id.equals(tools.get(i).id)) return i;
        }
        return -1;
    }

    boolean isEmpty() {
        return thinking.length() == 0 && status.isEmpty() && tools.isEmpty() && subagents.isEmpty() && changedFiles.isEmpty();
    }

    String thinkingText() { return thinking.toString().trim(); }

    void appendThinking(String delta) {
        if (delta == null || delta.isEmpty()) return;
        int length = Math.min(delta.length(), MAX_THINKING - thinking.length());
        if (length > 0 && Character.isHighSurrogate(delta.charAt(length - 1))) length--;
        if (length > 0) thinking.append(delta, 0, length);
    }

    /** A reasoning preview, sent when no deltas streamed. */
    void offerThinking(String preview) {
        if (thinking.length() == 0) appendThinking(preview);
    }

    /** The gateway's spinner or wait notice. Each one replaces the last and an empty one clears it. */
    void setStatus(String notice) { status = clip(notice, 60); }

    void onToolStart(JSONObject payload) {
        if (payload == null) return;
        String id = text(payload, "tool_id");
        if (id.isEmpty()) id = text(payload, "id");
        String name = text(payload, "name");
        if (name.isEmpty()) name = text(payload, "tool_name");
        if (name.isEmpty()) return;
        ToolStep step = findOrAddTool(id, name);
        step.state = StepState.RUNNING;
        String preview = text(payload, "preview");
        if (preview.isEmpty()) preview = text(payload, "context");
        if (preview.isEmpty()) preview = text(payload, "args_text");
        JSONObject args = payload.optJSONObject("args");
        if (preview.isEmpty() && args != null) preview = summarizeArgs(args);
        if (!preview.isEmpty()) step.argsSummary = clip(preview, 140);
    }

    void onToolProgress(JSONObject payload) {
        if (payload == null) return;
        String id = text(payload, "tool_id");
        String name = text(payload, "name");
        if (id.isEmpty() && name.isEmpty()) return;
        ToolStep step = findOrAddTool(id, name);
        String msg = text(payload, "message");
        if (!msg.isEmpty()) step.progress = clip(msg, 120);
        else if (!payload.isNull("percent")) step.progress = Math.round(payload.optDouble("percent", 0)) + "%";
    }

    void onToolComplete(JSONObject payload) {
        if (payload == null) return;
        String id = text(payload, "tool_id");
        if (id.isEmpty()) id = text(payload, "id");
        String name = text(payload, "name");
        if (name.isEmpty()) name = text(payload, "tool_name");
        if (name.isEmpty() && id.isEmpty()) return;
        ToolStep step = findOrAddTool(id, name);
        boolean errored = payload.optBoolean("is_error") || payload.optBoolean("error")
                || "error".equalsIgnoreCase(text(payload, "status"))
                || "failed".equalsIgnoreCase(text(payload, "status"))
                || failedResult(payload.optJSONObject("result"));
        step.state = errored ? StepState.ERROR : StepState.DONE;
        step.progress = "";
        if (payload.has("duration_s") && !payload.isNull("duration_s")) {
            step.durationS = payload.optDouble("duration_s", -1);
        }
        String sum = text(payload, "summary");
        if (sum.isEmpty()) sum = text(payload, "result_text");
        if (sum.isEmpty()) sum = text(payload, "text");
        if (!sum.isEmpty()) step.outputSummary = clip(sum, 220);
        JSONObject args = payload.optJSONObject("args");
        if (step.argsSummary.isEmpty() && args != null) step.argsSummary = clip(summarizeArgs(args), 140);
        addChanged(step.name, errored, args, text(payload, "inline_diff"));
    }

    private void addChanged(String tool, boolean failed, JSONObject args, String inlineDiff) {
        String changed = extractChangedPath(tool, failed ? null : args, inlineDiff);
        if (!changed.isEmpty()) changedFiles.add(changed);
    }

    /** tool.complete carries no error flag, so a failure is read from the tool's own result. */
    private static boolean failedResult(JSONObject result) {
        return result != null && (!text(result, "error").isEmpty() || Boolean.FALSE.equals(result.opt("success")));
    }

    void onSubagentEvent(String type, JSONObject payload) {
        if (payload == null) return;
        String id = text(payload, "subagent_id");
        if (id.isEmpty()) id = text(payload, "id");
        if (id.isEmpty()) id = text(payload, "task_id");
        if (id.isEmpty() && payload.has("task_index")) id = "task:" + payload.optInt("task_index");
        String label = text(payload, "goal");
        if (label.isEmpty()) label = text(payload, "name");
        if (label.isEmpty()) label = text(payload, "role");
        SubagentStep step = null;
        for (SubagentStep s : subagents) {
            if (!id.isEmpty() && id.equals(s.id)) { step = s; break; }
        }
        if (step == null) {
            step = new SubagentStep(id, label.isEmpty() ? "Subagent" : clip(label, 60));
            step.callId = spawningCall();
            subagents.add(step);
        } else if (!label.isEmpty()) {
            step.label = clip(label, 60);
        }
        switch (type) {
            case "subagent.complete" -> {
                String status = text(payload, "status");
                step.state = payload.optBoolean("failed") || "failed".equals(status) || "error".equals(status)
                        || "timeout".equals(status) || "interrupted".equals(status)
                        ? StepState.ERROR : StepState.DONE;
                String sum = text(payload, "summary");
                if (!sum.isEmpty()) step.detail = clip(sum, 120);
            }
            case "subagent.tool" -> {
                String tn = text(payload, "tool_name");
                if (tn.isEmpty()) tn = text(payload, "tool");
                if (tn.isEmpty()) tn = text(payload, "name");
                if (!tn.isEmpty()) step.detail = tn;
            }
            case "subagent.progress", "subagent.thinking" -> {
                String msg = text(payload, "message");
                if (msg.isEmpty()) msg = text(payload, "text");
                if (!msg.isEmpty()) step.detail = clip(msg, 100);
            }
            default -> step.state = StepState.RUNNING;
        }
    }

    /** Subagent events name no call: take the newest delegation, else the newest call still running. */
    private String spawningCall() {
        String running = "";
        for (int i = tools.size() - 1; i >= 0; i--) {
            ToolStep step = tools.get(i);
            if (step.id.isEmpty()) continue;
            if (step.name.contains("delegate")) return step.id;
            if (running.isEmpty() && step.state == StepState.RUNNING) running = step.id;
        }
        return running;
    }

    void addHistoricalToolRow(JSONObject row) {
        if (row == null) return;
        String name = text(row, "name");
        if (name.isEmpty()) name = text(row, "tool_name");
        if (name.isEmpty()) return;
        String id = text(row, "tool_call_id");
        ToolStep step = null;
        for (ToolStep s : tools) {
            if (!id.isEmpty() && id.equals(s.id)) step = s;
        }
        if (step == null) {
            step = new ToolStep(id, name);
            tools.add(step);
        }
        String content = Room.extractBody(row);
        boolean errored = row.optBoolean("is_error") || "error".equals(text(row, "status"))
                || failedResult(parse(content));
        step.state = errored ? StepState.ERROR : StepState.DONE;
        step.durationS = row.optDouble("duration_s", step.durationS);
        if (!content.isEmpty()) step.outputSummary = clip(content, 200);
        JSONObject args = row.optJSONObject("args");
        if (args == null) args = row.optJSONObject("arguments");
        if (args != null) step.argsSummary = clip(summarizeArgs(args), 140);
        if (step.argsSummary.isEmpty()) step.argsSummary = clip(text(row, "context"), 140);
        addChanged(step.name, errored, args != null ? args : step.args, text(row, "inline_diff"));
    }

    private static JSONObject parse(String json) {
        if (!json.startsWith("{")) return null;
        try { return new JSONObject(json); }
        catch (org.json.JSONException notJson) { return null; }
    }

    /**
     * History rows carry no timing and no subagents, so both are restored from what was seen live,
     * matched by the call they belong to.
     */
    void restoreLive(java.util.Map<String, Double> durations, java.util.Map<String, List<SubagentStep>> delegated) {
        for (ToolStep step : tools) {
            Double seconds = durations.get(step.id);
            if (step.durationS < 0 && seconds != null) step.durationS = seconds;
            List<SubagentStep> agents = delegated.get(step.id);
            if (agents != null) {
                for (SubagentStep agent : agents) {
                    if (!subagents.contains(agent)) subagents.add(agent);
                }
            }
        }
    }

    /** Files each subagent of a finished turn under its call, so the reply in the history can find it. */
    void keepSubagents(java.util.Map<String, List<SubagentStep>> delegated) {
        for (SubagentStep agent : subagents) {
            String call = agent.callId;
            for (int i = tools.size() - 1; call.isEmpty() && i >= 0; i--) call = tools.get(i).id;
            if (!call.isEmpty()) delegated.computeIfAbsent(call, key -> new ArrayList<>()).add(agent);
        }
    }

    /** Reasoning belongs to the reply in the same row. */
    void addReasoning(JSONObject row) {
        if (row == null) return;
        String reasoning = text(row, "reasoning");
        if (reasoning.isEmpty()) reasoning = text(row, "reasoning_content");
        if (reasoning.isEmpty()) reasoning = text(row, "thinking");
        if (!reasoning.isEmpty()) appendThinking(reasoning);
    }

    /** Calls run after the row that made them, so their work belongs to the next reply. */
    void addToolCalls(JSONObject row) {
        if (row == null) return;
        JSONArray calls = row.optJSONArray("tool_calls");
        if (calls != null) {
            for (int i = 0; i < calls.length(); i++) {
                JSONObject c = calls.optJSONObject(i);
                if (c == null) continue;
                JSONObject fn = c.optJSONObject("function");
                String name = fn != null ? text(fn, "name") : text(c, "name");
                if (name.isEmpty()) continue;
                ToolStep step = findOrAddTool(text(c, "id"), name);
                step.state = StepState.DONE;
                if (fn != null) {
                    String rawArgs = text(fn, "arguments");
                    if (!rawArgs.isEmpty() && step.argsSummary.isEmpty()) {
                        try {
                            JSONObject parsed = new JSONObject(rawArgs);
                            step.args = parsed;
                            step.argsSummary = clip(summarizeArgs(parsed), 140);
                        } catch (org.json.JSONException ignored) {
                            step.argsSummary = clip(rawArgs, 140);
                        }
                    }
                }
            }
        }
    }

    static List<TodoItem> parseTodos(JSONArray arr) {
        List<TodoItem> out = new ArrayList<>();
        if (arr == null) return out;
        for (int i = 0; i < arr.length(); i++) {
            JSONObject item = arr.optJSONObject(i);
            if (item == null) continue;
            String label = text(item, "content");
            if (label.isEmpty()) label = text(item, "title");
            if (label.isEmpty()) label = text(item, "text");
            if (label.isEmpty()) continue;
            String st = text(item, "status").toLowerCase(Locale.ROOT);
            boolean done = "completed".equals(st) || "done".equals(st) || item.optBoolean("done");
            boolean active = "in_progress".equals(st) || "running".equals(st);
            out.add(new TodoItem(label, done, active));
        }
        return out;
    }

    static String extractChangedPath(String toolName, JSONObject args, String inlineDiff) {
        String lower = toolName == null ? "" : toolName.toLowerCase(Locale.ROOT);
        boolean editTool = lower.contains("write") || lower.contains("edit") || lower.contains("patch")
                || lower.contains("create_file") || lower.contains("delete_file") || lower.contains("replace");
        if (editTool && args != null) {
            for (String key : new String[]{"path", "file_path", "target_file", "filename"}) {
                String p = text(args, key);
                if (!p.isEmpty()) return p;
            }
        }
        if (inlineDiff != null && !inlineDiff.isEmpty()) {
            for (String line : inlineDiff.split("\n")) {
                if (line.startsWith("+++ b/")) return line.substring(6).trim();
                if (line.startsWith("+++ ") && !line.contains("/dev/null")) return line.substring(4).trim();
            }
        }
        return "";
    }

    private ToolStep findOrAddTool(String id, String name) {
        if (id != null && !id.isEmpty()) {
            for (ToolStep s : tools) {
                if (id.equals(s.id)) return s;
            }
        } else if (name != null && !name.isEmpty()) {
            for (int i = tools.size() - 1; i >= 0; i--) {
                ToolStep s = tools.get(i);
                if (s.state == StepState.RUNNING && name.equals(s.name)) return s;
            }
        }
        ToolStep created = new ToolStep(id, name);
        tools.add(created);
        return created;
    }

    private static String summarizeArgs(JSONObject args) {
        for (String key : new String[]{"command", "path", "file_path", "query", "pattern", "url", "goal"}) {
            String v = text(args, key);
            if (!v.isEmpty()) return v;
        }
        var keys = args.keys();
        if (keys.hasNext()) {
            String k = keys.next();
            Object v = args.opt(k);
            return k + "=" + (v == null ? "" : v.toString());
        }
        return "";
    }

    private static String clip(String s, int max) {
        if (s == null) return "";
        String clean = s.replace('\n', ' ').replace('\r', ' ').trim();
        return clean.length() <= max ? clean : clean.substring(0, Math.max(0, max - 1)) + "…";
    }

    private static String count(Context ctx, int plural, int n) {
        return ctx.getResources().getQuantityString(plural, n, n);
    }

    String summaryLine(Context ctx, boolean live) {
        List<String> parts = new ArrayList<>();
        if (live) {
            ToolStep active = null;
            int doneCount = 0;
            for (ToolStep s : tools) {
                if (s.state == StepState.RUNNING) active = s;
                else doneCount++;
            }
            if (active != null) {
                String label = ctx.getString(R.string.work_running_tool, active.name);
                if (!active.progress.isEmpty()) label += " (" + active.progress + ")";
                parts.add(label);
                if (doneCount > 0) parts.add(ctx.getString(R.string.work_done_count, doneCount));
            } else if (!tools.isEmpty()) {
                parts.add(count(ctx, R.plurals.work_tools_count, tools.size()));
            }
            if (!subagents.isEmpty()) parts.add(count(ctx, R.plurals.work_subagents_count, subagents.size()));
            if (active == null && !status.isEmpty()) parts.add(status);
            else if (active == null && thinking.length() > 0) parts.add(ctx.getString(R.string.work_thinking));
        } else {
            if (thinking.length() > 0) parts.add(ctx.getString(R.string.work_thought));
            if (!tools.isEmpty()) parts.add(count(ctx, R.plurals.work_tools_count, tools.size()));
            if (!changedFiles.isEmpty()) parts.add(count(ctx, R.plurals.work_files_count, changedFiles.size()));
            if (!subagents.isEmpty()) parts.add(count(ctx, R.plurals.work_subagents_count, subagents.size()));
        }
        return String.join(" · ", parts);
    }

    View buildView(Context ctx, boolean live, boolean expanded, Runnable onToggle) {
        float d = ctx.getResources().getDisplayMetrics().density;
        LinearLayout card = new LinearLayout(ctx);
        card.setOrientation(LinearLayout.VERTICAL);
        card.setBackgroundResource(R.drawable.module_header);
        card.setTag(live ? "live_work_fold" : "turn_work_fold");

        LinearLayout header = new LinearLayout(ctx);
        header.setOrientation(LinearLayout.HORIZONTAL);
        header.setGravity(Gravity.CENTER_VERTICAL);
        header.setMinimumHeight(Math.round(44 * d));
        header.setPadding(Math.round(10 * d), Math.round(6 * d), Math.round(10 * d), Math.round(6 * d));
        header.setClickable(true);
        header.setFocusable(true);
        header.setTag("work_fold_toggle");
        header.setOnClickListener(v -> onToggle.run());

        View dot = new View(ctx);
        dot.setTag("work_fold_dot");
        LinearLayout.LayoutParams dotLp = new LinearLayout.LayoutParams(Math.round(7 * d), Math.round(7 * d));
        dotLp.rightMargin = Math.round(7 * d);
        header.addView(dot, dotLp);

        TextView summary = new TextView(ctx);
        summary.setTag("work_fold_summary");
        summary.setTypeface(Typeface.MONOSPACE, Typeface.BOLD);
        summary.setTextSize(11.5f);
        summary.setTextColor(ctx.getColor(R.color.ink_primary));
        summary.setMaxLines(1);
        summary.setEllipsize(TextUtils.TruncateAt.END);
        header.addView(summary, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

        TextView chevron = new TextView(ctx);
        chevron.setTag("work_fold_chevron");
        chevron.setTypeface(Typeface.MONOSPACE, Typeface.BOLD);
        chevron.setTextSize(11);
        chevron.setTextColor(ctx.getColor(R.color.ink_secondary));
        chevron.setPadding(Math.round(8 * d), 0, 0, 0);
        header.addView(chevron);
        card.addView(header);
        bind(card, live, expanded);
        return card;
    }

    /** Refreshes a card made by {@link #buildView}, keeping its header view. */
    void bind(View view, boolean live, boolean expanded) {
        LinearLayout card = (LinearLayout) view;
        Context ctx = card.getContext();
        float d = ctx.getResources().getDisplayMetrics().density;
        boolean hasError = false;
        boolean hasRunning = false;
        for (ToolStep s : tools) {
            if (s.state == StepState.ERROR) hasError = true;
            if (s.state == StepState.RUNNING) hasRunning = true;
        }
        for (SubagentStep s : subagents) {
            if (s.state == StepState.ERROR) hasError = true;
            if (s.state == StepState.RUNNING) hasRunning = true;
        }
        card.findViewWithTag("work_fold_dot").setBackgroundResource(hasError ? R.drawable.led_signal
                : (live || hasRunning) ? R.drawable.led_green : R.drawable.led_muted);
        ((TextView) card.findViewWithTag("work_fold_summary")).setText(summaryLine(ctx, live));
        ((TextView) card.findViewWithTag("work_fold_chevron")).setText(expanded ? "▴" : "▾");
        // The live card's scroller is kept across updates, so reading it is not interrupted.
        ScrollView scroll = card.findViewWithTag("work_fold_scroll");
        if (!expanded || scroll == null) {
            while (card.getChildCount() > 1) card.removeViewAt(card.getChildCount() - 1);
        }

        if (expanded) {
            if (scroll == null) {
                View div = new View(ctx);
                div.setBackgroundColor(ctx.getColor(R.color.grid_hairline));
                card.addView(div, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, Math.round(1 * d)));
                if (live) {
                    scroll = new BoundedScrollView(ctx);
                    scroll.setTag("work_fold_scroll");
                    card.addView(scroll);
                }
            }

            LinearLayout body = new LinearLayout(ctx);
            body.setOrientation(LinearLayout.VERTICAL);
            body.setTag("work_fold_body");
            body.setPadding(Math.round(10 * d), Math.round(8 * d), Math.round(10 * d), Math.round(8 * d));

            String thought = thinkingText();
            if (!thought.isEmpty()) {
                TextView tTag = sectionTag(ctx, "THINKING", d);
                body.addView(tTag);
                TextView tBody = new TextView(ctx);
                tBody.setTextSize(12.5f);
                tBody.setTextColor(ctx.getColor(R.color.ink_secondary));
                tBody.setText(thought.length() > 2500 ? thought.substring(0, 2499) + "…" : thought);
                tBody.setPadding(0, Math.round(2 * d), 0, Math.round(6 * d));
                body.addView(tBody);
            }

            if (!tools.isEmpty()) {
                body.addView(sectionTag(ctx, "TOOLS", d));
                for (ToolStep s : tools) {
                    TextView row = new TextView(ctx);
                    row.setTypeface(Typeface.MONOSPACE);
                    row.setTextSize(11.5f);
                    int col = s.state == StepState.ERROR ? ctx.getColor(R.color.signal_vermilion_dark)
                            : s.state == StepState.RUNNING ? ctx.getColor(R.color.led_green)
                            : ctx.getColor(R.color.ink_primary);
                    row.setTextColor(col);
                    String glyph = s.state == StepState.ERROR ? "✗" : s.state == StepState.RUNNING ? "◌" : "✓";
                    StringBuilder line = new StringBuilder(glyph).append(' ').append(s.name);
                    if (s.durationS >= 0) line.append(String.format(Locale.US, " (%.1fs)", s.durationS));
                    if (!s.argsSummary.isEmpty()) line.append(" — ").append(s.argsSummary);
                    if (!s.progress.isEmpty()) line.append(" [").append(s.progress).append(']');
                    if (!s.outputSummary.isEmpty()) line.append("\n   → ").append(s.outputSummary);
                    row.setText(line.toString());
                    row.setPadding(0, Math.round(2 * d), 0, Math.round(3 * d));
                    body.addView(row);
                }
            }

            if (!subagents.isEmpty()) {
                body.addView(sectionTag(ctx, "SUBAGENTS", d));
                for (SubagentStep s : subagents) {
                    TextView row = new TextView(ctx);
                    row.setTypeface(Typeface.MONOSPACE);
                    row.setTextSize(11.5f);
                    row.setTextColor(ctx.getColor(R.color.ink_primary));
                    String glyph = s.state == StepState.ERROR ? "✗" : s.state == StepState.RUNNING ? "◌" : "✓";
                    String line = glyph + " " + s.label + (s.detail.isEmpty() ? "" : " · " + s.detail);
                    row.setText(line);
                    row.setPadding(0, Math.round(2 * d), 0, Math.round(3 * d));
                    body.addView(row);
                }
            }

            if (!changedFiles.isEmpty()) {
                body.addView(sectionTag(ctx, "CHANGED FILES", d));
                for (String f : changedFiles) {
                    TextView row = new TextView(ctx);
                    row.setTag("changed_file_row");
                    row.setTypeface(Typeface.MONOSPACE);
                    row.setTextSize(11.5f);
                    row.setTextColor(ctx.getColor(R.color.signal_vermilion_dark));
                    row.setText("• " + f);
                    row.setPadding(0, Math.round(1 * d), 0, Math.round(2 * d));
                    body.addView(row);
                }
            }
            if (scroll == null) {
                card.addView(body);
            } else {
                scroll.removeAllViews();
                scroll.addView(body);
            }
        }
    }

    private static TextView sectionTag(Context ctx, String label, float d) {
        TextView tv = new TextView(ctx);
        tv.setTypeface(Typeface.MONOSPACE, Typeface.BOLD);
        tv.setTextSize(10);
        tv.setLetterSpacing(0.08f);
        tv.setTextColor(ctx.getColor(R.color.ink_hint));
        tv.setText(label);
        tv.setPadding(0, Math.round(4 * d), 0, Math.round(2 * d));
        return tv;
    }
}

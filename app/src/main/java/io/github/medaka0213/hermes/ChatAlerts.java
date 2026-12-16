package io.github.medaka0213.hermes;

import android.app.Application;
import android.app.Notification;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import java.nio.charset.StandardCharsets;
import java.util.UUID;
import java.util.regex.Pattern;
import org.json.JSONArray;
import org.json.JSONObject;
import static io.github.medaka0213.hermes.ChatActivity.text;

/** Main-thread delivery. Shows room name & reply preview when unlocked; lock screen stays type-only via publicVersion. */
final class ChatAlerts {
    static final int CHAT = 31;
    static final String PREF_PREVIEW = "notify_preview";
    private static final int PREVIEW_MAX = 240;
    private static final Pattern CODE_FENCE = Pattern.compile("(?m)^```[^\\r\\n]*$");
    private static final Pattern MD_HEADING = Pattern.compile("(?m)^#{1,6}\\s+");
    private static final Pattern MD_LINK = Pattern.compile("\\[([^\\]]+)\\]\\([^)]+\\)");
    private static final Pattern MD_EMPHASIS = Pattern.compile("(\\*\\*|__|~~|`)");
    private static final Pattern TABLE_RULE = Pattern.compile("(?m)^[ \\t]*\\|[ \\t|:-]*-{3}[ \\t|:-]*(\\n|$)");
    private static final Pattern TABLE_ROW = Pattern.compile("(?m)^[ \\t]*\\|[ \\t]*(.*?)[ \\t]*\\|[ \\t]*$");
    private static final Pattern MULTI_SPACE = Pattern.compile("[ \\t]{2,}");
    private static final Pattern MULTI_NEWLINE = Pattern.compile("\\n{3,}");

    private final Application app;
    private final NotificationManager manager;
    private final SharedPreferences seen;
    private final SharedPreferences prefs;
    private final String binding;

    ChatAlerts(Application app, String binding) {
        this.app = app;
        this.binding = binding;
        manager = app.getSystemService(NotificationManager.class);
        seen = app.getSharedPreferences("chat_alerts", Context.MODE_PRIVATE);
        prefs = app.getSharedPreferences("webapp", Context.MODE_PRIVATE);
    }

    static boolean previewEnabled(SharedPreferences prefs) {
        return prefs == null || prefs.getBoolean(PREF_PREVIEW, true);
    }

    static String cleanPreview(String raw, int maxLen) {
        if (raw == null || raw.isEmpty()) return "";
        String s = raw.replace("\r\n", "\n").replace('\r', '\n');
        s = ReplyImage.MARKER.matcher(s).replaceAll("[画像]");
        s = CODE_FENCE.matcher(s).replaceAll("");
        s = TABLE_RULE.matcher(s).replaceAll("");
        s = TABLE_ROW.matcher(s).replaceAll("$1");
        s = MD_HEADING.matcher(s).replaceAll("");
        s = MD_LINK.matcher(s).replaceAll("$1");
        s = MD_EMPHASIS.matcher(s).replaceAll("");
        s = MULTI_SPACE.matcher(s).replaceAll(" ");
        s = MULTI_NEWLINE.matcher(s).replaceAll("\n\n").trim();
        if (s.length() > maxLen) s = s.substring(0, Math.max(0, maxLen - 1)).trim() + "…";
        return s;
    }

    static String extractPreview(String type, JSONObject payload) {
        if (payload == null) return "";
        return switch (type) {
            case "message.complete" -> {
                if (Room.failed(payload)) {
                    JSONObject surface = payload.optJSONObject("error_surface");
                    JSONObject billing = payload.optJSONObject("billing");
                    String err = text(surface, "message");
                    if (err.isEmpty()) err = text(billing, "message");
                    if (err.isEmpty()) err = text(payload, "error");
                    if (err.isEmpty()) err = text(payload, "failure_reason");
                    if (err.isEmpty()) err = text(payload, "message");
                    yield cleanPreview(err, PREVIEW_MAX);
                }
                String reply = text(payload, "text");
                if (reply.isEmpty()) reply = text(payload, "rendered");
                yield cleanPreview(reply, PREVIEW_MAX);
            }
            case "clarify.request" -> {
                String q = text(payload, "question");
                JSONArray choices = payload.optJSONArray("choices");
                if (choices != null && choices.length() > 0) {
                    StringBuilder sb = new StringBuilder(q);
                    sb.append("\n");
                    int count = Math.min(choices.length(), 4);
                    for (int i = 0; i < count; i++) {
                        if (i > 0) sb.append(" / ");
                        sb.append(choices.optString(i));
                    }
                    q = sb.toString();
                }
                yield cleanPreview(q, PREVIEW_MAX);
            }
            case "approval.request" -> {
                String desc = cleanPreview(text(payload, "description"), PREVIEW_MAX);
                String cmd = text(payload, "command").replace("\r\n", "\n").replace('\r', '\n').trim();
                StringBuilder sb = new StringBuilder();
                if (!desc.isEmpty()) sb.append(desc);
                if (!cmd.isEmpty()) {
                    if (sb.length() > 0) sb.append("\n");
                    sb.append("$ ").append(cmd);
                }
                String out = sb.toString().trim();
                if (out.length() > PREVIEW_MAX) out = out.substring(0, PREVIEW_MAX - 1).trim() + "…";
                yield out;
            }
            default -> "";
        };
    }

    private static String key(String value) {
        return UUID.nameUUIDFromBytes(value.getBytes(StandardCharsets.UTF_8)).toString();
    }

    private boolean notify(String id, int label, String roomTitle, String preview) {
        if (!manager.areNotificationsEnabled()) return false;
        String tag = key(binding + ":" + id);
        Intent tap = new Intent(app, ChatActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP | Intent.FLAG_ACTIVITY_SINGLE_TOP)
                .addCategory(tag).putExtra("conversation", id).putExtra("binding", binding);
        PendingIntent click = PendingIntent.getActivity(app, CHAT, tap,
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        String typeLabel = app.getString(label);
        Notification publicVersion = new Notification.Builder(app, TrialApp.CHANNEL)
                .setContentTitle(typeLabel).setSmallIcon(R.drawable.wing)
                .setVisibility(Notification.VISIBILITY_PUBLIC).build();
        Notification.Builder builder = new Notification.Builder(app, TrialApp.CHANNEL)
                .setSmallIcon(R.drawable.wing)
                .setVisibility(Notification.VISIBILITY_PRIVATE)
                .setPublicVersion(publicVersion)
                .setAutoCancel(true)
                .setContentIntent(click);
        boolean rich = previewEnabled(prefs) && !id.isEmpty();
        String title = rich && roomTitle != null && !roomTitle.trim().isEmpty() ? roomTitle.trim() : "";
        String body = rich && preview != null && !preview.trim().isEmpty() ? preview.trim() : "";
        if (!title.isEmpty()) {
            builder.setContentTitle(title);
            builder.setSubText(typeLabel);
            builder.setContentText(body.isEmpty() ? typeLabel : body);
            if (!body.isEmpty()) builder.setStyle(new Notification.BigTextStyle().bigText(body));
        } else if (!body.isEmpty()) {
            builder.setContentTitle(typeLabel);
            builder.setContentText(body);
            builder.setStyle(new Notification.BigTextStyle().bigText(body));
        } else {
            builder.setContentTitle(typeLabel);
        }
        manager.notify(tag, CHAT, builder.build());
        return true;
    }

    void read(String id) { manager.cancel(key(binding + ":" + id), CHAT); }

    void redactActive() {
        for (android.service.notification.StatusBarNotification sbn : manager.getActiveNotifications()) {
            if (sbn.getId() != CHAT) continue;
            Notification n = sbn.getNotification();
            Notification pub = n == null ? null : n.publicVersion;
            if (pub != null && n.contentIntent != null) {
                CharSequence genericTitle = pub.extras == null ? null : pub.extras.getCharSequence(Notification.EXTRA_TITLE);
                if (genericTitle != null && genericTitle.length() > 0) {
                    Notification.Builder rebuilt = new Notification.Builder(app, TrialApp.CHANNEL)
                            .setSmallIcon(R.drawable.wing)
                            .setContentTitle(genericTitle)
                            .setVisibility(Notification.VISIBILITY_PRIVATE)
                            .setPublicVersion(pub)
                            .setAutoCancel(true)
                            .setContentIntent(n.contentIntent);
                    manager.notify(sbn.getTag(), CHAT, rebuilt.build());
                    continue;
                }
            }
            manager.cancel(sbn.getTag(), CHAT);
        }
    }

    void test() { notify("", R.string.notify_test, "", ""); }

    private void remember(String tag, String epoch, long seq) {
        if (!epoch.isEmpty() && seq >= 0)
            seen.edit().putString("epoch:" + tag, epoch).putLong("position:" + tag, seq).apply();
    }

    void event(JSONObject event) {
        String id = text(event, "session_id");
        JSONObject payload = event.optJSONObject("payload");
        if (id.isEmpty() || payload == null) return;
        String type = text(event, "type");
        String tag = key(binding + ":" + id);
        long seq = event.optLong("seq", -1);
        String epoch = text(event, "replay_epoch");
        String position = "position:" + tag;
        if (seq >= 0 && !epoch.isEmpty() && epoch.equals(seen.getString("epoch:" + tag, null))
                && seq <= seen.getLong(position, -1)) return;
        String stamp;
        int label;
        switch (type) {
            case "message.complete" -> {
                String admission = text(payload, "admission_id");
                if (admission.isEmpty()) admission = text(event, "admission_id");
                stamp = "end:" + key(admission.isEmpty() ? text(event, "replay_epoch") + ":" + event.optLong("seq") : admission);
                if (Room.failed(payload)) label = R.string.notify_error;
                else if ("completed".equals(text(payload, "outcome")) || "complete".equals(text(payload, "status")))
                    label = R.string.notify_done;
                else return;
            }
            case "clarify.request", "approval.request", "clarify.settled", "approval.settled" -> {
                String prompt = text(payload, "prompt_id");
                if (prompt.isEmpty()) return;
                stamp = "ask:" + key(type.substring(0, type.indexOf('.')) + ":"
                        + payload.optLong("execution_generation") + ":" + prompt);
                if (type.endsWith(".settled")) {
                    remember(tag, epoch, seq);
                    if (stamp.equals(seen.getString(tag, null))) manager.cancel(tag, CHAT);
                    return;
                }
                label = type.startsWith("clarify") ? R.string.notify_question : R.string.notify_approval;
            }
            default -> { return; }
        }
        TrialApp trialApp = app instanceof TrialApp t ? t : null;
        boolean viewing = trialApp != null && id.equals(trialApp.visibleChat);
        if (stamp.equals(seen.getString(tag, null))) {
            remember(tag, epoch, seq);
            return;
        }
        String roomTitle = text(event, "title");
        if (roomTitle.isEmpty()) roomTitle = text(payload, "title");
        if (roomTitle.isEmpty() && trialApp != null) roomTitle = trialApp.sessionTitles.getOrDefault(id, "");
        String preview = extractPreview(type, payload);
        if (viewing) {
            remember(tag, epoch, seq);
            seen.edit().putString(tag, stamp).apply();
            read(id);
        } else if (notify(id, label, roomTitle, preview)) {
            remember(tag, epoch, seq);
            seen.edit().putString(tag, stamp).apply();
        }
    }
}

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
import org.json.JSONObject;
import static io.github.medaka0213.hermes.ChatActivity.text;

/** Main-thread delivery. No conversation text in Android notifications or stored deduplication keys. */
final class ChatAlerts {
    static final int CHAT = 31;
    private final Application app;
    private final NotificationManager manager;
    private final SharedPreferences seen;
    private final String binding;

    ChatAlerts(Application app, String binding) {
        this.app = app;
        this.binding = binding;
        manager = app.getSystemService(NotificationManager.class);
        seen = app.getSharedPreferences("chat_alerts", Context.MODE_PRIVATE);
    }

    private static String key(String value) {
        return UUID.nameUUIDFromBytes(value.getBytes(StandardCharsets.UTF_8)).toString();
    }

    private boolean notify(String id, int label) {
        if (!manager.areNotificationsEnabled()) return false;
        String tag = key(binding + ":" + id);
        Intent tap = new Intent(app, ChatActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP | Intent.FLAG_ACTIVITY_SINGLE_TOP)
                .addCategory(tag).putExtra("conversation", id).putExtra("binding", binding);
        PendingIntent click = PendingIntent.getActivity(app, CHAT, tap,
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        Notification n = new Notification.Builder(app, TrialApp.CHANNEL)
                .setContentTitle(app.getString(label)).setSmallIcon(R.drawable.wing)
                .setVisibility(Notification.VISIBILITY_PRIVATE).setContentIntent(click).build();
        manager.notify(tag, CHAT, n);
        return true;
    }

    void read(String id) { manager.cancel(key(binding + ":" + id), CHAT); }

    void test() { notify("", R.string.notify_test); }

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
        boolean viewing = id.equals(((TrialApp)app).visibleChat);
        if (stamp.equals(seen.getString(tag, null))) {
            remember(tag, epoch, seq);
            return;
        }
        if (viewing) {
            remember(tag, epoch, seq);
            seen.edit().putString(tag, stamp).apply();
            read(id);
        } else if (notify(id, label)) {
            remember(tag, epoch, seq);
            seen.edit().putString(tag, stamp).apply();
        }
    }
}
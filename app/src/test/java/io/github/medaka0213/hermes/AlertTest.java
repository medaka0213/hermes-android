package io.github.medaka0213.hermes;

import android.app.Notification;
import android.app.NotificationManager;
import android.content.Intent;
import android.os.Looper;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.json.JSONObject;
import static org.robolectric.Shadows.shadowOf;
import static org.junit.Assert.*;
import static io.github.medaka0213.hermes.Gateway.fields;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, qualifiers = "ja-rJP-w360dp-h760dp-port")
public class AlertTest {
    private static final String ORIGIN = "https://home.example.org";

    @Test public void backgroundReplyShowsRoomNameAndCleanedPreviewWhileLockScreenStaysGeneric() {
        try (var screen = ChatTest.open(ORIGIN)) {
            ChatActivity a = screen.get();
            TrialApp app = (TrialApp)a.getApplication();
            app.sessionTitles.put("pc-chat", "デプロイ調査");
            var notifications = a.getSystemService(NotificationManager.class);
            var alerts = new ChatAlerts(app, "binding");
            JSONObject event = fields("type", "message.complete", "session_id", "pc-chat", "seq", 42,
                    "payload", fields("status", "complete", "admission_id", "turn",
                            "text", "## 結果\n**成功**しました。詳細は[ログ](https://example.org)を確認してください。"));
            alerts.event(event);
            alerts.event(event);
            var posted = notifications.getActiveNotifications();
            assertEquals(1, posted.length);
            Notification n = posted[0].getNotification();
            assertEquals("デプロイ調査", n.extras.getString(Notification.EXTRA_TITLE));
            assertEquals("作業が完了しました", n.extras.getString(Notification.EXTRA_SUB_TEXT));
            String body = n.extras.getString(Notification.EXTRA_TEXT);
            assertNotNull(body);
            assertTrue(body.contains("成功しました"));
            assertFalse(body.contains("**"));
            assertEquals(Notification.VISIBILITY_PRIVATE, n.visibility);
            assertNotNull(n.publicVersion);
            assertEquals("作業が完了しました", n.publicVersion.extras.getString(Notification.EXTRA_TITLE));
            assertFalse(n.publicVersion.extras.toString().contains("デプロイ調査"));
            assertFalse(n.publicVersion.extras.toString().contains("成功"));
            assertNull(n.actions);
            Intent tap = shadowOf(n.contentIntent).getSavedIntent();
            assertEquals(ChatActivity.class.getName(), tap.getComponent().getClassName());
            assertEquals("pc-chat", tap.getStringExtra("conversation"));
            assertEquals("binding", tap.getStringExtra("binding"));
            assertFalse(tap.hasExtra("text"));
            assertNull(tap.getData());
        }
    }

    @Test public void previewPreferenceOffHidesRoomNameAndMessageText() {
        try (var screen = ChatTest.open(ORIGIN)) {
            ChatActivity a = screen.get();
            TrialApp app = (TrialApp)a.getApplication();
            app.sessionTitles.put("pc-chat", "秘密ルーム");
            app.getSharedPreferences("webapp", 0).edit().putBoolean(ChatAlerts.PREF_PREVIEW, false).apply();
            var notifications = a.getSystemService(NotificationManager.class);
            var alerts = new ChatAlerts(app, "binding");
            alerts.event(fields("type", "message.complete", "session_id", "pc-chat", "seq", 1,
                    "payload", fields("status", "complete", "admission_id", "t1", "text", "private text")));
            Notification n = notifications.getActiveNotifications()[0].getNotification();
            assertEquals("作業が完了しました", n.extras.getString(Notification.EXTRA_TITLE));
            assertFalse(n.extras.toString().contains("秘密ルーム"));
            assertFalse(n.extras.toString().contains("private text"));
        }
    }

    @Test public void distinguishesQuestionApprovalAndFailureAndIgnoresProgress() {
        try (var screen = ChatTest.open(ORIGIN)) {
            var a = screen.get();
            TrialApp app = (TrialApp)a.getApplication();
            app.sessionTitles.put("pc", "Build Fix");
            var manager = a.getSystemService(NotificationManager.class);
            var alerts = new ChatAlerts(app, "binding");
            JSONObject body = fields("execution_generation", 2, "prompt_id", "ask",
                    "question", "Which branch?", "command", "rm -rf build");
            alerts.event(fields("type", "tool.complete", "session_id", "pc", "payload", body));
            assertEquals(0, manager.getActiveNotifications().length);
            alerts.event(fields("type", "clarify.request", "session_id", "pc", "payload", body));
            assertEquals(1, manager.getActiveNotifications().length);
            Notification qn = manager.getActiveNotifications()[0].getNotification();
            assertEquals("Build Fix", qn.extras.getString(Notification.EXTRA_TITLE));
            assertEquals("追加の質問があります", qn.extras.getString(Notification.EXTRA_SUB_TEXT));
            assertTrue(qn.extras.getString(Notification.EXTRA_TEXT).contains("Which branch?"));
            assertEquals("追加の質問があります", qn.publicVersion.extras.getString(Notification.EXTRA_TITLE));
            alerts.event(fields("type", "clarify.settled", "session_id", "pc", "payload", body));
            assertEquals(0, manager.getActiveNotifications().length);
            alerts.event(fields("type", "approval.request", "session_id", "pc", "payload", body));
            Notification approval = manager.getActiveNotifications()[0].getNotification();
            assertEquals("Build Fix", approval.extras.getString(Notification.EXTRA_TITLE));
            assertEquals("承認を待っています", approval.extras.getString(Notification.EXTRA_SUB_TEXT));
            assertTrue(approval.extras.getString(Notification.EXTRA_TEXT).contains("rm -rf build"));
            assertFalse(approval.publicVersion.extras.toString().contains("rm -rf build"));
            alerts.event(fields("type", "message.complete", "session_id", "pc", "payload",
                    fields("outcome", "failed", "admission_id", "error", "error", "Rate limit exceeded")));
            assertEquals(1, manager.getActiveNotifications().length);
            Notification fn = manager.getActiveNotifications()[0].getNotification();
            assertEquals("Build Fix", fn.extras.getString(Notification.EXTRA_TITLE));
            assertEquals("作業が失敗しました", fn.extras.getString(Notification.EXTRA_SUB_TEXT));
            assertTrue(fn.extras.getString(Notification.EXTRA_TEXT).contains("Rate limit exceeded"));
        }
    }

    @Test public void readingOneThreadDoesNotMuteOthersOrRepeatNotificationsAfterRestart() {
        try (var screen = ChatTest.open(ORIGIN)) {
            var a = screen.get();
            var manager = a.getSystemService(NotificationManager.class);
            var app = (TrialApp)a.getApplication();
            ChatAlerts alerts = new ChatAlerts(app, "binding");
            app.visibleChat = "here";
            JSONObject payload = fields("status", "complete", "admission_id", "turn");
            alerts.event(fields("type", "message.complete", "session_id", "here", "payload", payload));
            assertEquals(0, manager.getActiveNotifications().length);
            JSONObject other = fields("type", "message.complete", "session_id", "elsewhere", "payload", payload);
            alerts.event(other);
            assertEquals(1, manager.getActiveNotifications().length);
            alerts.read("elsewhere");
            new ChatAlerts(app, "binding").event(other);
            assertEquals(0, manager.getActiveNotifications().length);
        }
    }

    @Test public void aGrantedAppPermissionStartsTheReceiverWithoutAnotherPromptAndForgetStopsIt() {
        try (var screen = ChatTest.open(ORIGIN)) {
            ChatActivity a = screen.get();
            TrialApp app = (TrialApp)a.getApplication();
            shadowOf(app).grantPermissions(android.Manifest.permission.POST_NOTIFICATIONS);
            app.access.login(ORIGIN, new Gateway.Cookies(ORIGIN), "qa");
            a.notifications();
            assertNull(shadowOf(a).getLastRequestedPermission());
            Intent service = shadowOf(app).getNextStartedService();
            assertNotNull(service);
            assertEquals(ChatService.class.getName(), service.getComponent().getClassName());
            new ChatAlerts(app, app.access.binding()).test();
            assertEquals(1, app.notifications.getActiveNotifications().length);
            try (var settings = org.robolectric.Robolectric.buildActivity(MainActivity.class).setup()) {
                settings.get().findViewById(R.id.change).performClick();
                settings.get().findViewById(R.id.forget).performClick();
            }
            assertTrue(app.access.binding().isEmpty());
            assertEquals(0, app.notifications.getActiveNotifications().length);
        }
    }

    @Test public void oldNotificationCannotOpenADifferentLogin() {
        try (var screen = ChatTest.open(ORIGIN)) {
            var bad = new Intent().putExtra("binding", "old").putExtra("conversation", "pc-chat");
            try (var tap = org.robolectric.Robolectric.buildActivity(ChatActivity.class, bad).setup()) {
                assertTrue(tap.get().isFinishing());
            }
        }
    }

    @Test public void olderRequestsCannotReplaceNewerResultsOnDelayedReplay() {
        try (var screen = ChatTest.open(ORIGIN)) {
            var app = (TrialApp)screen.get().getApplication();
            ChatAlerts alerts = new ChatAlerts(app, "binding");
            alerts.event(fields("type", "message.complete", "session_id", "pc", "seq", 30,
                    "replay_epoch", "E", "payload", fields("status", "complete", "admission_id", "finished")));
            alerts.event(fields("type", "approval.request", "session_id", "pc", "seq", 10,
                    "replay_epoch", "E", "payload", fields("prompt_id", "already-settled")));
            assertEquals("作業が完了しました", app.notifications.getActiveNotifications()[0].getNotification().extras
                    .getString(Notification.EXTRA_TITLE));
        }
    }

    @Test public void redactsActiveNotificationsWhenPreviewsDisabled() {
        try (var screen = ChatTest.open(ORIGIN)) {
            var app = (TrialApp)screen.get().getApplication();
            app.sessionTitles.put("pc", "Private Secret Room");
            ChatAlerts alerts = new ChatAlerts(app, "binding");
            alerts.event(fields("type", "message.complete", "session_id", "pc", "seq", 31,
                    "replay_epoch", "E", "payload", fields("status", "complete", "admission_id", "done-1",
                            "text", "Sensitive summary text")));
            var before = app.notifications.getActiveNotifications()[0].getNotification();
            assertEquals("Private Secret Room", before.extras.getString(Notification.EXTRA_TITLE));

            alerts.redactActive();
            var after = app.notifications.getActiveNotifications()[0].getNotification();
            assertEquals("作業が完了しました", after.extras.getString(Notification.EXTRA_TITLE));
            assertNull(after.extras.getCharSequence(Notification.EXTRA_TEXT));
            assertNotNull(after.contentIntent);
        }
    }

    @Test public void tablesReadAsPlainRowsInAPreview() {
        assertEquals("結果\n項目 | 時間\nテスト | 48s\nrun a | b", ChatAlerts.cleanPreview(
                "## 結果\n\n| 項目 | 時間 |\n|:-----|-----:|\n| テスト | 48s |\nrun a | b", 240).replace("\n\n", "\n"));
    }

    @Test public void approvalCommandPreviewPreservesLiteralSymbols() {
        String preview = ChatAlerts.extractPreview("approval.request",
                fields("description", "**Delete** old backup", "command", "rm -rf cache__backup `tmp`"));
        assertEquals("Delete old backup\n$ rm -rf cache__backup `tmp`", preview);
    }
}

package io.github.medaka0213.hermes.lite;

import android.Manifest;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.net.Uri;
import android.os.Build;
import android.os.PowerManager;
import android.service.notification.StatusBarNotification;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.RandomAccessFile;
import java.nio.channels.FileLock;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;

/**
 * What the app and its receiving service share: the switches, kept as files so that each process
 * reads them anew, and the notifications.
 */
final class Notices {
    /** The kinds of alert, as the native watcher numbers them; TEST is this side's own. */
    static final int REPLY = 0, FAILED = 1, QUESTION = 2, APPROVAL = 3, TEST = 4, SIGN_IN = 5;
    static final String CONNECTION = "connection";
    private static final String REPLIES = "replies", REQUESTS = "requests";
    private static final int ALERT_ID = 31;
    static final int ONGOING_ID = 32;

    /** Files of the app's own storage. */
    private static final String WANTED = "notify", PRIVATE = "notify-private", VIEWING = "viewing", MEMORY = "watch.json";
    /** How often reception was ended, and the lock the processes take around it. */
    private static final String ENDED = "reception-ended", LOCK = "reception.lock";

    private Notices() {}

    static boolean wanted(Context context) {
        return new File(context.getFilesDir(), WANTED).exists();
    }

    static void setWanted(Context context, boolean wanted) {
        mark(context, WANTED, wanted);
    }

    /** Whether a notification shows the conversation's name and words (the lock screen never does). */
    static boolean preview(Context context) {
        return !new File(context.getFilesDir(), PRIVATE).exists();
    }

    static void setPreview(Context context, boolean preview) {
        mark(context, PRIVATE, !preview);
    }

    private static void mark(Context context, String name, boolean there) {
        File file = new File(context.getFilesDir(), name);
        if (there) {
            write(context, name, "");
        } else {
            file.delete();
        }
    }

    static String read(Context context, String name) {
        try {
            return new String(Files.readAllBytes(new File(context.getFilesDir(), name).toPath()), StandardCharsets.UTF_8);
        } catch (IOException absent) {
            return null;
        }
    }

    private static void write(Context context, String name, String text) {
        File part = new File(context.getFilesDir(), name + ".part");
        try (FileOutputStream out = new FileOutputStream(part)) {
            out.write(text.getBytes(StandardCharsets.UTF_8));
        } catch (IOException full) {
            part.delete();
            return;
        }
        part.renameTo(new File(context.getFilesDir(), name));
    }

    static String memory(Context context) {
        return read(context, MEMORY);
    }

    static void remember(Context context, String memory) {
        write(context, MEMORY, memory);
    }

    /** The conversation on screen, or none. */
    static void setViewing(Context context, String session) {
        if (session == null || session.isEmpty()) {
            new File(context.getFilesDir(), VIEWING).delete();
        } else {
            // With the process that shows it: one that died could not take this back.
            write(context, VIEWING, session + "\n" + android.os.Process.myPid());
            cancel(context, session);
        }
    }

    /** Whether {@code session} is on the screen of a process still running. */
    private static boolean viewing(Context context, String session) {
        String kept = read(context, VIEWING);
        int end = kept == null ? -1 : kept.lastIndexOf('\n');
        return end >= 0 && kept.substring(0, end).equals(session) && new File("/proc/" + kept.substring(end + 1)).exists();
    }

    /** How often reception has been ended: what was started before the last time writes nothing. */
    static long ended(Context context) {
        String count = read(context, ENDED);
        try {
            return count == null ? 0 : Long.parseLong(count);
        } catch (NumberFormatException garbled) {
            return 0;
        }
    }

    /**
     * Runs {@code work}, one that writes what reception keeps, unless reception has been ended
     * since {@code since} ({@link #ended}). It cannot be ended while the work runs: the app and
     * its receiving service are two processes.
     */
    static void during(Context context, long since, Runnable work) {
        locked(context, () -> {
            if (ended(context) == since) {
                work.run();
            }
        });
    }

    private static synchronized void locked(Context context, Runnable work) {
        File file = new File(context.getFilesDir(), LOCK);
        try (RandomAccessFile held = new RandomAccessFile(file, "rw"); FileLock lock = held.getChannel().lock()) {
            work.run();
        } catch (IOException unlockable) {
            // Without the lock nothing is written.
        }
    }

    /** Reception ended: what was seen is forgotten, and its notifications go. */
    static void forget(Context context) {
        locked(context, () -> {
            write(context, ENDED, Long.toString(ended(context) + 1));
            clear(context);
        });
    }

    private static void clear(Context context) {
        new File(context.getFilesDir(), MEMORY).delete();
        NotificationManager manager = context.getSystemService(NotificationManager.class);
        for (StatusBarNotification shown : manager.getActiveNotifications()) {
            if (shown.getId() == ALERT_ID) {
                manager.cancel(shown.getTag(), ALERT_ID);
            }
        }
    }

    static void channels(Context context) {
        NotificationManager manager = context.getSystemService(NotificationManager.class);
        manager.createNotificationChannel(
                new NotificationChannel(REPLIES, "返信と完了", NotificationManager.IMPORTANCE_DEFAULT));
        manager.createNotificationChannel(
                new NotificationChannel(REQUESTS, "質問と承認", NotificationManager.IMPORTANCE_HIGH));
        manager.createNotificationChannel(
                new NotificationChannel(CONNECTION, "バックグラウンド受信", NotificationManager.IMPORTANCE_LOW));
    }

    /** Whether the system lets the alerts through. */
    static boolean allowed(Context context) {
        NotificationManager manager = context.getSystemService(NotificationManager.class);
        boolean permitted = Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU
                || context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED;
        return permitted && manager.areNotificationsEnabled();
    }

    private static String label(int kind) {
        switch (kind) {
            case REPLY: return "返信が届きました";
            case FAILED: return "作業が失敗しました";
            case QUESTION: return "追加の質問があります";
            case APPROVAL: return "承認を待っています";
            case SIGN_IN: return "通知を受け取るには、アプリでサインインしてください";
            default: return "テスト通知です";
        }
    }

    static void cancel(Context context, String session) {
        context.getSystemService(NotificationManager.class).cancel(session, ALERT_ID);
    }

    /** Shows one alert for a conversation, over its earlier one, unless the reader is looking at it. */
    static void alert(Context context, int kind, String session, String title, String body) {
        if (viewing(context, session) && context.getSystemService(PowerManager.class).isInteractive()) {
            cancel(context, session);
            return;
        }
        Intent open = new Intent(context, HermesActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                // Its own for each conversation, so that one notification never opens another's.
                .setData(Uri.fromParts("hermes-conversation", session, null));
        if (kind != TEST && kind != SIGN_IN) {
            open.putExtra(HermesActivity.CONVERSATION, session);
        }
        PendingIntent tap = PendingIntent.getActivity(context, 0, open,
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        String channel = kind == QUESTION || kind == APPROVAL ? REQUESTS : REPLIES;
        String type = label(kind);
        // The lock screen says only what kind of thing happened.
        Notification locked = new Notification.Builder(context, channel)
                .setSmallIcon(R.drawable.ic_notify)
                .setContentTitle(type)
                .setVisibility(Notification.VISIBILITY_PUBLIC)
                .build();
        Notification.Builder builder = new Notification.Builder(context, channel)
                .setSmallIcon(R.drawable.ic_notify)
                .setVisibility(Notification.VISIBILITY_PRIVATE)
                .setPublicVersion(locked)
                .setCategory(Notification.CATEGORY_MESSAGE)
                // A group of its own: bundled by the system, a tap would open the app's list
                // instead of the conversation.
                .setGroup("conversation:" + session)
                .setAutoCancel(true)
                .setContentIntent(tap);
        boolean preview = preview(context);
        String name = preview ? title.trim() : "";
        String words = preview ? body.trim() : "";
        builder.setContentTitle(name.isEmpty() ? type : name);
        if (!name.isEmpty()) {
            builder.setSubText(type);
        }
        if (!words.isEmpty()) {
            builder.setContentText(words);
            builder.setStyle(new Notification.BigTextStyle().bigText(words));
        } else if (!name.isEmpty()) {
            builder.setContentText(type);
        }
        context.getSystemService(NotificationManager.class).notify(session, ALERT_ID, builder.build());
    }
}

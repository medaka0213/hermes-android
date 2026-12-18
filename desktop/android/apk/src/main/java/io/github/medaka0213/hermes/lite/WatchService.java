package io.github.medaka0213.hermes.lite;

import android.app.Notification;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Intent;
import android.os.IBinder;

import org.json.JSONObject;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.nio.file.Files;
import java.util.Objects;

/**
 * Receives what happens in the account's conversations while the app is not open, in a process of
 * its own (the app's ends with its window). The connection and the rules are native
 * (desktop/core/src/watch.rs); this class holds the foreground notice and does what the native code
 * cannot: the saved sign-in and the notifications.
 */
public final class WatchService extends Service {
    /** The connection's states, as the native watcher numbers them. */
    private static final int CONNECTING = 0, WATCHING = 1, RETRYING = 2, SIGN_IN = 3;

    /** What the watcher started last calls, or null when none runs. */
    private Receiver receiver;
    /** As the watcher last said: a later start of the service shows it again. */
    private volatile int state = CONNECTING;

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        Notices.channels(this);
        try {
            // Wanted at once after startForegroundService, also when it is to stop right away.
            startForeground(Notices.ONGOING_ID, ongoing(state));
        } catch (RuntimeException refused) {
            stopSelf();
            return START_NOT_STICKY;
        }
        if (!Notices.wanted(this) || !Notices.allowed(this)) {
            stopSelf();
            return START_NOT_STICKY;
        }
        // Also anew when reception was ended and wanted again while this service still stood, and
        // when another account has signed in: a connection that stays up never reads the sign-in again.
        String account = account();
        boolean switched = receiver != null && !Objects.equals(receiver.account, account);
        if (receiver == null || receiver.since != Notices.ended(this) || switched) {
            if (receiver != null) {
                nativeStop();
            }
            // The alerts of the account that was signed out of go, with what was seen of it.
            if (switched) {
                Notices.forget(this);
            }
            System.loadLibrary("hermes_android");
            receiver = new Receiver(Notices.ended(this), account);
            nativeStart(receiver);
        }
        return START_STICKY;
    }

    /** The saved sign-in, unsealed; null when there is none or it cannot be read. */
    private byte[] savedLogin() {
        try {
            return Keys.unseal(Files.readAllBytes(new File(getFilesDir(), "login").toPath()));
        } catch (IOException absent) {
            return null;
        }
    }

    /** The account of the saved sign-in ("origin#user"), or null when there is none. */
    private String account() {
        byte[] plain = savedLogin();
        if (plain == null) {
            return null;
        }
        try {
            JSONObject saved = new JSONObject(new String(plain, java.nio.charset.StandardCharsets.UTF_8));
            return saved.getString("origin") + "#" + saved.getString("user");
        } catch (org.json.JSONException unreadable) {
            return null;
        }
    }

    @Override
    public void onDestroy() {
        if (receiver != null) {
            nativeStop();
            receiver = null;
        }
        super.onDestroy();
    }

    private Notification ongoing(int state) {
        String text = state == WATCHING ? "通知：受信中" : state == RETRYING ? "通知：再接続中…" : "通知：接続中…";
        PendingIntent tap = PendingIntent.getActivity(this, 0, new Intent(this, HermesActivity.class),
                PendingIntent.FLAG_IMMUTABLE);
        return new Notification.Builder(this, Notices.CONNECTION)
                .setSmallIcon(R.drawable.ic_notify)
                .setContentTitle(text)
                .setContentIntent(tap)
                .setOngoing(true)
                .setGroup("reception")
                .setOnlyAlertOnce(true)
                .build();
    }

    /**
     * What one start of the native watcher calls, on its own thread. It may still be running for a
     * moment after the sign-in has ended: what it would write then is dropped.
     */
    private final class Receiver {
        /** {@link Notices#ended} when it started. */
        private final long since;
        /** The account it started for ("origin#user"), or null when none was signed in. */
        private final String account;

        Receiver(long since, String account) {
            this.since = since;
            this.account = account;
        }

        /** The saved sign-in, read anew each time: the app may have renewed it. */
        public byte[] login() {
            return savedLogin();
        }

        /** Keeps cookies the server renewed. */
        public void keep(byte[] plain) {
            byte[] sealed = Keys.seal(plain);
            if (sealed != null) {
                Notices.during(WatchService.this, since, () -> save(sealed));
            }
        }

        public void alert(int kind, String session, String title, String body) {
            Notices.during(WatchService.this, since, () -> Notices.alert(WatchService.this, kind, session, title, body));
        }

        public void cancelAlert(String session) {
            Notices.cancel(WatchService.this, session);
        }

        public void state(int said) {
            Notices.during(WatchService.this, since, () -> show(said));
        }

        public String recall() {
            return Notices.memory(WatchService.this);
        }

        public String profile() {
            return Notices.read(WatchService.this, "profile.json");
        }

        public void remember(String memory) {
            Notices.during(WatchService.this, since, () -> Notices.remember(WatchService.this, memory));
        }
    }

    private void save(byte[] sealed) {
        // Its own name: the app writes through "login.part".
        File part = new File(getFilesDir(), "login.watched");
        try (FileOutputStream out = new FileOutputStream(part)) {
            out.write(sealed);
        } catch (IOException full) {
            part.delete();
            return;
        }
        part.renameTo(new File(getFilesDir(), "login"));
    }

    private void show(int said) {
        state = said;
        if (said == SIGN_IN) {
            Notices.alert(this, Notices.SIGN_IN, "sign-in", "", "");
            stopSelf();
            return;
        }
        getSystemService(NotificationManager.class).notify(Notices.ONGOING_ID, ongoing(said));
    }

    /** Implemented in desktop/android/src/watch.rs. */
    private native void nativeStart(Receiver receiver);

    private native void nativeStop();
}

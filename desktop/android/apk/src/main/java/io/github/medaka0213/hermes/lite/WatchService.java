package io.github.medaka0213.hermes.lite;

import android.app.Notification;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Intent;
import android.os.IBinder;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.nio.file.Files;

/**
 * Receives what happens in the account's conversations while the app is not open, in a process of
 * its own (the app's ends with its window). The connection and the rules are native
 * (desktop/core/src/watch.rs); this class holds the foreground notice and does what the native code
 * cannot: the saved sign-in and the notifications.
 */
public final class WatchService extends Service {
    /** The connection's states, as the native watcher numbers them. */
    private static final int CONNECTING = 0, WATCHING = 1, RETRYING = 2, SIGN_IN = 3;

    private boolean started;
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
        if (!started) {
            System.loadLibrary("hermes_android");
            nativeStart();
            started = true;
        }
        return START_STICKY;
    }

    @Override
    public void onDestroy() {
        if (started) {
            nativeStop();
            started = false;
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

    // Called by the native watcher, on its own thread.

    /** The saved sign-in, read anew each time: the app may have renewed it. */
    public byte[] login() {
        try {
            return Keys.unseal(Files.readAllBytes(new File(getFilesDir(), "login").toPath()));
        } catch (IOException absent) {
            return null;
        }
    }

    /** Keeps cookies the server renewed. */
    public void keep(byte[] plain) {
        byte[] sealed = Keys.seal(plain);
        if (sealed == null) {
            return;
        }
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

    public void alert(int kind, String session, String title, String body) {
        Notices.alert(this, kind, session, title, body);
    }

    public void cancelAlert(String session) {
        Notices.cancel(this, session);
    }

    public void state(int state) {
        this.state = state;
        if (state == SIGN_IN) {
            Notices.alert(this, Notices.SIGN_IN, "sign-in", "", "");
            stopSelf();
            return;
        }
        getSystemService(NotificationManager.class).notify(Notices.ONGOING_ID, ongoing(state));
    }

    public String recall() {
        return Notices.memory(this);
    }

    public void remember(String memory) {
        Notices.remember(this, memory);
    }

    /** Implemented in desktop/android/src/watch.rs. */
    private native void nativeStart();

    private native void nativeStop();
}

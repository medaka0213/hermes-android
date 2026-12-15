package io.github.medaka0213.hermes;

import android.Manifest;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.Service;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.os.Build;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import okhttp3.OkHttpClient;
import org.json.JSONObject;
import static io.github.medaka0213.hermes.ChatActivity.text;
import static io.github.medaka0213.hermes.Gateway.fields;

/** Receive PC/mobile chat events even when the conversation Activity is gone. */
public final class ChatService extends Service implements Gateway.Events {
    private static final String CHANNEL = "chat_connection";
    private static final int ONGOING = 32;
    private final Handler ui = new Handler(Looper.getMainLooper());
    private OkHttpClient.Builder http = new OkHttpClient.Builder();
    private TrialApp app;
    private ChatAlerts alerts;
    private WatchFeed feed;
    private Gateway gateway;
    private String binding, origin;
    private int retry = 2000;
    private boolean durable;

    static boolean allowed(TrialApp app) {
        var channel = app.notifications.getNotificationChannel(TrialApp.CHANNEL);
        return (Build.VERSION.SDK_INT < 33 || app.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS)
                == PackageManager.PERMISSION_GRANTED) && app.notifications.areNotificationsEnabled()
                && channel != null && channel.getImportance() != NotificationManager.IMPORTANCE_NONE;
    }

    @Override public IBinder onBind(Intent intent) { return null; }

    @Override public int onStartCommand(Intent intent, int flags, int startId) {
        app = (TrialApp)getApplication();
        String server = getSharedPreferences("webapp", MODE_PRIVATE).getString("origin", "");
        String account = app.access.binding();
        if (server.isEmpty() || account.isEmpty() || !allowed(app)
                || getSharedPreferences("webapp", MODE_PRIVATE).getBoolean("paused", false)) {
            foregroundThenStop(startId);
            return START_NOT_STICKY;
        }
        if (account.equals(binding) && gateway != null) return START_STICKY;
        shutdown();
        binding = account;
        origin = server;
        app.receiver = this;
        app.notifications.createNotificationChannel(new NotificationChannel(CHANNEL,
                getString(R.string.notify_channel), NotificationManager.IMPORTANCE_LOW));
        try {
            startForeground(ONGOING, connection(R.string.notify_connecting));
        } catch (RuntimeException unavailable) {
            status(R.string.notify_problem);
            stopSelf(startId);
            return START_NOT_STICKY;
        }
        alerts = new ChatAlerts(app, binding);
        connect();
        return gateway == null ? START_NOT_STICKY : START_STICKY;
    }

    private void foregroundThenStop(int startId) {
        app.notifications.createNotificationChannel(new NotificationChannel(CHANNEL,
                getString(R.string.notify_channel), NotificationManager.IMPORTANCE_LOW));
        try { startForeground(ONGOING, connection(R.string.notify_inactive)); }
        catch (RuntimeException ignored) { }
        stopSelf(startId);
    }

    private Notification connection(int label) {
        return new Notification.Builder(this, CHANNEL).setSmallIcon(R.drawable.wing)
                .setContentTitle(getString(label)).setOngoing(true).setOnlyAlertOnce(true)
                .setVisibility(Notification.VISIBILITY_PRIVATE).build();
    }

    private void status(int label) {
        app.receiverState = label;
        if (app.receiverChanged != null) app.receiverChanged.run();
    }

    private boolean current() {
        return app.receiver == this && binding.equals(app.access.binding()) && allowed(app);
    }

    private void connect() {
        if (!current()) { stopSelf(); return; }
        Gateway.Cookies session = app.access.open(origin);
        if (session == null) { expired(); return; }
        durable = app.access.persist(origin);
        if (gateway == null) gateway = new Gateway(origin, app.io, http, this);
        gateway.reconnectWith(session);
    }

    @Override public void ready() {
        if (!current()) { stopSelf(); return; }
        feed = new WatchFeed(gateway::rpc, alerts::event, getSharedPreferences("cursors", MODE_PRIVATE));
        feed.onTitle = (sid, title) -> { if (current() && !title.isEmpty()) app.sessionTitles.put(sid, title); };
        feed.onLastReply = (sid, reply) -> { if (current() && !reply.isEmpty()) app.sessionReplies.put(sid, reply); };
        feed.onListed = ok -> {
            if (!current()) return;
            if (ok) retry = 2000;
            int label = !ok ? R.string.notify_problem : durable ? R.string.notify_on : R.string.notify_session;
            status(label);
            app.notifications.notify(ONGOING, connection(label));
        };
        feed.reconcile();
        // A slow reconciliation covers missed change broadcasts without polling every few seconds.
        ui.postDelayed(reconcile, 120000);
    }

    private final Runnable reconcile = new Runnable() {
        @Override public void run() {
            if (!current()) { stopSelf(); return; }
            if (feed != null) feed.reconcile();
            ui.postDelayed(this, 120000);
        }
    };

    private final Runnable changes = () -> { if (current() && feed != null) feed.refresh(); };

    @Override public void event(JSONObject event) {
        if (!current()) { stopSelf(); return; }
        if (feed == null) return;
        feed.event(event);
        if ("sessions.changed".equals(text(event, "type"))) {
            ui.removeCallbacks(changes);
            ui.postDelayed(changes, 350);
        }
    }

    void testAlert() {
        if (current() && feed != null) gateway.rpc("session.list", fields("scope", "live", "limit", 1), result -> {
            if (current() && result != null && result.has("sessions")) alerts.test();
            else if (current()) status(R.string.notify_problem);
        });
    }

    @Override public void disconnected(int reason) {
        if (!current()) { stopSelf(); return; }
        if (reason == R.string.expired) { expired(); return; }
        feed = null;
        ui.removeCallbacksAndMessages(null);
        status(R.string.notify_retry);
        app.notifications.notify(ONGOING, connection(R.string.notify_retry));
        ui.postDelayed(this::connect, retry);
        retry = Math.min(120000, retry * 2);
    }

    private void expired() {
        app.access.forgetDisk();
        status(R.string.notify_end);
        shutdown();
        stopSelf();
    }

    void shutdown() {
        ui.removeCallbacksAndMessages(null);
        if (gateway != null) gateway.close();
        gateway = null;
        feed = null;
        if (app != null && app.receiver == this) app.receiver = null;
        stopForeground(STOP_FOREGROUND_REMOVE);
    }

    @Override public void onDestroy() { shutdown(); super.onDestroy(); }
}

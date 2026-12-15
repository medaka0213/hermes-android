package io.github.medaka0213.hermes;

import android.app.*;
import android.content.*;
import android.graphics.*;
import android.os.*;
import android.util.Log;
import org.json.*;
import java.io.*;
import java.net.*;
import java.nio.charset.StandardCharsets;
import java.security.KeyStore;
import java.security.cert.CertificateFactory;
import java.util.UUID;
import java.util.concurrent.*;
import javax.net.ssl.*;

/** Short-lived, paired device trial: no external origins or Gateway credentials. */
public final class TrialApp extends Application {
    static final String CHANNEL = "trial_events";
    final Handler ui = new Handler(Looper.getMainLooper());
    final ExecutorService io = Executors.newFixedThreadPool(3);
    private final Delivery delivery = new Delivery();
    private final CountDownLatch ready = new CountDownLatch(1);
    private JSONObject config;
    private SSLSocketFactory tls;
    ChatAccess access;
    String visibleChat;
    final java.util.Map<String, String> sessionTitles = new java.util.concurrent.ConcurrentHashMap<>();

    void rememberTitle(String id, String title, boolean fallback) {
        if (id == null || id.isEmpty() || title == null || title.isEmpty()) return;
        if (fallback) sessionTitles.putIfAbsent(id, title);
        else sessionTitles.put(id, title);
    }
    ChatService receiver;
    int receiverState = R.string.notify_connecting;
    Runnable receiverChanged;

    void stopReceiver() {
        if (receiver != null) receiver.shutdown();
        stopService(new Intent(this, ChatService.class));
        access.forgetDisk();
        for (var n : notifications.getActiveNotifications()) {
            if (n.getId() == ChatAlerts.CHAT) notifications.cancel(n.getTag(), n.getId());
        }
    }

    void signOut() {
        stopReceiver();
        access.clear();
        visibleChat = null;
        sessionTitles.clear();
        getSharedPreferences("chat_alerts", MODE_PRIVATE).edit().clear().apply();
        getSharedPreferences("cursors", MODE_PRIVATE).edit().clear().apply();
    }

    TrialActivity visible;
    private boolean listening;
    JSONObject state;
    Bitmap image;
    boolean sending, online, imageLoading;
    String problem = "";
    NotificationManager notifications;

    @Override public void onCreate() {
        super.onCreate();
        access = new ChatAccess(this, ChatAccess::deviceKey);
        notifications = getSystemService(NotificationManager.class);
        NotificationChannel c = new NotificationChannel(CHANNEL,getString(R.string.alerts_channel),NotificationManager.IMPORTANCE_HIGH);
        c.setLockscreenVisibility(Notification.VISIBILITY_PRIVATE);
        notifications.createNotificationChannel(c);
    }

    // Start the loopback relay only when the user enters the optional ADB trial.
    void startTrial() {
        if (listening) return;
        listening = true;
        io.execute(this::listen);
    }

    private void configure() throws Exception {
        String json = new String(java.nio.file.Files.readAllBytes(new File(getFilesDir(),"channel.json").toPath()),StandardCharsets.UTF_8);
        JSONObject channel = new JSONObject(json);
        KeyStore store = KeyStore.getInstance(KeyStore.getDefaultType());
        store.load(null);
        byte[] cert = channel.getString("certificate").getBytes(StandardCharsets.US_ASCII);
        store.setCertificateEntry("trial",CertificateFactory.getInstance("X.509").generateCertificate(new ByteArrayInputStream(cert)));
        TrustManagerFactory factory = TrustManagerFactory.getInstance(TrustManagerFactory.getDefaultAlgorithm());
        factory.init(store);
        SSLContext ssl = SSLContext.getInstance("TLS");
        ssl.init(null,factory.getTrustManagers(),null);
        tls = ssl.getSocketFactory();
        config = channel;
        ready.countDown();
    }

    private HttpsURLConnection open(String path) throws Exception {
        if (!ready.await(2,TimeUnit.SECONDS)) throw new IOException("unpaired");
        HttpsURLConnection conn = (HttpsURLConnection)new URL("https://127.0.0.1:18964/" + path).openConnection(Proxy.NO_PROXY);
        conn.setSSLSocketFactory(tls);
        conn.setInstanceFollowRedirects(false);
        conn.setRequestProperty("Authorization","Bearer "+config.getString("auth"));
        conn.setConnectTimeout(5000);
        conn.setReadTimeout(22000);
        conn.setUseCaches(false);
        return conn;
    }

    private void listen() {
        int delay = 1;
        while (!Thread.currentThread().isInterrupted()) {
            HttpsURLConnection stream = null;
            try {
                if (config == null) configure();
                stream = open("events");
                try (BufferedReader reader = new BufferedReader(new InputStreamReader(stream.getInputStream(),StandardCharsets.UTF_8))) {
                    String line;
                    while ((line=reader.readLine())!=null) {
                        if (line.isEmpty()) continue;
                        JSONObject frame = new JSONObject(line);
                        if (!config.getString("sid").equals(frame.getString("sid"))) throw new IOException("wrong trial");
                        delay=1;
                        ui.post(()->received(frame));
                    }
                }
            } catch (Exception ex) {
                Log.i("HermesTrial","stream: "+ex.getClass().getSimpleName());
            } finally {
                if (stream!=null) stream.disconnect();
            }
            ui.post(()->{online=false; draw();});
            try { Thread.sleep(delay*1000L); } catch (InterruptedException ex) {return;}
            delay=Math.min(delay*2,30);
        }
    }

    private void received(JSONObject frame) {
        state=frame;
        online=true;
        String event=frame.optString("event");
        String kind=frame.optString("kind");
        if (delivery.notifyOnce(event,visible!=null) && notifications.areNotificationsEnabled()) {
            String label = kind.equals("question") ? "追加の質問があります" : kind.equals("error") ? "作業が中断されました" : "作業が完了しました";
            Intent i = new Intent(this,TrialActivity.class).addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP | Intent.FLAG_ACTIVITY_SINGLE_TOP);
            PendingIntent click = PendingIntent.getActivity(this,1,i,PendingIntent.FLAG_IMMUTABLE|PendingIntent.FLAG_UPDATE_CURRENT);
            Notification n = new Notification.Builder(this,CHANNEL)
                    .setSmallIcon(R.drawable.wing).setContentTitle("Hermes").setContentText(label)
                    .setColor(0xff29b89d).setAutoCancel(true).setVisibility(Notification.VISIBILITY_PRIVATE)
                    .setContentIntent(click).setTimeoutAfter(180000).build();
            notifications.notify(1,n);
            Log.i("HermesTrial","notification posted: "+kind);
        } else if (visible!=null || event.isEmpty()) notifications.cancel(1);
        draw();
    }

    void send(String text) {
        if (!online || sending || text.trim().isEmpty() || state==null) return;
        JSONObject q = state.optJSONObject("question");
        if (q==null && state.optBoolean("running")) return;
        String sid=state.optString("sid");
        sending=true; problem=""; draw();
        io.execute(()->{
            HttpsURLConnection conn=null;
            try {
                JSONObject body = new JSONObject().put("text",text).put("sid",sid).put("id",UUID.randomUUID().toString());
                if (q!=null) body.put("prompt",q.getString("prompt_id")).put("generation",q.getLong("execution_generation"));
                byte[] data=body.toString().getBytes(StandardCharsets.UTF_8);
                conn=open("send"); conn.setRequestMethod("POST"); conn.setDoOutput(true);
                conn.setRequestProperty("Content-Type","application/json");conn.setFixedLengthStreamingMode(data.length);
                try(OutputStream out=conn.getOutputStream()) {out.write(data);}
                int result=conn.getResponseCode();
                ui.post(()->{
                    sending=false;
                    if(result==200) { if(visible!=null) visible.sent(text); }
                    else problem=result==409 ? "状態が更新されました。再確認してください" : "受付未確認";
                    draw();
                });
            } catch (Exception ex) {ui.post(()->{sending=false;problem="受付未確認・再送なし";draw();});}
            finally {if(conn!=null)conn.disconnect();}
        });
    }

    boolean failedImage;
    void loadImage() {
        if(imageLoading || image!=null) return;
        imageLoading=true;
        io.execute(()->{
            HttpsURLConnection conn=null;
            Bitmap decoded=null;
            try {
                conn=open("image");
                if(conn.getResponseCode()!=200 || conn.getContentLengthLong()>4_000_000) throw new IOException();
                try(InputStream in=conn.getInputStream(); ByteArrayOutputStream bytes=new ByteArrayOutputStream()) {
                    int n; byte[] buf=new byte[8192];
                    while((n=in.read(buf))!=-1) {
                        if(bytes.size()+n>4_000_000) throw new IOException();
                        bytes.write(buf,0,n);
                    }
                    byte[] raw=bytes.toByteArray();
                    BitmapFactory.Options opt=new BitmapFactory.Options(); opt.inJustDecodeBounds=true;
                    BitmapFactory.decodeByteArray(raw,0,raw.length,opt);
                    if(opt.outWidth>0 && opt.outHeight>0 && ((long)opt.outWidth)*opt.outHeight<=12_000_000)
                        decoded=BitmapFactory.decodeByteArray(raw,0,raw.length);
                }
            } catch(Exception ignored) { /* retry via the image tile */ }
            finally {if(conn!=null)conn.disconnect();}
            Bitmap result=decoded;
            ui.post(()->{imageLoading=false;image=result;failedImage=image==null;draw();});
        });
    }
    void draw() { if(visible!=null) visible.render(); }
}

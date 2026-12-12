package io.github.medaka0213.hermes;

import android.app.Activity;
import android.os.Bundle;
import android.view.WindowManager;
import android.widget.TextView;
import android.widget.ListView;
import android.view.View;
import android.view.ViewGroup;
import android.view.inputmethod.InputMethodManager;
import android.widget.BaseAdapter;
import java.util.ArrayList;
import java.util.List;
import java.util.UUID;
import okhttp3.OkHttpClient;
import org.json.JSONObject;
import org.json.JSONArray;
import static io.github.medaka0213.hermes.Gateway.fields;
import android.widget.EditText;

public final class ChatActivity extends Activity implements Gateway.Events {
    private OkHttpClient.Builder http = new OkHttpClient.Builder();
    private Gateway gateway;
    private boolean signedIn;
    private boolean connected;
    private boolean busy;
    private Room room;
    private ListView history;
    private TextView status;
    private String origin;

    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        String saved = getSharedPreferences("webapp", MODE_PRIVATE).getString("origin", "");
        if (saved.isEmpty() || !saved.equals(getIntent().getStringExtra("origin"))) { finish(); return; }
        try { origin = Webapp.address(saved); }
        catch (IllegalArgumentException e) { finish(); return; }
        signInForm();
    }

    private void signInForm() {
        setContentView(R.layout.signin);
        ((TextView)findViewById(R.id.host)).setText(origin);
        findViewById(R.id.exit).setOnClickListener(v -> finish());
        EditText user = findViewById(R.id.username);
        EditText password = findViewById(R.id.password);
        TextView problem = findViewById(R.id.problem);
        findViewById(R.id.signin).setOnClickListener(v -> {
            if (user.getText().toString().trim().isEmpty() || password.length() == 0) {
                problem.setText(R.string.required);
                return;
            }
            getSystemService(InputMethodManager.class).hideSoftInputFromWindow(v.getWindowToken(), 0);
            v.setEnabled(false);
            user.setEnabled(false);
            password.setEnabled(false);
            ((TextView)v).setText(R.string.signing_in);
            problem.setText("");
            gateway = new Gateway(origin, ((TrialApp)getApplication()).io, http, this);
            gateway.connect(user.getText().toString().trim(), password.getText().toString());
            password.setText("");
        });
    }

    @Override public void ready() {
        if (isFinishing() || isDestroyed()) return;
        connected = true;
        gateway.rpc("runtime.describe", fields(), contract -> {
            if (contract == null || !contract.has("session_create")) {
                gateway.close();
                signedIn = false;
                disconnected(R.string.socket_failed);
                return;
            }
            signedIn = true;
            if (room == null) showList(); else room.reconnected();
        });
    }

    @Override public void disconnected(int reason) {
        if (isFinishing() || isDestroyed()) return;
        closeImage();
        connected = busy = false;
        if (!signedIn || reason == R.string.expired) {
            room = null;
            history = null;
            status = null;
            gateway.close();
            gateway = null;
            signedIn = false;
            signInForm();
            ((TextView)findViewById(R.id.problem)).setText(reason);
        } else if (room != null) {
            room.offline(reason);
        } else {
            setBusy(false, reason);
        }
    }

    private void showList() {
        setContentView(R.layout.chats);
        ((TextView)findViewById(R.id.host)).setText(origin);
        history = findViewById(R.id.history);
        status = findViewById(R.id.status);
        findViewById(R.id.exit).setOnClickListener(v -> finish());
        findViewById(R.id.refresh).setOnClickListener(v -> {
            if (connected) loadList();
            else { setBusy(true, R.string.loading); gateway.connect(null, null); }
        });
        findViewById(R.id.create).setOnClickListener(v -> openChat(null));
        history.setOnItemClickListener((parent, view, position, id) -> openChat((JSONObject)parent.getItemAtPosition(position)));
        if (connected) loadList(); else setBusy(false, R.string.socket_failed);
    }

    private void setBusy(boolean active, int message) {
        busy = active;
        status.setText(message == 0 ? "" : getString(message));
        status.setVisibility(message == 0 ? View.GONE : View.VISIBLE);
        TextView refresh = findViewById(R.id.refresh);
        refresh.setText(connected ? R.string.refresh : R.string.reconnect);
        refresh.setEnabled(!active);
        findViewById(R.id.create).setEnabled(!active && connected);
        history.setEnabled(!active && connected);
    }

    private void loadList() {
        setBusy(true, R.string.loading);
        gateway.rpc("session.list", fields("scope", "live", "picker", true, "limit", 200), live ->
                gateway.rpc("session.list", fields("scope", "stored", "picker", true, "limit", 200), stored -> listed(live, stored)));
    }

    static List<JSONObject> merge(JSONArray... pages) {
        java.util.LinkedHashMap<String,JSONObject> index = new java.util.LinkedHashMap<>();
        for (JSONArray sessions : pages) {
            for (int i = 0; i < sessions.length(); i++) {
                JSONObject row = sessions.optJSONObject(i);
                String key = text(row, "session_id");
                if (!key.isEmpty()) index.putIfAbsent(key, row);
            }
        }
        return new ArrayList<>(index.values());
    }

    private void listed(JSONObject live, JSONObject stored) {
        if (live == null || stored == null || live.optJSONArray("sessions") == null || stored.optJSONArray("sessions") == null) {
            setBusy(false, R.string.rpc_failed);
            return;
        }
        List<JSONObject> rows = merge(live.optJSONArray("sessions"), stored.optJSONArray("sessions"));
        history.setAdapter(new BaseAdapter() {
            public int getCount() { return rows.size(); }
            public JSONObject getItem(int i) { return rows.get(i); }
            public long getItemId(int i) { return i; }
            public View getView(int i, View recycled, ViewGroup parent) {
                View v = recycled == null ? getLayoutInflater().inflate(R.layout.conversation, parent, false) : recycled;
                JSONObject row = getItem(i);
                ((TextView)v.findViewById(R.id.name)).setText(title(row));
                String subtitle = text(row, "last_reply");
                if (subtitle.isEmpty()) subtitle = text(row, "source");
                ((TextView)v.findViewById(R.id.preview)).setText(row.optBoolean("running") ? getString(R.string.active) : subtitle);
                return v;
            }
        });
        setBusy(false, rows.isEmpty() ? R.string.empty_list : 0);
    }

    private String title(JSONObject row) {
        String title = text(row, "title");
        if (title.isEmpty()) title = text(row, "preview");
        return title.isEmpty() ? getString(R.string.untitled) : title;
    }

    static String text(JSONObject data, String key) {
        return data != null && data.opt(key) instanceof String value ? value : "";
    }

    private void openChat(JSONObject row) {
        if (busy || !connected || room != null) return;
        setBusy(true, R.string.loading);
        String id = text(row, "session_id");
        JSONObject params = row == null ? fields("source", "gui", "request_id", UUID.randomUUID().toString(),
                "client", fields("name", "hermes-android", "kind", "mobile")) : Room.resume(id);
        gateway.rpc(row == null ? "session.create" : "session.resume", params, snapshot -> {
            if (!Room.valid(snapshot, id)) { setBusy(false, R.string.rpc_failed); return; }
            busy = false;
            history = null;
            status = null;
            room = new Room(this, gateway::rpc, () -> gateway.connect(null, null), snapshot, title(row));
        });
    }

    void openImage(Room source, String path) {
        if (source != room || !connected || imageLoading) return;
        imageLoading = true;
        gateway.image(path, bitmap -> {
            imageLoading = false;
            if (room != source || !connected || isFinishing() || isDestroyed()) return;
            if (bitmap == null) {
                android.widget.Toast.makeText(this, R.string.image_failed, android.widget.Toast.LENGTH_LONG).show();
                return;
            }
            var photo = new TrialActivity.Zoom(this);
            photo.setImageBitmap(bitmap);
            photo.setContentDescription(getString(R.string.zoom));
            viewer = new android.app.AlertDialog.Builder(this).setView(photo)
                    .setPositiveButton(R.string.close_image, null).create();
            viewer.getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
            viewer.show();
        });
    }

    private boolean imageLoading;
    private android.app.AlertDialog viewer;
    private void closeImage() {
        imageLoading = false;
        if (viewer != null) { viewer.dismiss(); viewer = null; }
    }

    void leaveRoom() {
        if (room == null || !room.leave()) return;
        room = null;
        showList();
    }

    @Override public void onBackPressed() {
        if (room != null) leaveRoom(); else super.onBackPressed();
    }

    @Override public void event(JSONObject event) {
        if (room != null) room.event(event);
    }

    @Override protected void onDestroy() {
        closeImage();
        if (gateway != null) gateway.close();
        super.onDestroy();
    }
}

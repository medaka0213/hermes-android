package io.github.medaka0213.hermes;

import android.app.Activity;
import android.content.Intent;
import android.content.SharedPreferences;
import android.os.Build;
import android.widget.Toast;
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
import java.util.Map;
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
    private String openingId;
    private ListView history;
    private TextView status;
    private String origin;
    private TrialApp app;
    private SharedPreferences prefs;
    private String binding = "", target = "", username = "", targetUser = "";
    private boolean resumed;
    private boolean pickingProject;
    private static final int ASK = 73;
    private static final int PICK_IMAGE = 74;
    private String activeProjectId = "", activeProjectName = "", activeProjectPath = "";
    private List<String> activeProjectFolders = new ArrayList<>();
    private List<JSONObject> allRows = new ArrayList<>();
    private final List<JSONObject> visibleRows = new ArrayList<>();
    private BaseAdapter listAdapter;
    private final java.util.Map<String, String> sessionDrafts = new java.util.HashMap<>();
    private String pendingShare = "";
    private static final int FILTER_ALL = 0;
    private static final int FILTER_ATTENTION = 1;
    private static final int FILTER_PINNED = 2;
    private int activeFilter = FILTER_ALL;
    private String searchQuery = "";
    private final android.os.Handler listUi = new android.os.Handler(android.os.Looper.getMainLooper());
    private Runnable pendingListRefresh;
    private java.util.Set<String> seenUnlisted = new java.util.HashSet<>();
    private android.app.AlertDialog inboxDialog;

    @Override protected void attachBaseContext(android.content.Context newBase) {
        super.attachBaseContext(ThemeMode.wrap(newBase));
    }

    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        app = (TrialApp)getApplication();
        prefs = getSharedPreferences("webapp", MODE_PRIVATE);
        if (getLastNonConfigurationInstance() instanceof Kept kept) {
            sessionDrafts.putAll(kept.drafts());
            activeProjectId = kept.projectId();
            activeProjectName = kept.projectName();
            activeProjectPath = kept.projectPath();
            activeProjectFolders = kept.projectFolders();
        }
        String saved = prefs.getString("origin", "");
        boolean notification = validTap(getIntent());
        if (saved.isEmpty() || (!notification && !saved.equals(getIntent().getStringExtra("origin")))) {
            finish();
            return;
        }
        try { origin = Webapp.address(saved); }
        catch (IllegalArgumentException e) { finish(); return; }
        // onNewIntent does not replace the launch Intent, so a recreated Activity must prefer the
        // conversation it was actually showing over the first notification that created it.
        if (state != null && app.access.binding().equals(state.getString("binding"))) {
            target = state.getString("conversation", "");
            username = state.getString("username", "");
            targetUser = state.getString("targetUser", "");
            pendingShare = state.getString("pendingShare", "");
        } else {
            if (notification) {
                target = getIntent().getStringExtra("conversation");
                if (target.isEmpty()) new ChatAlerts(app, app.access.binding()).read("");
            }
            String shared = getIntent().getStringExtra("shared_text");
            if (shared != null && !shared.trim().isEmpty()) {
                pendingShare = shared.trim();
                getIntent().removeExtra("shared_text");
            }
        }
        restore(notification);
    }

    private void restore(boolean notification) {
        Gateway.Cookies session = app.access.open(origin);
        if (session == null) {
            if (notification) {
                targetUser = app.access.user();
                if (targetUser == null) { targetUser = ""; target = ""; }
            }
            signInForm();
        } else {
            binding = app.access.binding();
            username = app.access.user();
            if (notification) targetUser = username;
            setContentView(R.layout.chats);
            arrangeList();
            status = findViewById(R.id.status);
            history = findViewById(R.id.history);
            setBusy(true, notification ? R.string.notify_wait : R.string.loading);
            findViewById(R.id.exit).setOnClickListener(v -> logout());
            gateway = new Gateway(origin, app.io, http, this);
            gateway.reconnectWith(session);
        }
    }

    private void signInForm() {
        setContentView(R.layout.signin);
        ((TextView)findViewById(R.id.host)).setText(origin);
        findViewById(R.id.exit).setOnClickListener(v -> finish());
        EditText user = findViewById(R.id.username);
        if (!username.isEmpty()) user.setText(username);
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
            binding = ""; // Manual sign-in starts a new login, even after a failed restore.
            username = user.getText().toString().trim();
            gateway = new Gateway(origin, app.io, http, this);
            gateway.connect(username, password.getText().toString());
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
            if (binding.isEmpty()) {
                if (!targetUser.isEmpty() && !targetUser.equals(username)) target = "";
                app.signOut();
                binding = app.access.login(origin, gateway.session(), username);
            } else if (!binding.equals(app.access.binding())) { finish(); return; }
            signedIn = true;
            if (room == null) showList(); else room.reconnected();
            if (resumed) notifications();
        });
    }

    @Override public void disconnected(int reason) {
        if (isFinishing() || isDestroyed()) return;
        closeImage();
        closeInboxDialog();
        cancelScheduledListRefresh();
        connected = busy = pickingProject = false;
        openingId = null;
        openingEvents.clear();
        if (!signedIn || reason == R.string.expired) {
            if (room != null) { stopViewing(room.id()); target = room.id(); targetUser = username; }
            room = null;
            history = null;
            status = null;
            gateway.close();
            gateway = null;
            signedIn = false;
            if (reason == R.string.expired && !binding.isEmpty() && binding.equals(app.access.binding())) {
                targetUser = username;
                sessionDrafts.clear();
                searchQuery = "";
                activeFilter = FILTER_ALL;
                app.signOut();
                binding = "";
            }
            signInForm();
            ((TextView)findViewById(R.id.problem)).setText(reason);
        } else if (room != null) {
            room.offline(reason);
        } else {
            setBusy(false, reason);
        }
    }

    /** A short, wide screen has no height to spare for controls above the conversations. */
    private void arrangeList() {
        android.widget.LinearLayout panes = findViewById(R.id.panes);
        if (panes == null) return;
        var screen = getResources().getConfiguration();
        boolean beside = screen.screenHeightDp < 480 && screen.screenWidthDp > screen.screenHeightDp;
        int full = ViewGroup.LayoutParams.MATCH_PARENT;
        panes.setOrientation(beside ? android.widget.LinearLayout.HORIZONTAL : android.widget.LinearLayout.VERTICAL);
        findViewById(R.id.list_controls).setLayoutParams(beside
                ? new android.widget.LinearLayout.LayoutParams(0, full, 2)
                : new android.widget.LinearLayout.LayoutParams(full, ViewGroup.LayoutParams.WRAP_CONTENT));
        findViewById(R.id.list_body).setLayoutParams(beside
                ? new android.widget.LinearLayout.LayoutParams(0, full, 3)
                : new android.widget.LinearLayout.LayoutParams(full, 0, 1));
    }

    @Override public void onConfigurationChanged(android.content.res.Configuration config) {
        super.onConfigurationChanged(config);
        arrangeList();
    }

    private void showList() {
        pickingProject = false;
        setContentView(R.layout.chats);
        arrangeList();
        ((TextView)findViewById(R.id.host)).setText(origin);
        history = findViewById(R.id.history);
        status = findViewById(R.id.status);
        findViewById(R.id.exit).setOnClickListener(v -> logout());
        View themeBtn = findViewById(R.id.theme_btn);
        if (themeBtn != null) themeBtn.setOnClickListener(v -> {
            closeInboxDialog();
            inboxDialog = ThemeMode.showPicker(this, true);
        });
        findViewById(R.id.alerts).setOnClickListener(v -> alertSettings());
        findViewById(R.id.test_alert).setOnClickListener(v -> {
            if (app.receiver != null) app.receiver.testAlert();
        });
        updateAlerts();
        findViewById(R.id.refresh).setOnClickListener(v -> {
            if (connected) loadList();
            else { setBusy(true, R.string.loading); gateway.connect(null, null); }
        });
        View projectPick = findViewById(R.id.project_pick);
        if (projectPick != null) {
            updateProjectButton();
            projectPick.setOnClickListener(v -> pickProject());
        }
        setupSearchAndFilters();
        findViewById(R.id.create).setOnClickListener(v -> openChat(null));
        history.setOnItemClickListener((parent, view, position, id) -> openChat((JSONObject)parent.getItemAtPosition(position)));
        history.setOnItemLongClickListener((parent, view, position, id) -> {
            JSONObject row = (JSONObject)parent.getItemAtPosition(position);
            if (row != null) showSessionActions(row);
            return true;
        });
        updateShareBanner();
        if (connected) loadList(); else setBusy(false, R.string.socket_failed);
    }

    private void setupSearchAndFilters() {
        EditText search = findViewById(R.id.search_chats);
        View clear = findViewById(R.id.search_clear);
        if (search != null) {
            if (!searchQuery.isEmpty()) search.setText(searchQuery);
            if (clear != null) {
                clear.setVisibility(searchQuery.isEmpty() ? View.GONE : View.VISIBLE);
                clear.setOnClickListener(v -> {
                    search.setText("");
                    searchQuery = "";
                    clear.setVisibility(View.GONE);
                    applyFilters();
                });
            }
            search.addTextChangedListener(new android.text.TextWatcher() {
                public void beforeTextChanged(CharSequence s, int start, int count, int after) {}
                public void onTextChanged(CharSequence s, int start, int before, int count) {}
                public void afterTextChanged(android.text.Editable s) {
                    searchQuery = s == null ? "" : s.toString().trim();
                    if (clear != null) clear.setVisibility(searchQuery.isEmpty() ? View.GONE : View.VISIBLE);
                    applyFilters();
                }
            });
        }
        View fAll = findViewById(R.id.filter_all);
        View fAtt = findViewById(R.id.filter_attention);
        View fPin = findViewById(R.id.filter_pinned);
        if (fAll != null) fAll.setOnClickListener(v -> { activeFilter = FILTER_ALL; updateFilterButtons(); applyFilters(); });
        if (fAtt != null) fAtt.setOnClickListener(v -> { activeFilter = FILTER_ATTENTION; updateFilterButtons(); applyFilters(); });
        if (fPin != null) fPin.setOnClickListener(v -> { activeFilter = FILTER_PINNED; updateFilterButtons(); applyFilters(); });
        updateFilterButtons();
    }

    private void updateFilterButtons() {
        styleFilterButton(findViewById(R.id.filter_all), activeFilter == FILTER_ALL);
        styleFilterButton(findViewById(R.id.filter_attention), activeFilter == FILTER_ATTENTION);
        styleFilterButton(findViewById(R.id.filter_pinned), activeFilter == FILTER_PINNED);
    }

    private void styleFilterButton(View v, boolean active) {
        if (!(v instanceof TextView tv)) return;
        tv.setBackgroundResource(active ? R.drawable.primary : R.drawable.keycap_secondary);
        tv.setTextColor(getColor(active ? R.color.bezel_ink : R.color.ink_primary));
    }

    private void updateShareBanner() {
        View banner = findViewById(R.id.share_banner);
        if (banner == null) return;
        banner.setVisibility(pendingShare.isEmpty() ? View.GONE : View.VISIBLE);
        View cancel = findViewById(R.id.share_cancel);
        if (cancel != null) cancel.setOnClickListener(v -> {
            pendingShare = "";
            updateShareBanner();
        });
    }

    private void updateProjectButton() {
        TextView btn = findViewById(R.id.project_pick);
        if (btn == null) return;
        if (activeProjectId.isEmpty()) {
            btn.setText(R.string.all_projects);
        } else {
            String tail = shortPath(activeProjectPath);
            btn.setText(tail.isEmpty() ? activeProjectName : activeProjectName + " · " + tail);
        }
    }

    static String shortPath(String path) {
        if (path == null || path.isEmpty()) return "";
        String clean = path.endsWith("/") && path.length() > 1 ? path.substring(0, path.length() - 1) : path;
        int slash = clean.lastIndexOf('/');
        return slash >= 0 ? clean.substring(slash + 1) : clean;
    }

    private void pickProject() {
        if (!connected || busy || gateway == null || pickingProject) return;
        pickingProject = true;
        TextView btn = findViewById(R.id.project_pick);
        if (btn != null) { btn.setEnabled(false); btn.setText("…"); }
        gateway.rpc("projects.list", fields(), result -> {
            pickingProject = false;
            if (isFinishing() || isDestroyed() || history == null) return;
            updateProjectButton();
            if (btn != null) btn.setEnabled(!busy && connected);
            if (result == null) {
                Toast.makeText(this, withReason(R.string.err_load_projects), Toast.LENGTH_LONG).show();
                return;
            }
            JSONArray projects = result.optJSONArray("projects");
            List<JSONObject> choices = new ArrayList<>();
            if (projects != null) {
                for (int i = 0; i < projects.length(); i++) {
                    JSONObject p = projects.optJSONObject(i);
                    if (p != null && !p.optBoolean("archived")) choices.add(p);
                }
            }
            if (choices.isEmpty() && activeProjectId.isEmpty()) {
                Toast.makeText(this, R.string.no_projects, Toast.LENGTH_SHORT).show();
                return;
            }
            String[] labels = new String[choices.size() + 1];
            labels[0] = (activeProjectId.isEmpty() ? "● " : "   ") + getString(R.string.all_projects);
            for (int i = 0; i < choices.size(); i++) {
                JSONObject p = choices.get(i);
                String id = text(p, "id");
                String name = text(p, "name");
                String path = shortPath(text(p, "primary_path"));
                String prefix = id.equals(activeProjectId) ? "● " : "   ";
                labels[i + 1] = path.isEmpty() ? prefix + name : prefix + name + " (" + path + ")";
            }
            var dialog = new android.app.AlertDialog.Builder(this)
                    .setTitle(R.string.choose_project)
                    .setItems(labels, (d, which) -> {
                        if (!connected || gateway == null) return;
                        final String nextId, nextName, nextPath;
                        final List<String> nextFolders;
                        if (which == 0) {
                            nextId = "";
                            nextName = "";
                            nextPath = "";
                            nextFolders = new ArrayList<>();
                        } else {
                            JSONObject chosen = choices.get(which - 1);
                            nextId = text(chosen, "id");
                            nextName = text(chosen, "name");
                            nextFolders = extractFolders(chosen);
                            String p = text(chosen, "primary_path");
                            nextPath = p.isEmpty() && !nextFolders.isEmpty() ? nextFolders.get(0) : p;
                        }
                        gateway.rpc("projects.set_active",
                                fields("id", nextId.isEmpty() ? JSONObject.NULL : nextId), res -> {
                            if (isFinishing() || isDestroyed() || history == null) return;
                            if (res == null) {
                                Toast.makeText(this, withReason(R.string.err_load_projects), Toast.LENGTH_LONG).show();
                                return;
                            }
                            activeProjectId = nextId;
                            activeProjectName = nextName;
                            activeProjectPath = nextPath;
                            activeProjectFolders = nextFolders;
                            updateProjectButton();
                            applyFilters();
                            Toast.makeText(this, getString(R.string.project_changed,
                                    activeProjectId.isEmpty() ? getString(R.string.all_projects) : activeProjectName),
                                    Toast.LENGTH_SHORT).show();
                        });
                    })
                    .setNegativeButton(android.R.string.cancel, null)
                    .create();
            dialog.getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
            dialog.show();
        });
    }

    static List<String> extractFolders(JSONObject project) {
        List<String> dirs = new ArrayList<>();
        String primary = text(project, "primary_path");
        if (!primary.isEmpty()) dirs.add(primary);
        JSONArray folders = project == null ? null : project.optJSONArray("folders");
        if (folders != null) {
            for (int i = 0; i < folders.length(); i++) {
                JSONObject f = folders.optJSONObject(i);
                String p = text(f, "path");
                if (!p.isEmpty() && !dirs.contains(p)) dirs.add(p);
            }
        }
        return dirs;
    }

    private boolean matchesProject(JSONObject row) {
        if (activeProjectId.isEmpty()) return true;
        if (activeProjectId.equals(text(row, "project_id"))) return true;
        String cwd = text(row, "cwd");
        if (cwd.isEmpty()) return false;
        for (String dir : activeProjectFolders) {
            if ("/".equals(dir)) { if (cwd.startsWith("/")) return true; continue; }
            String base = dir.endsWith("/") && dir.length() > 1 ? dir.substring(0, dir.length() - 1) : dir;
            if (cwd.equals(base) || cwd.startsWith(base + "/")) return true;
        }
        return false;
    }

    private boolean needsAttention(JSONObject row) {
        return row != null && (row.optBoolean("running") || "waiting".equals(text(row, "status")));
    }

    private boolean matchesSearch(JSONObject row) {
        if (searchQuery.isEmpty()) return true;
        String q = searchQuery.toLowerCase(java.util.Locale.ROOT);
        return title(row).toLowerCase(java.util.Locale.ROOT).contains(q)
                || text(row, "last_reply").toLowerCase(java.util.Locale.ROOT).contains(q)
                || text(row, "cwd").toLowerCase(java.util.Locale.ROOT).contains(q)
                || text(row, "model").toLowerCase(java.util.Locale.ROOT).contains(q)
                || text(row, "source").toLowerCase(java.util.Locale.ROOT).contains(q);
    }

    private void applyFilters() {
        visibleRows.clear();
        List<JSONObject> pinned = new ArrayList<>();
        List<JSONObject> normal = new ArrayList<>();
        for (JSONObject row : allRows) {
            if (!matchesProject(row)) continue;
            String sid = text(row, "session_id");
            boolean isPin = row.optBoolean("pinned");
            if (activeFilter == FILTER_ATTENTION && !needsAttention(row)) continue;
            if (activeFilter == FILTER_PINNED && !isPin) continue;
            if (!matchesSearch(row)) continue;
            if (isPin) pinned.add(row);
            else normal.add(row);
        }
        visibleRows.addAll(pinned);
        visibleRows.addAll(normal);
        if (listAdapter != null) listAdapter.notifyDataSetChanged();
        if (status != null && !busy) {
            boolean filtered = !searchQuery.isEmpty() || activeFilter != FILTER_ALL || !activeProjectId.isEmpty();
            int msg = visibleRows.isEmpty() ? (filtered && !allRows.isEmpty() ? R.string.empty_filtered : R.string.empty_list) : 0;
            status.setText(msg == 0 ? "" : getString(msg));
            status.setVisibility(msg == 0 ? View.GONE : View.VISIBLE);
        }
    }

    private void closeInboxDialog() {
        if (inboxDialog != null) { inboxDialog.dismiss(); inboxDialog = null; }
    }

    private void cancelScheduledListRefresh() {
        if (pendingListRefresh != null) {
            listUi.removeCallbacks(pendingListRefresh);
            pendingListRefresh = null;
        }
    }

    /** Refreshes the badges of the listed chats; a chat not yet listed reloads the list once. */
    private void scheduleListRefresh() {
        cancelScheduledListRefresh();
        pendingListRefresh = () -> {
            pendingListRefresh = null;
            if (room != null || history == null || !connected || !resumed || isFinishing() || isDestroyed()) return;
            if (!busy) gateway.rpc("session.active_list", fields(), this::applyStatuses);
            scheduleListRefresh();
        };
        listUi.postDelayed(pendingListRefresh, 10_000L);
    }

    private void applyStatuses(JSONObject result) {
        JSONArray active = result == null ? null : result.optJSONArray("sessions");
        if (active == null || room != null || history == null || busy) return;
        java.util.Map<String, String> statuses = new java.util.HashMap<>();
        for (int i = 0; i < active.length(); i++) {
            JSONObject entry = active.optJSONObject(i);
            if (!text(entry, "id").isEmpty()) statuses.put(text(entry, "id"), text(entry, "status"));
        }
        java.util.Set<String> unlisted = new java.util.HashSet<>(statuses.keySet());
        for (JSONObject row : allRows) {
            String sid = text(row, "session_id");
            unlisted.remove(sid);
            String now = statuses.getOrDefault(sid, "idle");
            try {
                row.put("status", now);
                row.put("running", "working".equals(now) || "waiting".equals(now) || "starting".equals(now));
            } catch (org.json.JSONException impossible) { throw new IllegalStateException(impossible); }
        }
        applyFilters();
        // Reload only for a chat that was not in the last answer either, so an unlisted one cannot loop.
        if (!unlisted.isEmpty() && !unlisted.equals(seenUnlisted)) {
            seenUnlisted = unlisted;
            loadList();
        }
    }

    static String formatRelativeTime(android.content.Context ctx, JSONObject row) {
        long ms = parseRowTimestampMs(row);
        if (ms <= 0) return "";
        long diffSec = (System.currentTimeMillis() - ms) / 1000L;
        if (diffSec < 0) diffSec = 0;
        if (diffSec < 60) return ctx.getString(R.string.time_just_now);
        if (diffSec < 3600) return (diffSec / 60) + "m";
        if (diffSec < 86400) return (diffSec / 3600) + "h";
        if (diffSec < 86400L * 7) return (diffSec / 86400) + "d";
        return java.time.format.DateTimeFormatter.ofPattern("MM/dd")
                .format(java.time.Instant.ofEpochMilli(ms).atZone(java.time.ZoneId.systemDefault()));
    }

    private static long parseRowTimestampMs(JSONObject row) {
        if (row == null) return 0;
        for (String key : new String[]{"updated_at", "last_active_at", "last_message_at", "created_at", "started_at"}) {
            if (!row.has(key) || row.isNull(key)) continue;
            double num = row.optDouble(key, Double.NaN);
            if (!Double.isNaN(num) && num > 0) {
                return num > 1_000_000_000_000d ? (long)num : (long)(num * 1000d);
            }
            String iso = text(row, key);
            if (!iso.isEmpty()) {
                try { return java.time.Instant.parse(iso).toEpochMilli(); }
                catch (RuntimeException ignored) {
                    try { return java.time.OffsetDateTime.parse(iso).toInstant().toEpochMilli(); }
                    catch (RuntimeException ignored2) {}
                }
            }
        }
        return 0;
    }

    private int badgeLabel(JSONObject row) {
        if (row == null) return 0;
        if ("waiting".equals(text(row, "status"))) return R.string.badge_waiting;
        return row.optBoolean("running") ? R.string.badge_running : 0;
    }

    private void showSessionActions(JSONObject row) {
        if (!connected || busy || gateway == null || row == null) return;
        String sid = text(row, "session_id");
        if (sid.isEmpty()) return;
        boolean isPin = row.optBoolean("pinned");
        String[] items = new String[] {
                getString(R.string.action_rename),
                getString(isPin ? R.string.action_unpin : R.string.action_pin),
                getString(R.string.action_archive),
                getString(R.string.action_delete)
        };
        closeInboxDialog();
        inboxDialog = new android.app.AlertDialog.Builder(this)
                .setTitle(title(row))
                .setItems(items, (d, which) -> {
                    switch (which) {
                        case 0 -> promptRenameSession(row);
                        case 1 -> {
                            pinSession(row, !isPin);
                        }
                        case 2 -> archiveSession(row);
                        case 3 -> confirmDeleteSession(row);
                    }
                })
                .setNegativeButton(android.R.string.cancel, null).create();
        inboxDialog.getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        inboxDialog.show();
    }

    /** A listed row carries no revision, so the first send learns it from the refusal. */
    private void mutate(String sid, String operation, JSONObject payload, long generation, int failure,
            Runnable applied) {
        long started = android.os.SystemClock.uptimeMillis();
        SessionMutation.run(gateway::rpc, this::lastGatewayErrorData, sid, operation, payload, 0, generation, result -> {
            if (isFinishing() || isDestroyed()) return;
            if (result != null) {
                applied.run();
                return;
            }
            // A silent expiry leaves the change running on the gateway: reload rather than call it failed.
            if (android.os.SystemClock.uptimeMillis() - started >= 29000 && lastGatewayError().isEmpty()) {
                Toast.makeText(this, R.string.list_unconfirmed, Toast.LENGTH_LONG).show();
                if (connected && room == null && history != null) loadList();
                return;
            }
            Toast.makeText(this, withReason(failure), Toast.LENGTH_LONG).show();
        });
    }

    private void promptRenameSession(JSONObject row) {
        String sid = text(row, "session_id");
        if (sid.isEmpty() || !connected || gateway == null) return;
        EditText input = new EditText(this);
        input.setHint(R.string.rename_hint);
        input.setSingleLine(true);
        input.setText(text(row, "title").isEmpty() ? title(row) : text(row, "title"));
        input.setSelection(input.length());
        int pad = Math.round(16 * getResources().getDisplayMetrics().density);
        android.widget.FrameLayout box = new android.widget.FrameLayout(this);
        box.setPadding(pad, pad / 2, pad, 0);
        box.addView(input);
        closeInboxDialog();
        inboxDialog = new android.app.AlertDialog.Builder(this)
                .setTitle(R.string.rename_title)
                .setView(box)
                .setPositiveButton(android.R.string.ok, (d, w) -> {
                    String next = input.getText().toString().trim();
                    if (next.isEmpty() || !connected || gateway == null) return;
                    mutate(sid, "rename", fields("title", next), -1, R.string.rename_failed, () -> {
                        updateListed(sid, "title", next);
                        applyFilters(); // The new title may no longer match the search.
                        Toast.makeText(this, R.string.rename_done, Toast.LENGTH_SHORT).show();
                    });
                })
                .setNegativeButton(android.R.string.cancel, null).create();
        inboxDialog.getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        inboxDialog.show();
    }

    private void updateListed(String sid, String key, Object value) {
        for (JSONObject listed : allRows) {
            if (!sid.equals(text(listed, "session_id"))) continue;
            try { listed.put(key, value); }
            catch (org.json.JSONException impossible) { throw new IllegalStateException(impossible); }
        }
    }

    private void removeListed(String sid) {
        allRows.removeIf(listed -> sid.equals(text(listed, "session_id")));
    }

    private void pinSession(JSONObject row, boolean pinned) {
        String sid = text(row, "session_id");
        if (sid.isEmpty() || !connected || gateway == null) return;
        mutate(sid, "sidebar", fields("pinned", pinned), -1, R.string.pin_failed, () -> {
            updateListed(sid, "pinned", pinned);
            applyFilters();
        });
    }

    private void archiveSession(JSONObject row) {
        String sid = text(row, "session_id");
        if (sid.isEmpty() || !connected || gateway == null) return;
        mutate(sid, "archive", fields("archived", true), -1, R.string.archive_failed, () -> {
            removeListed(sid);
            applyFilters();
            Toast.makeText(this, R.string.archive_done, Toast.LENGTH_SHORT).show();
        });
    }

    private void confirmDeleteSession(JSONObject row) {
        String sid = text(row, "session_id");
        if (sid.isEmpty() || !connected || gateway == null) return;
        closeInboxDialog();
        inboxDialog = new android.app.AlertDialog.Builder(this)
                .setTitle(R.string.delete_confirm_title)
                .setMessage(getString(R.string.delete_confirm_body, title(row)))
                .setPositiveButton(R.string.action_delete, (d, w) -> {
                    if (!connected || gateway == null) return;
                    // Delete is also fenced on the generation; the first refusal carries both fences.
                    mutate(sid, "delete", fields(), 0, R.string.delete_failed, () -> {
                        removeListed(sid);
                        sessionDrafts.remove(sid);
                        applyFilters();
                        Toast.makeText(this, R.string.delete_done, Toast.LENGTH_SHORT).show();
                    });
                })
                .setNegativeButton(android.R.string.cancel, null).create();
        inboxDialog.getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        inboxDialog.show();
    }

    private void setBusy(boolean active, int message) {
        busy = active;
        status.setText(message == 0 ? "" : getString(message));
        status.setVisibility(message == 0 ? View.GONE : View.VISIBLE);
        View dot = findViewById(R.id.link_dot);
        if (dot != null) dot.setBackgroundResource(connected ? R.drawable.led_green : R.drawable.led_signal);
        TextView refresh = findViewById(R.id.refresh);
        refresh.setText(connected ? R.string.refresh : R.string.reconnect);
        refresh.setEnabled(!active);
        View projectPick = findViewById(R.id.project_pick);
        if (projectPick != null) projectPick.setEnabled(!active && connected);
        findViewById(R.id.create).setEnabled(!active && connected);
        history.setEnabled(!active && connected);
    }

    /** The list stays on screen after a failure, so its badges keep polling and may ask for it again. */
    private void listFailed() {
        seenUnlisted = new java.util.HashSet<>();
        setBusy(false, R.string.rpc_failed);
        scheduleListRefresh();
    }

    private void loadList() {
        cancelScheduledListRefresh();
        setBusy(true, R.string.loading_list);
        // Don't keep a failed first read busy for a second RPC deadline.
        gateway.rpc("session.list", fields("scope", "live", "limit", 80, "picker", true), live -> {
            if (live == null || live.optJSONArray("sessions") == null) {
                listFailed();
                return;
            }
            gateway.rpc("session.list", fields("scope", "stored", "limit", 80, "picker", true), stored -> listed(live, stored));
        });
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
            listFailed();
            return;
        }
        allRows = merge(live.optJSONArray("sessions"), stored.optJSONArray("sessions"));
        for (JSONObject row : allRows) {
            String sid = text(row, "session_id");
            String t = text(row, "title");
            if (!t.isEmpty()) app.rememberTitle(sid, t, false);
            else app.rememberTitle(sid, text(row, "preview"), true);
        }
        listAdapter = new BaseAdapter() {
            public int getCount() { return visibleRows.size(); }
            public JSONObject getItem(int i) { return visibleRows.get(i); }
            public long getItemId(int i) { return i; }
            public View getView(int i, View recycled, ViewGroup parent) {
                View v = recycled == null ? getLayoutInflater().inflate(R.layout.conversation, parent, false) : recycled;
                JSONObject row = getItem(i);
                String sid = text(row, "session_id");
                boolean running = row.optBoolean("running");
                boolean pinned = row.optBoolean("pinned");
                int badgeRes = badgeLabel(row);
                boolean urgent = badgeRes == R.string.badge_waiting;
                TextView num = v.findViewById(R.id.slot_num);
                View rail = v.findViewById(R.id.slot_rail);
                View dot = v.findViewById(R.id.slot_dot);
                if (num != null) {
                    num.setText(String.format(java.util.Locale.US, "%02d", i + 1));
                    num.setTextColor(getColor((running || urgent) ? R.color.bezel_ink : R.color.ink_secondary));
                }
                if (rail != null) rail.setBackgroundColor(getColor((running || urgent) ? R.color.signal_vermilion : R.color.panel_header));
                if (dot != null) dot.setBackgroundResource(urgent ? R.drawable.led_signal : running ? R.drawable.led_green : R.drawable.led_muted);
                ((TextView)v.findViewById(R.id.name)).setText((pinned ? "★ " : "") + title(row));
                TextView updatedAt = v.findViewById(R.id.updated_at);
                if (updatedAt != null) {
                    String rel = formatRelativeTime(ChatActivity.this, row);
                    updatedAt.setText(rel);
                    updatedAt.setVisibility(rel.isEmpty() ? View.GONE : View.VISIBLE);
                }
                TextView badge = v.findViewById(R.id.state_badge);
                if (badge != null) {
                    if (badgeRes != 0) {
                        badge.setText(badgeRes);
                        badge.setVisibility(View.VISIBLE);
                        badge.setTextColor(getColor(badgeRes == R.string.badge_running ? R.color.led_green : R.color.signal_vermilion_dark));
                    } else {
                        badge.setVisibility(View.GONE);
                    }
                }
                View more = v.findViewById(R.id.row_more);
                if (more != null) more.setOnClickListener(btn -> showSessionActions(row));
                String subtitle = text(row, "last_reply");
                if (subtitle.isEmpty()) subtitle = text(row, "source");
                TextView preview = v.findViewById(R.id.preview);
                preview.setText(running ? getString(R.string.active) : ChatAlerts.cleanPreview(subtitle, 160));
                preview.setTextColor(getColor(running ? R.color.signal_vermilion : R.color.ink_secondary));
                TextView meta = v.findViewById(R.id.meta);
                if (meta != null) {
                    String folder = shortPath(text(row, "cwd"));
                    String model = text(row, "model");
                    StringBuilder info = new StringBuilder();
                    if (!folder.isEmpty()) info.append(folder);
                    if (!model.isEmpty()) {
                        if (info.length() > 0) info.append(" · ");
                        info.append(model);
                    }
                    meta.setText(info.toString());
                    meta.setVisibility(info.length() > 0 ? View.VISIBLE : View.GONE);
                }
                return v;
            }
        };
        history.setAdapter(listAdapter);
        setBusy(false, 0);
        applyFilters();
        if (target.isEmpty()) gateway.rpc("session.active_list", fields(), this::applyStatuses);
        scheduleListRefresh();
        if (!target.isEmpty()) {
            for (JSONObject row : allRows) {
                if (target.equals(text(row, "session_id"))) { openChat(row); return; }
            }
            resolveTarget(target, "live", false);
        }
        // Both background reads fill the same displayed rows, even for IDs in both lists.
        var missing = new java.util.HashMap<String, JSONObject>();
        for (JSONObject row : allRows) {
            if (text(row, "title").isEmpty() && text(row, "preview").isEmpty())
                missing.put(text(row, "session_id"), row);
        }
        previews("live", live.optJSONArray("sessions"), missing);
        previews("stored", stored.optJSONArray("sessions"), missing);
    }

    // A tapped or restored chat may have left the live list. Keep the picker usable during lookup.
    private void resolveTarget(String id, String scope, boolean earlierFailed) {
        var adapter = history.getAdapter();
        gateway.rpc("session.list", fields("scope", scope, "limit", 200), page -> {
            if (history == null || history.getAdapter() != adapter || busy || !connected
                    || !id.equals(target) || !binding.equals(app.access.binding())) return;
            JSONArray sessions = page == null ? null : page.optJSONArray("sessions");
            if (sessions != null) {
                for (int i = 0; i < sessions.length(); i++) {
                    JSONObject row = sessions.optJSONObject(i);
                    if (id.equals(text(row, "session_id"))) { openChat(row); return; }
                }
            }
            boolean failedRead = earlierFailed || sessions == null;
            if (scope.equals("live")) { resolveTarget(id, "stored", failedRead); return; }
            if (!failedRead) target = ""; // Never resume an unlisted ID or fall back to another chat.
            setBusy(false, R.string.rpc_failed);
        });
    }

    private void previews(String scope, JSONArray page, Map<String, JSONObject> missing) {
        var wanted = new java.util.HashSet<String>();
        for (int i = 0; i < page.length(); i++) {
            JSONObject row = page.optJSONObject(i);
            String id = text(row, "session_id");
            if (row != null && row.optInt("message_count", 0) > 0 && missing.containsKey(id)) wanted.add(id);
        }
        if (wanted.isEmpty() || history == null || !connected) return;
        var adapter = (BaseAdapter)history.getAdapter();
        gateway.rpc("session.list", fields("scope", scope, "limit", 80, "picker", true), result -> {
            if (history == null || history.getAdapter() != adapter || result == null) return;
            JSONArray details = result.optJSONArray("sessions");
            if (details == null) return;
            for (int i = 0; i < details.length(); i++) {
                JSONObject detail = details.optJSONObject(i);
                String id = text(detail, "session_id"), preview = text(detail, "preview");
                if (!wanted.contains(id) || preview.isEmpty()) continue;
                JSONObject row = missing.remove(id); // First nonempty preview wins across scopes.
                if (row == null) continue;
                try { row.put("preview", preview); }
                catch (org.json.JSONException ignored) { /* Keep the compact row. */ }
                if (!id.isEmpty()) app.sessionTitles.putIfAbsent(id, preview);
            }
            adapter.notifyDataSetChanged();
        });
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
        cancelScheduledListRefresh();
        closeInboxDialog();
        setBusy(true, R.string.opening_chat);
        String id = text(row, "session_id");
        openingId = id;
        openingEvents.clear();
        if (!target.equals(id)) target = ""; // An explicit selection replaces a failed notification request.
        JSONObject params = row == null ? newSessionParams() : Room.resume(id);
        gateway.rpc(row == null ? "session.create" : "session.resume", params, snapshot -> {
            boolean gap = openingId == null;
            openingId = null;
            // A newer notification may have arrived while this request was in flight.
            if (!target.isEmpty() && !target.equals(id)) {
                String opened = text(snapshot, "session_id"), sub = text(snapshot, "subscription_id");
                if (!opened.isEmpty() && !sub.isEmpty() && (id.isEmpty() || id.equals(opened))) {
                    gateway.rpc("session.detach", fields("session_id", opened, "subscription_id", sub), ignored -> {});
                }
                if (connected) loadList();
                return;
            }
            if (!Room.valid(snapshot, id)) { listFailed(); return; }
            busy = false;
            // Fanout can retire the subscription before the first reply creates a Room.
            if (gap) {
                openChat(row == null ? snapshot : row);
                return;
            }
            target = "";
            history = null;
            status = null;
            // The first transcript send can synchronously call disconnected().
            String sid = text(snapshot, "session_id");
            room = new Room(this, gateway::rpc, () -> gateway.connect(null, null), sid, title(row));
            room.apply(snapshot);
            String initialDraft = sessionDrafts.remove(sid);
            if (!pendingShare.isEmpty()) {
                String merged = (initialDraft == null || initialDraft.isEmpty())
                        ? pendingShare
                        : initialDraft + "\n" + pendingShare;
                if (merged.length() > DRAFT_MAX_LENGTH) {
                    android.widget.Toast.makeText(this, R.string.share_too_long, android.widget.Toast.LENGTH_LONG).show();
                } else {
                    initialDraft = merged;
                    pendingShare = "";
                }
            }
            if (initialDraft != null && !initialDraft.isEmpty()) room.restoreDraft(initialDraft);
            long watermark = snapshot.optLong("last_sequence", -1);
            String epoch = text(snapshot, "replay_epoch");
            for (JSONObject early : openingEvents) {
                long seq = early.optLong("seq", -1);
                if (seq < 0 || !epoch.equals(text(early, "replay_epoch")) || seq > watermark) room.event(early);
            }
            openingEvents.clear();
        });
    }

    private JSONObject newSessionParams() {
        JSONObject p = fields("source", "gui", "request_id", UUID.randomUUID().toString(),
                "client", fields("name", "hermes-android", "kind", "mobile"));
        if (!activeProjectPath.isEmpty()) {
            try {
                p.put("cwd", activeProjectPath);
                p.put("cwd_explicit", true);
            } catch (org.json.JSONException ignored) {}
        }
        return p;
    }

    private static final int DRAFT_MAX_LENGTH = 16000;
    private final java.util.ArrayList<JSONObject> openingEvents = new java.util.ArrayList<>();

    String lastGatewayError() { return gateway == null ? "" : gateway.lastError(); }
    JSONObject lastGatewayErrorData() { return gateway == null ? null : gateway.lastErrorData(); }

    String withReason(int fallback) {
        String base = getString(fallback);
        String reason = lastGatewayError();
        if (reason == null || reason.trim().isEmpty()) return base;
        String shortReason = reason.trim();
        if (shortReason.length() > 140) shortReason = shortReason.substring(0, 139) + "…";
        return base + " (" + shortReason + ")";
    }

    boolean canLoadMedia() { return connected && gateway != null; }

    void fetchImage(Room source, String path, java.util.function.Consumer<android.graphics.Bitmap> done) {
        if (source != room || !connected || gateway == null) { done.accept(null); return; }
        gateway.image(path, bitmap -> {
            if (room != source || isFinishing() || isDestroyed()) return;
            done.accept(bitmap);
        });
    }

    void showBitmap(android.graphics.Bitmap bitmap) {
        if (bitmap == null || isFinishing() || isDestroyed()) return;
        closeImage();
        var photo = new TrialActivity.Zoom(this);
        photo.setImageBitmap(bitmap);
        photo.setContentDescription(getString(R.string.zoom));
        viewer = new android.app.AlertDialog.Builder(this).setView(photo)
                .setPositiveButton(R.string.close_image, null).create();
        viewer.getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        viewer.show();
    }

    void openImage(Room source, String path) {
        if (source != room || !connected || imageLoading) return;
        int request = ++imageRequest;
        imageLoading = true;
        gateway.image(path, bitmap -> {
            if (request != imageRequest) return;
            imageLoading = false;
            if (room != source || !connected || isFinishing() || isDestroyed()) return;
            if (bitmap == null) {
                android.widget.Toast.makeText(this, R.string.image_failed, android.widget.Toast.LENGTH_LONG).show();
                return;
            }
            showBitmap(bitmap);
        });
    }

    void pickImage(Room source) {
        if (source != room || !connected) return;
        Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
        intent.addCategory(Intent.CATEGORY_OPENABLE);
        intent.setType("image/*");
        try {
            startActivityForResult(intent, PICK_IMAGE);
        } catch (android.content.ActivityNotFoundException e) {
            Toast.makeText(this, R.string.attach_failed, Toast.LENGTH_SHORT).show();
        }
    }

    @Override protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        if (request != PICK_IMAGE || result != RESULT_OK || data == null || data.getData() == null || room == null) return;
        android.net.Uri uri = data.getData();
        Room targetRoom = room;
        targetRoom.attaching(true);
        app.io.execute(() -> {
            String name = queryDisplayName(uri);
            String encoded = null;
            try (java.io.InputStream in = getContentResolver().openInputStream(uri)) {
                encoded = ReplyImage.encodeForUpload(in);
            } catch (java.io.IOException | RuntimeException ignored) {}
            String b64 = encoded;
            runOnUiThread(() -> {
                if (isFinishing() || isDestroyed() || room != targetRoom) return;
                if (b64 == null) {
                    targetRoom.attaching(false);
                    Toast.makeText(this, R.string.attach_failed, Toast.LENGTH_SHORT).show();
                } else {
                    targetRoom.attachImage(name, b64);
                }
            });
        });
    }

    private String queryDisplayName(android.net.Uri uri) {
        try (android.database.Cursor c = getContentResolver().query(uri,
                new String[]{android.provider.OpenableColumns.DISPLAY_NAME}, null, null, null)) {
            if (c != null && c.moveToFirst()) {
                String n = c.getString(0);
                if (n != null && !n.trim().isEmpty()) return n.trim();
            }
        } catch (RuntimeException ignored) {}
        return "photo.jpg";
    }

    private boolean imageLoading;
    private int imageRequest;
    private android.app.AlertDialog viewer;
    private void closeImage() {
        imageRequest++;
        imageLoading = false;
        if (viewer != null) { viewer.dismiss(); viewer = null; }
    }

    void leaveRoom() {
        if (room != null && closeRoom()) showList();
    }

    /** Leaves the open chat and keeps its unsent draft; false while it cannot be left. */
    private boolean closeRoom() {
        String draftText = room.currentDraft();
        String roomId = room.id();
        if (!room.leave()) return false;
        if (draftText != null && !draftText.isEmpty()) sessionDrafts.put(roomId, draftText);
        else sessionDrafts.remove(roomId);
        room = null;
        return true;
    }

    void openBranchedSession(String sessionId) {
        if (sessionId == null || sessionId.isEmpty() || !connected || gateway == null) return;
        if (room != null && !closeRoom()) return;
        target = sessionId;
        targetUser = username;
        showList(); // The loaded list resumes the target.
    }

    @Override public void onBackPressed() {
        if (room != null) leaveRoom(); else super.onBackPressed();
    }

    @Override public void event(JSONObject event) {
        if (room != null) room.event(event);
        else if (openingId != null && (openingId.isEmpty() || openingId.equals(text(event, "session_id")))) {
            if ("session.replay_gap".equals(text(event, "type"))) openingId = null;
            else openingEvents.add(event);
        }
        if (signedIn && binding.equals(app.access.binding()) && ChatService.allowed(app)
                && !prefs.getBoolean("paused", false)) new ChatAlerts(app, binding).event(event);
    }

    private boolean validTap(Intent intent) {
        String account = app.access.binding();
        return !account.isEmpty() && account.equals(intent.getStringExtra("binding"))
                && intent.getStringExtra("conversation") != null;
    }

    @Override protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        String shared = intent == null ? null : intent.getStringExtra("shared_text");
        if (shared != null && !shared.trim().isEmpty()) {
            pendingShare = shared.trim();
            if (room == null) updateShareBanner();
            else if (!room.editing()) {
                room.restoreDraft(pendingShare);
                pendingShare = "";
            }
            return;
        }
        if (!validTap(intent) || !binding.equals(app.access.binding())) return;
        String id = intent.getStringExtra("conversation");
        if (id.isEmpty()) { new ChatAlerts(app, binding).read(""); return; }
        if (room != null && room.id().equals(id)) { closeImage(); room.reload(); return; }
        if (room != null && room.editing()) {
            Toast.makeText(this, R.string.notify_pending, Toast.LENGTH_LONG).show();
            return;
        }
        target = id;
        targetUser = username;
        closeImage();
        if (gateway == null) restore(true);
        else if (room != null) leaveRoom();
        else if (!busy && signedIn) {
            if (connected) loadList();
            else { setBusy(true, R.string.loading); gateway.connect(null, null); }
        }
    }

    /** What a theme change or rotation must not lose. Held in memory, so drafts never reach storage. */
    private record Kept(java.util.Map<String, String> drafts, String projectId, String projectName,
            String projectPath, List<String> projectFolders) {}

    @Override public Object onRetainNonConfigurationInstance() {
        return new Kept(new java.util.HashMap<>(sessionDrafts), activeProjectId, activeProjectName,
                activeProjectPath, activeProjectFolders);
    }

    @Override protected void onSaveInstanceState(android.os.Bundle out) {
        super.onSaveInstanceState(out);
        out.putString("binding", binding);
        out.putString("conversation", room == null ? target : room.id());
        out.putString("username", username);
        out.putString("targetUser", targetUser);
        out.putString("pendingShare", pendingShare);
    }

    private void logout() {
        cancelScheduledListRefresh();
        closeInboxDialog();
        sessionDrafts.clear();
        searchQuery = "";
        activeFilter = FILTER_ALL;
        pendingShare = "";
        app.signOut();
        if (gateway != null) gateway.close();
        finish();
    }

    String server() { return origin; }

    void stopViewing(String id) {
        if (resumed && id.equals(app.visibleChat)) app.visibleChat = null;
    }

    void viewing(String id) {
        if (!signedIn || !resumed || !connected || !binding.equals(app.access.binding())) return;
        app.visibleChat = id;
        new ChatAlerts(app, binding).read(id);
    }

    @Override protected void onResume() {
        super.onResume();
        resumed = true;
        if (app == null || isFinishing()) return;
        app.receiverChanged = this::updateAlerts;
        if (signedIn) {
            if (!binding.equals(app.access.binding())) { finish(); return; }
            if (room == null && history != null) scheduleListRefresh();
            notifications();
            if (room != null && room.attached()) viewing(room.id());
        }
    }

    @Override protected void onPause() {
        resumed = false;
        cancelScheduledListRefresh();
        if (app != null) {
            app.visibleChat = null;
            app.receiverChanged = null;
        }
        super.onPause();
    }

    void notifications() {
        if (app.access.binding().isEmpty() || prefs.getBoolean("paused", false)) { updateAlerts(); return; }
        if (ChatService.allowed(app)) {
            if (app.receiver == null) {
                app.receiverState = R.string.notify_connecting;
                try { startForegroundService(new Intent(this, ChatService.class)); }
                catch (RuntimeException denied) { app.receiverState = R.string.notify_problem; }
            }
        } else {
            app.stopReceiver();
            if (Build.VERSION.SDK_INT >= 33 && !prefs.getBoolean("asked", false)
                    && checkSelfPermission(android.Manifest.permission.POST_NOTIFICATIONS) != android.content.pm.PackageManager.PERMISSION_GRANTED) {
                prefs.edit().putBoolean("asked", true).apply();
                requestPermissions(new String[]{android.Manifest.permission.POST_NOTIFICATIONS}, ASK);
            }
        }
        updateAlerts();
    }

    @Override public void onRequestPermissionsResult(int request, String[] permissions, int[] grants) {
        super.onRequestPermissionsResult(request, permissions, grants);
        if (request == ASK && signedIn && resumed) notifications();
    }

    private void updateAlerts() {
        TextView state = findViewById(R.id.alerts);
        if (state == null) return;
        boolean paused = prefs.getBoolean("paused", false);
        boolean allowed = ChatService.allowed(app);
        int label = paused ? R.string.notify_inactive : !allowed ? R.string.notify_off : app.receiverState;
        state.setText(label);
        findViewById(R.id.test_alert).setEnabled(label == R.string.notify_on || label == R.string.notify_session);
    }

    private void alertSettings() {
        boolean stop = !prefs.getBoolean("paused", false) && app.receiver != null && ChatService.allowed(app);
        boolean previewOn = ChatAlerts.previewEnabled(prefs);
        android.widget.CheckBox previewCheck = new android.widget.CheckBox(this);
        previewCheck.setText(R.string.notify_preview_toggle);
        previewCheck.setChecked(previewOn);
        int pad = Math.round(20 * getResources().getDisplayMetrics().density);
        android.widget.LinearLayout box = new android.widget.LinearLayout(this);
        box.setOrientation(android.widget.LinearLayout.VERTICAL);
        box.setPadding(pad, Math.round(8 * getResources().getDisplayMetrics().density), pad, 0);
        TextView info = new TextView(this);
        info.setText(R.string.notify_info);
        info.setTextColor(getColor(R.color.ink_secondary));
        info.setTextSize(14);
        box.addView(info);
        android.widget.LinearLayout.LayoutParams lp = new android.widget.LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        lp.topMargin = Math.round(12 * getResources().getDisplayMetrics().density);
        box.addView(previewCheck, lp);
        previewCheck.setOnCheckedChangeListener((buttonView, isChecked) -> {
            prefs.edit().putBoolean(ChatAlerts.PREF_PREVIEW, isChecked).apply();
            if (!isChecked) new ChatAlerts(app, binding).redactActive();
        });
        new android.app.AlertDialog.Builder(this).setTitle(R.string.alerts_channel)
                .setView(box)
                .setPositiveButton(stop ? R.string.notify_disable : R.string.notify_enable, (d, w) -> {
                    prefs.edit().putBoolean("paused", stop).apply();
                    if (stop) app.stopReceiver();
                    else if (!ChatService.allowed(app)) systemSettings();
                    notifications();
                }).setNeutralButton(R.string.notify_settings, (d, w) -> systemSettings())
                .setNegativeButton(android.R.string.cancel, null).show();
    }

    private void systemSettings() {
        startActivity(new Intent(android.provider.Settings.ACTION_APP_NOTIFICATION_SETTINGS)
                .putExtra(android.provider.Settings.EXTRA_APP_PACKAGE, getPackageName()));
    }

    @Override protected void onDestroy() {
        cancelScheduledListRefresh();
        closeInboxDialog();
        closeImage();
        if (gateway != null) gateway.close();
        super.onDestroy();
    }
}
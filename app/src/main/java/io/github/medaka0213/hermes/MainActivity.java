package io.github.medaka0213.hermes;

import android.app.Activity;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Intent;
import android.content.SharedPreferences;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.text.Editable;
import android.text.TextWatcher;
import android.view.View;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputMethodManager;
import android.widget.Button;
import android.widget.EditText;
import android.widget.TextView;
import android.widget.Toast;
import java.io.File;
import java.util.concurrent.Future;
import java.util.function.Function;

/** Server picker. No WebView, password entry, or Gateway credentials here. */
public final class MainActivity extends Activity {
    private static final String SERVER = "origin";
    private final Handler ui = new Handler(Looper.getMainLooper());
    private SharedPreferences prefs;
    private EditText address;
    private TextView feedback;
    private Button connect, change, help;
    private boolean editing;
    private String saved;
    private String pendingShare = "";
    private String theme;
    Function<String, Webapp.Result> discovery = Webapp::check;
    private Future<?> request;
    private int generation;

    @Override protected void attachBaseContext(android.content.Context newBase) {
        theme = ThemeMode.get(newBase);
        super.attachBaseContext(ThemeMode.wrap(newBase));
    }

    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        setContentView(R.layout.connect);
        prefs = getSharedPreferences("webapp", MODE_PRIVATE);
        saved = prefs.getString(SERVER, "");
        address = findViewById(R.id.address);
        feedback = findViewById(R.id.feedback);
        connect = findViewById(R.id.connect);
        change = findViewById(R.id.change);
        help = findViewById(R.id.help);

        address.addTextChangedListener(new TextWatcher() {
            @Override public void beforeTextChanged(CharSequence s, int start, int count, int after) {}
            @Override public void onTextChanged(CharSequence s, int start, int before, int count) {}
            @Override public void afterTextChanged(Editable value) {
                if (!editing) return;
                visible(R.id.feedback, false);
                connect.setText(R.string.connect);
            }
        });
        address.setOnEditorActionListener((v, action, event) -> {
            if (action != EditorInfo.IME_ACTION_GO) return false;
            connect.performClick();
            return true;
        });
        findViewById(R.id.paste).setOnClickListener(v -> paste());
        View themeBtn = findViewById(R.id.theme_btn);
        if (themeBtn != null) themeBtn.setOnClickListener(v -> ThemeMode.showPicker(this, false));
        connect.setOnClickListener(v -> check());
        change.setOnClickListener(v -> show(!editing));
        findViewById(R.id.forget).setOnClickListener(v -> {
            ((TrialApp)getApplication()).signOut();
            prefs.edit().remove(SERVER).apply();
            saved = "";
            show(true);
            Toast.makeText(this, R.string.forgot, Toast.LENGTH_LONG).show();
        });
        help.setOnClickListener(v -> {
            View instructions = findViewById(R.id.instructions);
            boolean expand = instructions.getVisibility() != View.VISIBLE;
            instructions.setVisibility(expand ? View.VISIBLE : View.GONE);
            help.setText(expand ? R.string.help_open : R.string.help);
            refreshTrialLink();
            if (expand) instructions.post(() -> instructions.requestRectangleOnScreen(
                    new android.graphics.Rect(0, 0, instructions.getWidth(), instructions.getHeight())));
        });
        findViewById(R.id.adb).setOnClickListener(v -> {
            if (paired()) startActivity(new Intent(this, TrialActivity.class));
            else visible(R.id.adb_hint, true);
        });
        // A recreated screen keeps the form open if it was open, with what was typed. Fields do not
        // save their own text (the Field style), so the address is carried here.
        show(state == null ? saved.isEmpty() : state.getBoolean("editing", saved.isEmpty()));
        String typed = state == null ? null : state.getString("address");
        if (typed != null) address.setText(typed);
        if (state != null) pendingShare = state.getString("pendingShare", "");
        captureShare(getIntent());
    }

    @Override protected void onSaveInstanceState(Bundle out) {
        super.onSaveInstanceState(out);
        out.putString("pendingShare", pendingShare);
        out.putBoolean("editing", editing);
        if (editing) out.putString("address", address.getText().toString());
    }

    @Override protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        captureShare(intent);
    }

    private void captureShare(Intent intent) {
        if (intent == null || !Intent.ACTION_SEND.equals(intent.getAction())) return;
        String type = intent.getType();
        if (type == null || !type.startsWith("text/")) return;
        CharSequence rawBody = intent.getCharSequenceExtra(Intent.EXTRA_TEXT);
        CharSequence rawSubject = intent.getCharSequenceExtra(Intent.EXTRA_SUBJECT);
        String body = rawBody == null ? null : rawBody.toString();
        String subject = rawSubject == null ? null : rawSubject.toString();
        StringBuilder sb = new StringBuilder();
        if (subject != null && !subject.trim().isEmpty() && (body == null || !body.contains(subject.trim()))) {
            sb.append(subject.trim()).append('\n');
        }
        if (body != null && !body.trim().isEmpty()) sb.append(body.trim());
        String text = sb.toString().trim();
        if (text.isEmpty()) return;
        if (text.length() > 8000) text = text.substring(0, 8000);
        pendingShare = text;
        intent.setAction(null);
        if (!saved.isEmpty() && !editing) openWebapp(saved);
    }

    private boolean paired() { return new File(getFilesDir(), "channel.json").isFile(); }

    private void refreshTrialLink() {
        visible(R.id.adb, paired() || findViewById(R.id.instructions).getVisibility() == View.VISIBLE);
        visible(R.id.adb_hint, false);
    }

    @Override protected void onResume() {
        super.onResume();
        if (!ThemeMode.get(this).equals(theme)) {
            recreate();
            return;
        }
        refreshTrialLink();
    }

    private void visible(int id, boolean show) {
        findViewById(id).setVisibility(show ? View.VISIBLE : View.GONE);
    }

    private void show(boolean edit) {
        cancelCheck();
        editing = edit;
        ((TextView)findViewById(R.id.headline)).setText(edit ? R.string.headline : R.string.saved);
        ((TextView)findViewById(R.id.server)).setText(saved);
        TextView mod = findViewById(R.id.mod_title);
        if (mod != null) mod.setText(edit ? R.string.mod_gateway : R.string.mod_saved);
        TextView mode = findViewById(R.id.tel_mode_val);
        if (mode != null) mode.setText(edit ? R.string.tel_setup : R.string.tel_saved);
        visible(R.id.lead, edit);
        visible(R.id.form, edit);
        visible(R.id.server, !edit);
        visible(R.id.change, !saved.isEmpty());
        visible(R.id.forget, edit && !saved.isEmpty());
        visible(R.id.feedback, false);
        visible(R.id.instructions, false);
        help.setText(R.string.help);
        refreshTrialLink();
        change.setText(edit ? R.string.back : R.string.change);
        connect.setText(edit ? R.string.connect : R.string.open);
        address.setText(edit ? saved : "");
        address.setSelection(address.length());
        findViewById(R.id.page).scrollTo(0, 0);
    }

    private void paste() {
        ClipData clip = getSystemService(ClipboardManager.class).getPrimaryClip();
        CharSequence value = clip == null || clip.getItemCount() == 0 ? null : clip.getItemAt(0).getText();
        if (value == null || value.length() == 0) { error(R.string.no_clip); return; }
        if (value.length() > 512) { error(R.string.invalid); return; }
        String origin = validate(value.toString());
        if (origin != null) {
            address.setText(origin);
            address.setSelection(address.length());
        }
    }

    private String validate(String input) {
        try {
            return Webapp.address(input);
        } catch (Webapp.InvalidAddress problem) {
            error(switch (problem.reason) {
                case EMPTY -> R.string.empty;
                case HTTPS -> R.string.need_https;
                case LOCAL -> R.string.local;
                case ROOT -> R.string.root_only;
                case INVALID -> R.string.invalid;
            });
            return null;
        }
    }

    private void check() {
        if (request != null) return;
        String origin = validate(editing ? address.getText().toString() : saved);
        if (origin == null) return;
        if (editing) {
            address.setText(origin);
            getSystemService(InputMethodManager.class).hideSoftInputFromWindow(address.getWindowToken(), 0);
        }
        visible(R.id.feedback, false);
        busy(true);
        int ticket = ++generation;
        request = ((TrialApp)getApplication()).io.submit(() -> {
            Webapp.Result result = discovery.apply(origin);
            ui.post(() -> {
                if (generation != ticket) return;
                cancelCheck();
                if (result == Webapp.Result.READY) openWebapp(origin);
                else error(message(result));
            });
        });
        ui.postDelayed(() -> {
            if (generation != ticket) return;
            cancelCheck();
            error(R.string.timeout);
        }, 12000);
    }

    private static int message(Webapp.Result result) {
        return switch (result) {
            case NO_LOGIN -> R.string.no_login;
            case NOT_WEBAPP -> R.string.not_webapp;
            case REDIRECT -> R.string.redirect;
            case DENIED -> R.string.denied;
            case SERVER -> R.string.server_error;
            case DNS -> R.string.dns;
            case TLS -> R.string.cert;
            case TIMEOUT -> R.string.timeout;
            default -> R.string.offline;
        };
    }

    private void busy(boolean active) {
        connect.setEnabled(!active);
        connect.setText(active ? R.string.checking : (editing ? R.string.connect : R.string.open));
        address.setEnabled(!active);
        findViewById(R.id.paste).setEnabled(!active);
        TextView link = findViewById(R.id.tel_link_val);
        View dot = findViewById(R.id.tel_link_dot);
        if (link != null) {
            link.setText(active ? R.string.tel_checking : R.string.tel_https);
            link.setTextColor(getColor(active ? R.color.signal_vermilion : R.color.led_green));
        }
        if (dot != null) dot.setBackgroundResource(active ? R.drawable.led_signal : R.drawable.led_green);
    }

    private void cancelCheck() {
        generation++;
        ui.removeCallbacksAndMessages(null);
        if (request == null) return;
        request.cancel(true);
        request = null;
        busy(false);
    }

    @Override protected void onPause() {
        // Do not change screens later if the user left while the network was slow.
        cancelCheck();
        super.onPause();
    }

    private void error(int message) {
        feedback.setText(message);
        visible(R.id.feedback, true);
        connect.setText(R.string.retry);
    }

    void openWebapp(String origin) {
        try {
            origin = Webapp.address(origin);
        } catch (Webapp.InvalidAddress e) {
            show(true);
            error(R.string.invalid);
            return;
        }
        if (!origin.equals(saved)) ((TrialApp)getApplication()).signOut();
        Intent chat = new Intent(this, ChatActivity.class).putExtra(SERVER, origin);
        if (!pendingShare.isEmpty()) {
            chat.putExtra("shared_text", pendingShare);
            pendingShare = "";
        }
        startActivity(chat);
        prefs.edit().putString(SERVER, origin).apply();
        saved = origin;
        show(false);
    }
}

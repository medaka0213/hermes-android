package io.github.medaka0213.hermes.lite;

import android.Manifest;
import android.app.Dialog;
import android.graphics.Bitmap;
import android.view.Gravity;
import android.widget.Button;
import android.widget.FrameLayout;
import android.app.AlertDialog;
import android.content.ActivityNotFoundException;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.provider.Settings;
import android.view.HapticFeedbackConstants;
import android.view.MotionEvent;
import android.view.accessibility.AccessibilityManager;
import android.database.Cursor;
import android.provider.OpenableColumns;
import android.view.View;
import android.widget.ScrollView;
import android.widget.TextView;
import android.widget.Toast;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.Semaphore;

import androidx.core.graphics.Insets;
import androidx.core.view.ViewCompat;
import androidx.core.view.WindowCompat;
import androidx.core.view.WindowInsetsCompat;
import androidx.core.view.WindowInsetsControllerCompat;

import com.google.androidgamesdk.GameActivity;

/**
 * The Rust client's activity (libhermes_android.so, started by GameActivity): GameActivity gives
 * it the soft keyboard. This class only does what the native code cannot do itself: the insets,
 * the clipboard, opening links, the Keystore and notifications.
 */
public final class HermesActivity extends GameActivity {
    /**
     * Where the system bars, the display cutout and the keyboard cover the window. The app draws
     * under all of them (GameActivity does not fit the window to the bars), so it leaves their
     * room empty itself.
     */
    @Override
    public WindowInsetsCompat onApplyWindowInsets(View view, WindowInsetsCompat insets) {
        Insets covered = insets.getInsets(WindowInsetsCompat.Type.systemBars()
                | WindowInsetsCompat.Type.displayCutout() | WindowInsetsCompat.Type.ime());
        onInsets(covered.left, covered.top, covered.right, covered.bottom);
        return super.onApplyWindowInsets(view, insets);
    }

    /** Draws the bars' icons for the app's background: called by the native code. */
    public void setDarkBars(boolean dark) {
        runOnUiThread(() -> {
            WindowInsetsControllerCompat bars = WindowCompat.getInsetsController(getWindow(), getWindow().getDecorView());
            bars.setAppearanceLightStatusBars(!dark);
            bars.setAppearanceLightNavigationBars(!dark);
        });
    }

    /** Puts {@code text} on the clipboard: called by the native code on a long press. */
    public void copyText(String text) {
        runOnUiThread(() -> {
            getWindow().getDecorView().performHapticFeedback(HapticFeedbackConstants.LONG_PRESS);
            ClipboardManager clipboard = getSystemService(ClipboardManager.class);
            clipboard.setPrimaryClip(ClipData.newPlainText("Hermes", text));
            // Android 13 and later show what was copied themselves.
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) {
                Toast.makeText(this, "コピーしました", Toast.LENGTH_SHORT).show();
            }
        });
    }

    /** What is on the clipboard as text, or null: called by the native code to paste. */
    public String clipboardText() {
        ClipData held = getSystemService(ClipboardManager.class).getPrimaryClip();
        if (held == null || held.getItemCount() == 0) {
            return null;
        }
        CharSequence text = held.getItemAt(0).coerceToText(this);
        return text == null ? null : text.toString();
    }

    /** Shows a message's text with the system's selection: called by the native code. */
    public void selectText(String text) {
        runOnUiThread(() -> {
            TextView shown = new TextView(this);
            shown.setText(text);
            shown.setTextSize(16);
            shown.setTextIsSelectable(true);
            int pad = Math.round(20 * getResources().getDisplayMetrics().density);
            shown.setPadding(pad, pad, pad, pad);
            ScrollView scroller = new ScrollView(this);
            scroller.addView(shown);
            new AlertDialog.Builder(this).setView(scroller).setPositiveButton("閉じる", null).show();
        });
    }

    /** Opens a web or mail address in another app: called by the native code on a tapped link. */
    public void openLink(String url) {
        runOnUiThread(() -> {
            try {
                startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(url)).addCategory(Intent.CATEGORY_BROWSABLE));
            } catch (ActivityNotFoundException e) {
                Toast.makeText(this, "開けるアプリがありません", Toast.LENGTH_SHORT).show();
            }
        });
    }

    /** Encrypts for the saved sign-in: called by the native code. Null when it cannot. */
    public byte[] seal(byte[] plain) {
        return Keys.seal(plain);
    }

    /** What {@link #seal} was given, or null. */
    public byte[] unseal(byte[] sealed) {
        return Keys.unseal(sealed);
    }

    /** The extra of a notification's intent: which conversation it is about. */
    static final String CONVERSATION = "conversation";

    /** What a screen reader reads, as the native code last said. */
    private ScreenNodes nodes;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        Notices.setViewing(this, null);
        nodes = new ScreenNodes(mSurfaceView, this::tap);
        mSurfaceView.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_YES);
        ViewCompat.setAccessibilityDelegate(mSurfaceView, nodes);
        // Exploring by touch: the screen reader follows the finger over the nodes.
        mSurfaceView.setOnHoverListener((surface, event) -> nodes.dispatchHoverEvent(event));
        AccessibilityManager reader = getSystemService(AccessibilityManager.class);
        reader.addAccessibilityStateChangeListener(on -> onReading(on));
        onReading(reader.isEnabled());
        open(getIntent());
    }

    /** A screen reader's press of a node: a finger down and up in its middle (on the surface). */
    private void tap(float x, float y) {
        long now = android.os.SystemClock.uptimeMillis();
        for (int action : new int[] {MotionEvent.ACTION_DOWN, MotionEvent.ACTION_UP}) {
            MotionEvent event = MotionEvent.obtain(now, now, action, x, y, 0);
            event.setSource(android.view.InputDevice.SOURCE_TOUCHSCREEN);
            mSurfaceView.dispatchTouchEvent(event);
            event.recycle();
        }
    }

    /** `ACTION_OPEN_DOCUMENT` for a picture to attach. The bytes come back through {@link #onImagePicked}. */
    private static final int PICK_IMAGE = 0x7101;
    /** The same for a file of any kind. */
    private static final int PICK_FILE = 0x7102;
    /** Launch ids still waiting on the document picker, oldest first. */
    private final ArrayDeque<Long> imagePicks = new ArrayDeque<>();
    /** Pictures or files read from one picker. More than this are left unread. */
    private static final int MAX_PICKED = 4;
    /** Reads in flight. Each holds at most {@link #MAX_IMAGE_BYTES}. */
    private final Semaphore imageReads = new Semaphore(2);
    /** The most that is read from a document. Larger pictures are refused before they are decoded. */
    private static final int MAX_IMAGE_BYTES = 12_000_000;
    /** The same for a file sent as it is ({@code MAX_FILE} in desktop/core/src/images.rs). */
    private static final int MAX_FILE_BYTES = 20_000_000;

    /** Opens the document picker for one or more pictures: called by the native code. */
    public void pickImage(long id) {
        pick(id, false);
    }

    /** The same for files of any kind: called by the native code. */
    public void pickFile(long id) {
        pick(id, true);
    }

    private void pick(long id, boolean file) {
        runOnUiThread(() -> {
            imagePicks.addLast(id);
            Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
            intent.addCategory(Intent.CATEGORY_OPENABLE);
            intent.setType(file ? "*/*" : "image/*");
            intent.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true);
            try {
                startActivityForResult(intent, file ? PICK_FILE : PICK_IMAGE);
            } catch (ActivityNotFoundException e) {
                imagePicks.removeLast();
                onImagePickExpected(id, 1);
                onImagePicked(id, "photo.jpg", null);
            }
        });
    }

    @Override
    protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        if ((request != PICK_IMAGE && request != PICK_FILE) || imagePicks.isEmpty()) {
            return;
        }
        long id = imagePicks.removeFirst();
        if (result != RESULT_OK || data == null || isFinishing()) {
            onImagePickExpected(id, 0);
            return;
        }
        List<Uri> uris = new ArrayList<>();
        ClipData clip = data.getClipData();
        if (clip != null && clip.getItemCount() > 0) {
            for (int i = 0; i < clip.getItemCount() && uris.size() < MAX_PICKED; i++) {
                Uri uri = clip.getItemAt(i).getUri();
                if (uri != null) {
                    uris.add(uri);
                }
            }
        } else if (data.getData() != null) {
            uris.add(data.getData());
        }
        onImagePickExpected(id, uris.size());
        for (Uri uri : uris) {
            take(id, uri, request == PICK_FILE);
        }
    }

    /** Reads one document off the UI thread and hands the bytes to native code. Nothing about the URI is logged. */
    private void take(long id, Uri uri, boolean file) {
        new Thread(() -> {
            // One file at a time: it may be larger than a picture.
            int share = file ? 2 : 1;
            imageReads.acquireUninterruptibly(share);
            try {
                String name = displayName(uri, file ? "file" : "photo.jpg");
                byte[] data = readCapped(uri, file);
                runOnUiThread(() -> {
                    if (isFinishing() || isDestroyed()) {
                        return;
                    }
                    onImagePicked(id, name, data);
                });
            } finally {
                imageReads.release(share);
            }
        }, "hermes-image").start();
    }

    private String displayName(Uri uri, String unnamed) {
        try (Cursor cursor = getContentResolver().query(uri, new String[] {OpenableColumns.DISPLAY_NAME}, null, null, null)) {
            if (cursor != null && cursor.moveToFirst()) {
                String name = cursor.getString(0);
                if (name != null && !name.trim().isEmpty()) {
                    return name.trim();
                }
            }
        } catch (RuntimeException ignored) {
            // The bytes still go, under a plain name.
        }
        return unnamed;
    }

    private byte[] readCapped(Uri uri, boolean file) {
        int most = file ? MAX_FILE_BYTES : MAX_IMAGE_BYTES;
        String type = getContentResolver().getType(uri);
        if (!file && type != null && !type.startsWith("image/")) {
            return null;
        }
        try (Cursor cursor = getContentResolver().query(uri, new String[] {OpenableColumns.SIZE}, null, null, null)) {
            if (cursor != null && cursor.moveToFirst() && !cursor.isNull(0) && cursor.getLong(0) > most) {
                return null;
            }
        } catch (RuntimeException ignored) {
            // The read itself stops at the cap.
        }
        try (InputStream in = getContentResolver().openInputStream(uri)) {
            if (in == null) {
                return null;
            }
            ByteArrayOutputStream raw = new ByteArrayOutputStream();
            byte[] buf = new byte[16384];
            int n;
            while ((n = in.read(buf)) >= 0) {
                if (raw.size() + n > most) {
                    return null;
                }
                raw.write(buf, 0, n);
            }
            return raw.size() == 0 ? null : raw.toByteArray();
        } catch (IOException | RuntimeException ignored) {
            return null;
        }
    }

    /** Recording, and playing a reply read aloud. */
    private final Voices voices = new Voices(this);
    /** The recording that waits for the reader to allow the microphone, or 0. */
    private long recordOnceAllowed;
    private static final int ASK_MICROPHONE = 2;

    /** Starts recording, asking for the microphone first if need be: called by the native code. */
    public void record(long id) {
        runOnUiThread(() -> {
            if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) {
                voices.record(id);
            } else {
                recordOnceAllowed = id;
                requestPermissions(new String[] {Manifest.permission.RECORD_AUDIO}, ASK_MICROPHONE);
            }
        });
    }

    /** Called by the native code. */
    public void finishRecording() {
        runOnUiThread(voices::finish);
    }

    /** Called by the native code. */
    public void cancelRecording() {
        runOnUiThread(() -> {
            recordOnceAllowed = 0;
            voices.cancel();
        });
    }

    /** Called by the native code. */
    public void playSound(long id, String mime, byte[] sound) {
        runOnUiThread(() -> voices.play(id, mime, sound));
    }

    /** Called by the native code. */
    public void stopSound() {
        runOnUiThread(voices::silence);
    }

    /** An image of a reply, full screen: called by the native code once it is read. */
    public void showImage(byte[] data, String name) {
        Bitmap image = ZoomImageView.decode(data);
        runOnUiThread(() -> {
            if (image == null) {
                Toast.makeText(this, "画像を開けませんでした", Toast.LENGTH_SHORT).show();
                return;
            }
            Dialog full = new Dialog(this, android.R.style.Theme_Black_NoTitleBar_Fullscreen);
            ZoomImageView view = new ZoomImageView(this);
            view.setImageBitmap(image);
            view.setContentDescription(name);
            Button close = new Button(this);
            close.setText("閉じる");
            close.setOnClickListener(v -> full.dismiss());
            FrameLayout frame = new FrameLayout(this);
            frame.addView(view);
            int margin = (int) (16 * getResources().getDisplayMetrics().density);
            FrameLayout.LayoutParams corner = new FrameLayout.LayoutParams(
                    FrameLayout.LayoutParams.WRAP_CONTENT, FrameLayout.LayoutParams.WRAP_CONTENT, Gravity.TOP | Gravity.END);
            corner.setMargins(margin, margin, margin, margin);
            frame.addView(close, corner);
            full.setContentView(frame);
            full.show();
        });
    }

    /** What is on screen, for a screen reader: called by the native code after it changes. */
    public void describe(String labels, float[] places) {
        runOnUiThread(() -> nodes.show(labels.split("\u001f", -1), places, getResources().getDisplayMetrics().density));
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        open(intent);
    }

    @Override
    protected void onStop() {
        // Whatever the native code last said: nothing is looked at from here on.
        Notices.setViewing(this, null);
        // The system gives an app out of sight only silence: what was said until now is kept.
        voices.finish();
        super.onStop();
    }

    /** As much of a shared text as is taken. */
    private static final int SHARED_CHARS = 8000;

    /** The words another app shared, with its subject when they do not repeat it. */
    private static String shared(Intent intent) {
        CharSequence subject = intent.getCharSequenceExtra(Intent.EXTRA_SUBJECT);
        CharSequence body = intent.getCharSequenceExtra(Intent.EXTRA_TEXT);
        String heading = subject == null ? "" : subject.toString().trim();
        String words = body == null ? "" : body.toString().trim();
        String text = heading.isEmpty() || words.contains(heading) ? words
                : words.isEmpty() ? heading : heading + "\n" + words;
        if (text.length() <= SHARED_CHARS) {
            return text;
        }
        // Not between the two halves of one character.
        int end = Character.isHighSurrogate(text.charAt(SHARED_CHARS - 1)) ? SHARED_CHARS - 1 : SHARED_CHARS;
        return text.substring(0, end);
    }

    /** Passes on a tapped notification's conversation, or what another app shared, once. */
    private void open(Intent intent) {
        if (Intent.ACTION_SEND.equals(intent.getAction())) {
            String text = shared(intent);
            intent.setAction(Intent.ACTION_MAIN);
            if (!text.isEmpty()) {
                onShare(text);
            }
            return;
        }
        String session = intent.getStringExtra(CONVERSATION);
        if (session != null && !session.isEmpty()) {
            intent.removeExtra(CONVERSATION);
            onOpen(session);
        }
    }

    // Reception, as the native code asks for it (from any thread).

    /** 0: not wanted. 1: on. 2: wanted, but the system does not let notifications through. */
    public int reception() {
        if (!Notices.wanted(this)) {
            return 0;
        }
        return Notices.allowed(this) ? 1 : 2;
    }

    public void setReception(boolean on) {
        Notices.setWanted(this, on);
        runOnUiThread(() -> {
            if (!on) {
                stopService(new Intent(this, WatchService.class));
                Notices.forget(this);
            } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU
                    && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
                requestPermissions(new String[] {Manifest.permission.POST_NOTIFICATIONS}, 1);
            } else {
                startReception();
            }
        });
    }

    @Override
    public void onRequestPermissionsResult(int request, String[] permissions, int[] results) {
        super.onRequestPermissionsResult(request, permissions, results);
        if (request == ASK_MICROPHONE) {
            long id = recordOnceAllowed;
            recordOnceAllowed = 0;
            if (id == 0) {
                return;
            }
            if (results.length > 0 && results[0] == PackageManager.PERMISSION_GRANTED) {
                voices.record(id);
            } else {
                onVoice(Voices.FAILED, id, "マイクが許可されていません。Android のアプリの設定で許可できます", null);
            }
            return;
        }
        startReception();
    }

    private void startReception() {
        if (!Notices.wanted(this) || !Notices.allowed(this)) {
            return;
        }
        Notices.channels(this);
        try {
            startForegroundService(new Intent(this, WatchService.class));
        } catch (RuntimeException inTheBackground) {
            // Android 12 and later refuse out of sight; the next start in front does it.
        }
    }

    /** A sign-in stands: reception, if wanted, runs. */
    public void signedIn() {
        runOnUiThread(this::startReception);
    }

    public void signedOut() {
        stopService(new Intent(this, WatchService.class));
        Notices.forget(this);
    }

    public boolean preview() {
        return Notices.preview(this);
    }

    public void setPreview(boolean preview) {
        Notices.setPreview(this, preview);
    }

    public void testNotification() {
        Notices.channels(this);
        Notices.alert(this, Notices.TEST, "test", "", "");
    }

    public void notificationSettings() {
        runOnUiThread(() -> startActivity(new Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS)
                .putExtra(Settings.EXTRA_APP_PACKAGE, getPackageName())));
    }

    /** The conversation on screen ("" for none), which is not notified of. */
    public void viewing(String session) {
        Notices.setViewing(this, session);
    }

    /** A picture the document picker returned. `data` is null when it could not be read. Implemented in desktop/android/src/lib.rs. */
    /** How many pictures of this launch will follow. Zero is a cancel. */
    private static native void onImagePickExpected(long id, int count);

    private static native void onImagePicked(long id, String name, byte[] data);

    /** One of the events of {@link Voices}. Implemented in desktop/android/src/lib.rs. */
    static native void onVoice(int kind, long id, String text, byte[] sound);

    /** Implemented in desktop/android/src/lib.rs. */
    private static native void onOpen(String session);

    /** Implemented in desktop/android/src/lib.rs. */
    private static native void onShare(String text);

    /** Implemented in desktop/android/src/lib.rs. */
    private static native void onReading(boolean on);

    /** In pixels. Implemented in desktop/android/src/lib.rs. */
    private static native void onInsets(int left, int top, int right, int bottom);
}

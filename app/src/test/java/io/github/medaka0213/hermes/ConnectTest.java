package io.github.medaka0213.hermes;

import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Intent;
import android.os.Looper;
import android.view.View;
import android.widget.EditText;
import android.widget.TextView;
import java.util.concurrent.Future;
import java.util.concurrent.TimeUnit;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;
import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, qualifiers = "ja-rJP-w360dp-h760dp-port")
public class ConnectTest {
    private static final String ORIGIN = "https://home.example.org";
    private static final String BASIC = "{\"providers\":[{\"name\":\"basic\",\"display_name\":\"Password\",\"supports_password\":true}]}";

    private void check(MainActivity a, String providers) throws Exception {
        a.discovery = origin -> {
            assertEquals(ORIGIN, origin);
            return Webapp.classify(200, providers);
        };
        a.findViewById(R.id.connect).performClick();
        assertNull("A saved origin is not proof of password support", shadowOf(a).getNextStartedActivity());
        assertFalse(a.findViewById(R.id.connect).isEnabled());
        Future<?> request = ReflectionHelpers.getField(a, "request");
        request.get(5, TimeUnit.SECONDS); // The result is queued on the paused main looper.
    }

    @Test public void pasteIsExplicitAndDoesNotDisplayPrivateLinks() {
        try (var screen = Robolectric.buildActivity(MainActivity.class).setup()) {
            MainActivity a = screen.get();
            ClipboardManager clip = a.getSystemService(ClipboardManager.class);
            EditText url = a.findViewById(R.id.address);
            clip.setPrimaryClip(ClipData.newPlainText("link", "https://home.example.org/login?token=example"));
            a.findViewById(R.id.paste).performClick();
            assertEquals("", url.getText().toString());
            assertTrue(a.findViewById(R.id.feedback).isShown());
            clip.setPrimaryClip(ClipData.newPlainText("link", " Home.Example.org:9443/ "));
            a.findViewById(R.id.paste).performClick();
            assertEquals("https://home.example.org:9443", url.getText().toString());
            assertEquals(View.GONE, a.findViewById(R.id.feedback).getVisibility());
            assertNull(shadowOf(a).getNextStartedActivity());
        }
    }

    @Test public void fixingTheAddressClearsTheErrorAndPreservesTheOldServer() {
        try (var screen = Robolectric.buildActivity(MainActivity.class).setup()) {
            MainActivity a = screen.get();
            a.openWebapp("https://home.example.org");
            shadowOf(a).getNextStartedActivity();
            a.findViewById(R.id.change).performClick();
            EditText url = a.findViewById(R.id.address);
            url.setText("127.0.0.1:9120");
            a.findViewById(R.id.connect).performClick();
            assertEquals(a.getString(R.string.local), ((TextView)a.findViewById(R.id.feedback)).getText().toString());
            url.setText("new.example.org");
            assertFalse(a.findViewById(R.id.feedback).isShown());
            a.findViewById(R.id.change).performClick();
            assertEquals("https://home.example.org", ((TextView)a.findViewById(R.id.server)).getText().toString());
            assertNull(shadowOf(a).getNextStartedActivity());
        }
    }

    @Test public void firstRunExplainsAddressAndInvalidInputStaysOnScreen() {
        try (var screen = Robolectric.buildActivity(MainActivity.class).setup()) {
            MainActivity a = screen.get();
            EditText url = a.findViewById(R.id.address);
            assertEquals("", url.getText().toString());
            assertTrue(a.findViewById(R.id.help).performClick());
            assertTrue(a.findViewById(R.id.instructions).isShown());
            url.setText("http://localhost:9120");
            a.findViewById(R.id.connect).performClick();
            assertTrue(((TextView)a.findViewById(R.id.feedback)).getText().length() > 0);
            assertNull(shadowOf(a).getNextStartedActivity());
        }
    }

    @Test public void savedSsoOnlyServerDoesNotOfferPasswordSignIn() throws Exception {
        try (var screen = Robolectric.buildActivity(MainActivity.class)) {
            MainActivity a = screen.get();
            a.getSharedPreferences("webapp", 0).edit().putString("origin", ORIGIN).apply();
            screen.setup();
            check(a, "{\"providers\":[{\"name\":\"oidc\",\"display_name\":\"SSO\",\"supports_password\":false}]}");
            shadowOf(Looper.getMainLooper()).idle();
            assertNull(shadowOf(a).getNextStartedActivity());
            assertTrue(a.findViewById(R.id.feedback).isShown());
            assertEquals(a.getString(R.string.no_login), ((TextView)a.findViewById(R.id.feedback)).getText().toString());
            assertTrue(a.findViewById(R.id.connect).isEnabled());
            assertEquals(a.getString(R.string.retry), ((TextView)a.findViewById(R.id.connect)).getText().toString());
            assertEquals(ORIGIN, a.getSharedPreferences("webapp", 0).getString("origin", ""));
        }
    }

    @Test public void pausingCancelsASavedServerCheckBeforeTheResultIsShown() throws Exception {
        try (var screen = Robolectric.buildActivity(MainActivity.class)) {
            MainActivity a = screen.get();
            a.getSharedPreferences("webapp", 0).edit().putString("origin", ORIGIN).apply();
            screen.setup();
            check(a, BASIC);
            screen.pause().resume();
            shadowOf(Looper.getMainLooper()).idle();
            assertNull(shadowOf(a).getNextStartedActivity());
            assertTrue(a.findViewById(R.id.connect).isEnabled());
            assertEquals(a.getString(R.string.open), ((TextView)a.findViewById(R.id.connect)).getText().toString());
        }
    }

    @Test public void opensNativeChatAndCanChangeOrForgetTheServer() throws Exception {
        try (var screen = Robolectric.buildActivity(MainActivity.class).setup()) {
            MainActivity a = screen.get();
            ((EditText)a.findViewById(R.id.address)).setText("Home.Example.org");
            check(a, BASIC);
            shadowOf(Looper.getMainLooper()).idle();
            Intent screenIntent = shadowOf(a).getNextStartedActivity();
            assertNull(screenIntent.getAction());
            assertNull(screenIntent.getData());
            assertEquals("io.github.medaka0213.hermes.ChatActivity", screenIntent.getComponent().getClassName());
            assertEquals("https://home.example.org", screenIntent.getStringExtra("origin"));
            screen.recreate();
            a = screen.get();
            assertTrue(a.findViewById(R.id.change).isShown());
            check(a, BASIC);
            shadowOf(Looper.getMainLooper()).idle();
            Intent reopened = shadowOf(a).getNextStartedActivity();
            assertEquals(screenIntent.getComponent(), reopened.getComponent());
            assertEquals(ORIGIN, reopened.getStringExtra("origin"));
            a.findViewById(R.id.change).performClick();
            assertEquals("https://home.example.org", ((EditText)a.findViewById(R.id.address)).getText().toString());
            a.findViewById(R.id.forget).performClick();
            screen.recreate();
            assertEquals("", ((EditText)screen.get().findViewById(R.id.address)).getText().toString());
        }
    }

    @Test public void telemetryReflectsSetupAndSavedModes() {
        try (var screen = Robolectric.buildActivity(MainActivity.class).setup()) {
            MainActivity a = screen.get();
            assertEquals(a.getString(R.string.tel_setup), ((TextView)a.findViewById(R.id.tel_mode_val)).getText().toString());
            assertEquals(a.getString(R.string.mod_gateway), ((TextView)a.findViewById(R.id.mod_title)).getText().toString());
            a.openWebapp(ORIGIN);
            assertEquals(a.getString(R.string.tel_saved), ((TextView)a.findViewById(R.id.tel_mode_val)).getText().toString());
            assertEquals(a.getString(R.string.mod_saved), ((TextView)a.findViewById(R.id.mod_title)).getText().toString());
        }
    }
}

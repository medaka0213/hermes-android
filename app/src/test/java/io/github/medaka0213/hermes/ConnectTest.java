package io.github.medaka0213.hermes;

import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Intent;
import android.view.View;
import android.widget.EditText;
import android.widget.TextView;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, qualifiers = "ja-rJP-w360dp-h760dp-port")
public class ConnectTest {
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

    @Test public void opensOnlyTheCheckedWebappAndCanChangeOrForgetIt() {
        try (var screen = Robolectric.buildActivity(MainActivity.class).setup()) {
            MainActivity a = screen.get();
            a.openWebapp("https://home.example.org");
            Intent tab = shadowOf(a).getNextStartedActivity();
            assertEquals(Intent.ACTION_VIEW, tab.getAction());
            assertEquals("https://home.example.org", tab.getDataString());
            assertTrue(tab.hasExtra("android.support.customtabs.extra.SESSION"));
            screen.recreate();
            a = screen.get();
            assertTrue(a.findViewById(R.id.change).isShown());
            a.findViewById(R.id.connect).performClick();
            assertEquals("https://home.example.org", shadowOf(a).getNextStartedActivity().getDataString());
            a.findViewById(R.id.change).performClick();
            assertEquals("https://home.example.org", ((EditText)a.findViewById(R.id.address)).getText().toString());
            a.findViewById(R.id.forget).performClick();
            screen.recreate();
            assertEquals("", ((EditText)screen.get().findViewById(R.id.address)).getText().toString());
        }
    }
}

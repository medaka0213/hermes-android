package io.github.medaka0213.hermes;

import android.content.Intent;
import android.widget.EditText;
import android.widget.TextView;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.android.controller.ActivityController;
import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, qualifiers = "ja-rJP-w360dp-h760dp-port")
public class ChatTest {
    private static final String ORIGIN = "https://home.example.org";

    static ActivityController<ChatActivity> open(String origin) {
        var screen = Robolectric.buildActivity(ChatActivity.class, new Intent().putExtra("origin", origin));
        screen.get().getSharedPreferences("webapp", 0).edit().putString("origin", ORIGIN).apply();
        return screen.setup();
    }

    @Test public void refusesStaleTarget() {
        try (var screen = open("https://other.example.org")) { assertTrue(screen.get().isFinishing()); }
    }

    @Test public void nativeFormRequiresBothFieldsAndDoesNotRestoreSecrets() {
        try (var screen = open(ORIGIN)) {
            ChatActivity a = screen.get();
            assertEquals(ORIGIN, ((TextView)a.findViewById(R.id.host)).getText().toString());
            EditText field = a.findViewById(R.id.password);
            assertFalse(field.isSaveEnabled());
            field.setText("example");
            a.findViewById(R.id.signin).performClick();
            assertTrue(((TextView)a.findViewById(R.id.problem)).length() > 0);
            assertNull(shadowOf(a).getNextStartedActivity());
            screen.recreate();
            assertEquals(0, ((EditText)screen.get().findViewById(R.id.password)).length());
        }
    }
}

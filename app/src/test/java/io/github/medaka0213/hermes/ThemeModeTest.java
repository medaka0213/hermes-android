package io.github.medaka0213.hermes;

import android.content.Context;
import android.content.res.Configuration;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowAlertDialog;
import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, qualifiers = "ja-rJP-w360dp-h760dp-port")
public class ThemeModeTest {
    @Test public void wrapsContextWithOlympusDarkAndFieldInstrumentLight() {
        Context app = RuntimeEnvironment.getApplication();
        assertEquals(ThemeMode.SYSTEM, ThemeMode.get(app));

        ThemeMode.set(app, ThemeMode.DARK);
        Context darkCtx = ThemeMode.wrap(app);
        int darkUi = darkCtx.getResources().getConfiguration().uiMode & Configuration.UI_MODE_NIGHT_MASK;
        assertEquals(Configuration.UI_MODE_NIGHT_YES, darkUi);
        assertEquals(0xFF041414, darkCtx.getColor(R.color.chassis_bg));
        assertEquals(0xFFF5EDE0, darkCtx.getColor(R.color.ink_primary));

        ThemeMode.set(app, ThemeMode.LIGHT);
        Context lightCtx = ThemeMode.wrap(app);
        int lightUi = lightCtx.getResources().getConfiguration().uiMode & Configuration.UI_MODE_NIGHT_MASK;
        assertEquals(Configuration.UI_MODE_NIGHT_NO, lightUi);
        assertEquals(0xFFE6E8E4, lightCtx.getColor(R.color.chassis_bg));
        assertEquals(0xFF0E0F10, lightCtx.getColor(R.color.ink_primary));
    }

    @Test public void retainedScreenRecreatesAfterTheThemeChangesElsewhere() {
        try (var screen = Robolectric.buildActivity(MainActivity.class).setup()) {
            MainActivity first = screen.get();
            screen.pause().stop();
            ThemeMode.set(first, ThemeMode.DARK);
            screen.restart().start().resume();
            shadowOf(android.os.Looper.getMainLooper()).idle();
            assertNotSame(first, screen.get());
        }
    }

    @Test public void unsentDraftsSurviveARecreatedChatScreen() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            java.util.Map<String, String> drafts =
                    org.robolectric.util.ReflectionHelpers.getField(screen.get(), "sessionDrafts");
            drafts.put("A", "unsent");
            screen.recreate();
            drafts = org.robolectric.util.ReflectionHelpers.getField(screen.get(), "sessionDrafts");
            assertEquals("unsent", drafts.get("A"));
        }
    }

    @Test public void mainActivityThemePickerSavesSelectedMode() {
        try (var screen = Robolectric.buildActivity(MainActivity.class).setup()) {
            MainActivity a = screen.get();
            a.findViewById(R.id.theme_btn).performClick();
            var dlg = ShadowAlertDialog.getLatestAlertDialog();
            assertNotNull(dlg);
            assertTrue(dlg.isShowing());
            shadowOf(dlg).clickOnItem(2); // Olympus Dark
            assertEquals(ThemeMode.DARK, ThemeMode.get(a));
        }
    }
}

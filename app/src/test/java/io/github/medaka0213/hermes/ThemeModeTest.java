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

    @Test public void projectChoiceAndOpenAddressFormSurviveARecreation() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            org.robolectric.util.ReflectionHelpers.setField(screen.get(), "activeProjectId", "p1");
            screen.recreate();
            assertEquals("p1", org.robolectric.util.ReflectionHelpers.getField(screen.get(), "activeProjectId"));
        }
        RuntimeEnvironment.getApplication().getSharedPreferences("webapp", 0).edit()
                .putString("origin", "https://home.example.org").commit();
        try (var screen = Robolectric.buildActivity(MainActivity.class).setup()) {
            screen.get().findViewById(R.id.change).performClick();
            ((android.widget.EditText)screen.get().findViewById(R.id.address)).setText("https://new.example.org");
            screen.recreate();
            assertEquals(android.view.View.VISIBLE, screen.get().findViewById(R.id.form).getVisibility());
            assertEquals("https://new.example.org",
                    ((android.widget.EditText)screen.get().findViewById(R.id.address)).getText().toString());
        }
    }

    @Test @Config(qualifiers = "ja-rJP-w640dp-h360dp-land-xhdpi", fontScale = 1.5f)
    public void composerStaysOnScreenInLandscapeWithLargeText() throws Exception {
        assertTrue("the panel area scrolls on a short screen", assertComposerOnScreen());
    }

    @Test @Config(qualifiers = "ja-rJP-w360dp-h640dp-port-xhdpi", fontScale = 1.5f)
    public void composerStaysOnScreenOnANarrowPhoneWithLargeText() throws Exception {
        assertComposerOnScreen();
    }

    @Test @Config(qualifiers = "ja-rJP-w800dp-h360dp-land-xhdpi")
    public void conversationListKeepsItsHeightInLandscape() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            org.robolectric.util.ReflectionHelpers.callInstanceMethod(a, "showList");
            var metrics = a.getResources().getDisplayMetrics();
            layOut(a.findViewById(R.id.history), metrics.widthPixels, metrics.heightPixels);
            int shown = a.findViewById(R.id.history).getHeight();
            assertTrue("list height " + shown, shown >= 150 * metrics.density);
            assertEquals(android.widget.LinearLayout.HORIZONTAL,
                    ((android.widget.LinearLayout)a.findViewById(R.id.panes)).getOrientation());

            // Turned upright without a new activity, the controls go back above the conversations.
            RuntimeEnvironment.setQualifiers("w360dp-h800dp-port");
            a.onConfigurationChanged(a.getResources().getConfiguration());
            assertEquals(android.widget.LinearLayout.VERTICAL,
                    ((android.widget.LinearLayout)a.findViewById(R.id.panes)).getOrientation());
        }
    }

    private static android.view.View layOut(android.view.View inside, int width, int height) {
        var root = inside.getRootView();
        root.measure(android.view.View.MeasureSpec.makeMeasureSpec(width, android.view.View.MeasureSpec.EXACTLY),
                android.view.View.MeasureSpec.makeMeasureSpec(height, android.view.View.MeasureSpec.EXACTLY));
        root.layout(0, 0, width, height);
        return root;
    }

    /** An approval and running tools are the tallest things that share the screen with the composer. */
    private boolean assertComposerOnScreen() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            var approval = Gateway.fields("kind", "approval", "prompt_id", "P", "execution_generation", 1,
                    "description", "Deploy to the production server",
                    "command", "cd /srv/app\ngit fetch\nnpm ci\nnpm test\nnpm run build\nsystemctl restart app",
                    "choices", new org.json.JSONArray().put("once").put("deny").put("session"));
            var calls = new java.util.ArrayList<String>();
            Room room = new Room(a, (m, p, d) -> calls.add(m), () -> {}, Gateway.fields("session_id", "A", "subscription_id", "s",
                    "prompts", new org.json.JSONArray().put(approval), "running", true,
                    "info", Gateway.fields("cwd", "/srv/app"), "display_messages", new org.json.JSONArray()), "Chat");
            room.event(Gateway.fields("type", "tool.start", "session_id", "A", "seq", 1, "replay_epoch", "e",
                    "payload", Gateway.fields("tool_id", "t", "name", "terminal")));
            var metrics = a.getResources().getDisplayMetrics();
            layOut(a.findViewById(R.id.send), metrics.widthPixels, metrics.heightPixels);
            for (int id : new int[]{R.id.send, R.id.draft}) {
                android.view.View view = a.findViewById(id);
                int[] at = new int[2];
                view.getLocationInWindow(at);
                assertTrue("height of " + a.getResources().getResourceEntryName(id), view.getHeight() > 0);
                assertTrue("bottom of " + a.getResources().getResourceEntryName(id) + " " + (at[1] + view.getHeight())
                        + " > " + metrics.heightPixels, at[1] + view.getHeight() <= metrics.heightPixels);
            }
            // The request is brought into view from its top, not left below the running tools.
            shadowOf(android.os.Looper.getMainLooper()).idle();
            android.widget.ScrollView dock = a.findViewById(R.id.dock);
            var card = a.findViewById(R.id.approval_card);
            var seen = new android.graphics.Rect();
            assertTrue(card.getLocalVisibleRect(seen));
            assertEquals(0, seen.top);
            // A card scrolled past its top is not approved directly: the full request is shown first.
            dock.scrollTo(0, card.getTop() + card.getHeight());
            if (dock.getScrollY() > card.getTop()) {
                int sent = calls.size();
                a.findViewById(R.id.approval_once).performClick();
                assertEquals(sent, calls.size());
                assertTrue(ShadowAlertDialog.getLatestAlertDialog().isShowing());
                return true;
            }
            return false;
        }
    }

    @Test @Config(qualifiers = "ja-rJP-w360dp-h760dp-port-night", fontScale = 1.3f)
    public void trialScreenKeepsItsLightColoursOnADarkDevice() {
        var configuration = Robolectric.buildActivity(TrialActivity.class).get().getResources().getConfiguration();
        assertEquals(Configuration.UI_MODE_NIGHT_NO, configuration.uiMode & Configuration.UI_MODE_NIGHT_MASK);
        assertEquals(1.3f, configuration.fontScale, 0.01f);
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

package io.github.medaka0213.hermes;

import android.content.ClipboardManager;
import android.view.View;
import android.widget.LinearLayout;
import android.widget.ListView;
import android.widget.TextView;
import java.util.List;
import org.json.JSONArray;
import org.json.JSONObject;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import static io.github.medaka0213.hermes.Gateway.fields;
import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, qualifiers = "ja-rJP-w360dp-h760dp-port")
public class MarkdownTest {

    @Test public void parsesFencedCodeGfmTableAndGithubAlertBlocks() {
        String md = """
                ## Summary
                Here is **bold** and ~~old~~ text.

                ```java
                public static void main(String[] args) {
                    System.out.println("hi");
                }
                ```

                | Name | Count | Notes |
                | :--- | :---: | ---: |
                | Alpha | 12 | a \\| b |
                | Beta | 34 | done |

                > [!WARNING]
                > Check before deploy.
                """;
        List<MarkdownBlocks.Block> blocks = MarkdownBlocks.parse(md, false);
        assertEquals(4, blocks.size());
        assertTrue(blocks.get(0) instanceof MarkdownBlocks.Prose);
        assertTrue(blocks.get(1) instanceof MarkdownBlocks.Code);
        MarkdownBlocks.Code code = (MarkdownBlocks.Code) blocks.get(1);
        assertEquals("java", code.language());
        assertTrue(code.code().contains("System.out.println"));

        assertTrue(blocks.get(2) instanceof MarkdownBlocks.Table);
        MarkdownBlocks.Table table = (MarkdownBlocks.Table) blocks.get(2);
        assertEquals(List.of("Name", "Count", "Notes"), table.headers());
        assertEquals(List.of(MarkdownBlocks.Align.LEFT, MarkdownBlocks.Align.CENTER, MarkdownBlocks.Align.RIGHT),
                table.alignments());
        assertEquals(2, table.rows().size());
        assertEquals("a | b", table.rows().get(0).get(2));

        assertTrue(blocks.get(3) instanceof MarkdownBlocks.Callout);
        MarkdownBlocks.Callout callout = (MarkdownBlocks.Callout) blocks.get(3);
        assertEquals(MarkdownBlocks.AlertKind.WARNING, callout.kind());
        assertEquals("Check before deploy.", callout.body());
    }

    @Test public void streamingModeRendersUnclosedCodeFenceImmediately() {
        String partial = "Working:\n```python\ndef fib(n):\n    return n";
        List<MarkdownBlocks.Block> streaming = MarkdownBlocks.parse(partial, true);
        assertEquals(2, streaming.size());
        assertTrue(streaming.get(1) instanceof MarkdownBlocks.Code);
        assertEquals("python", ((MarkdownBlocks.Code) streaming.get(1)).language());
        assertTrue(((MarkdownBlocks.Code) streaming.get(1)).code().contains("def fib(n):"));

        List<MarkdownBlocks.Block> finalBlocks = MarkdownBlocks.parse(partial, false);
        assertEquals(1, finalBlocks.size());
        assertTrue(finalBlocks.get(0) instanceof MarkdownBlocks.Prose);
    }

    @Test public void rendersCodeCardCopyButtonTableAndCalloutInTranscript() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            String reply = "Intro\n\n```kotlin\nval x = 42\n```\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\n> [!TIP]\n> Fast path.";
            JSONObject snap = fields("session_id", "A", "subscription_id", "s1", "prompts", new JSONArray(),
                    "running", false, "display_messages", new JSONArray().put(fields("role", "assistant", "text", reply)));
            new Room(a, (m, p, d) -> {}, () -> {}, snap, "Chat");
            ListView list = a.findViewById(R.id.messages);
            View row = list.getAdapter().getView(0, null, list);
            LinearLayout blocks = row.findViewById(R.id.blocks);
            assertEquals(View.VISIBLE, blocks.getVisibility());
            assertEquals(4, blocks.getChildCount());

            View codeCard = blocks.findViewWithTag("code_card");
            assertNotNull(codeCard);
            View copyBtn = codeCard.findViewWithTag("copy_code");
            assertNotNull(copyBtn);
            copyBtn.performClick();
            ClipboardManager cm = a.getSystemService(ClipboardManager.class);
            assertEquals("val x = 42", cm.getPrimaryClip().getItemAt(0).getText().toString());

            assertNotNull(blocks.findViewWithTag("gfm_table"));
            assertNotNull(blocks.findViewWithTag("callout_card"));
        }
    }

    @Test public void validatesExternalLinksSafely() {
        assertTrue(MarkdownRenderer.isSafeExternalUrl("https://github.com/NousResearch/hermes-agent"));
        assertTrue(MarkdownRenderer.isSafeExternalUrl("http://example.org"));
        assertFalse(MarkdownRenderer.isSafeExternalUrl("javascript:alert(1)"));
        assertFalse(MarkdownRenderer.isSafeExternalUrl("file:///etc/passwd"));
        assertFalse(MarkdownRenderer.isSafeExternalUrl("content://secret"));
    }

    @Test public void indentedBackticksInsideCodeBlockDoNotCloseOuterFence() {
        String md = "```markdown\n    ```\n    nested\n    ```\n```";
        List<MarkdownBlocks.Block> blocks = MarkdownBlocks.parse(md, false);
        assertEquals(1, blocks.size());
        assertTrue(blocks.get(0) instanceof MarkdownBlocks.Code);
        assertTrue(((MarkdownBlocks.Code) blocks.get(0)).code().contains("nested"));
    }
}

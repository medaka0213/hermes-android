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

    @Test public void unclosedCodeFenceRemainsCodeBlockInBothStreamingAndFinalModes() {
        String partial = "Working:\n```md\n| a | b |\n|---|---|\n| 1 | 2 |";
        List<MarkdownBlocks.Block> streaming = MarkdownBlocks.parse(partial, true);
        assertEquals(2, streaming.size());
        assertTrue(streaming.get(1) instanceof MarkdownBlocks.Code);
        assertEquals("md", ((MarkdownBlocks.Code) streaming.get(1)).language());
        assertTrue(((MarkdownBlocks.Code) streaming.get(1)).code().contains("| a | b |"));

        List<MarkdownBlocks.Block> finalBlocks = MarkdownBlocks.parse(partial, false);
        assertEquals(2, finalBlocks.size());
        assertTrue(finalBlocks.get(1) instanceof MarkdownBlocks.Code);
        assertEquals(((MarkdownBlocks.Code) streaming.get(1)).code(), ((MarkdownBlocks.Code) finalBlocks.get(1)).code());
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

    @Test public void stripsOpeningFenceIndentationAndRendersStandaloneEmphasis() {
        String indented = "  ```python\n  def answer():\n      return 42\n  ```";
        List<MarkdownBlocks.Block> blocks = MarkdownBlocks.parse(indented, false);
        assertEquals(1, blocks.size());
        assertEquals("def answer():\n    return 42", ((MarkdownBlocks.Code) blocks.get(0)).code());
        assertTrue(MarkdownBlocks.looksLikeMarkdown("This is *important*."));
        assertTrue(MarkdownBlocks.looksLikeMarkdown("1) First item"));
        assertFalse(MarkdownBlocks.looksLikeMarkdown("    indented code"));
        assertFalse(MarkdownBlocks.looksLikeMarkdown(" More text."));
    }

    @Test public void preservesSelectionMovementAndHorizontalScrollOnRebind() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            MarkdownRenderer renderer = new MarkdownRenderer(a);
            TextView tv = new TextView(a);
            LinearLayout blocks = new LinearLayout(a);

            // Plain user message keeps ArrowKeyMovementMethod (selectable)
            renderer.bind(tv, blocks, "hello user", false, false);
            assertNotNull(tv.getMovementMethod());

            // Single-delimiter italic renders via Markwon (no raw asterisks)
            renderer.bind(tv, blocks, "This is *important*.", true, false);
            assertEquals("This is important.", tv.getText().toString());
            assertNotNull(tv.getMovementMethod());

            // Streaming rebind reuses unchanged & growing code card HorizontalScrollView without recreating it
            String first = "```java\nint x = 1;";
            renderer.bind(tv, blocks, first, true, true);
            android.widget.HorizontalScrollView hsv1 =
                    (android.widget.HorizontalScrollView)((LinearLayout)blocks.getChildAt(0)).getChildAt(1);
            renderer.bind(tv, blocks, first + "\nint y = 2;\n```\nmore prose", true, true);
            android.widget.HorizontalScrollView hsv2 =
                    (android.widget.HorizontalScrollView)((LinearLayout)blocks.getChildAt(0)).getChildAt(1);
            assertSame(hsv1, hsv2);
            // Copy button reflects the updated streamed code body
            blocks.getChildAt(0).findViewWithTag("copy_code").performClick();
            ClipboardManager cm = a.getSystemService(ClipboardManager.class);
            assertEquals("int x = 1;\nint y = 2;", cm.getPrimaryClip().getItemAt(0).getText().toString());

            // Table differing only in alignment rebuilds properly
            renderer.bind(tv, blocks, "| A | B |\n| :--- | :--- |\n| 1 | 2 |", true, false);
            View tableLeft = blocks.getChildAt(0);
            renderer.bind(tv, blocks, "| A | B |\n| ---: | ---: |\n| 1 | 2 |", true, false);
            assertNotSame(tableLeft, blocks.getChildAt(0));
        }
    }

    @Test public void tableStopsAtInterruptingHeadingAndListPreservesNestedFence() {
        String withHeading = "| A | B |\n|---|---|\n| 1 | 2 |\n# Next | steps | keep";
        List<MarkdownBlocks.Block> blocks = MarkdownBlocks.parse(withHeading, false);
        assertEquals(2, blocks.size());
        assertTrue(blocks.get(0) instanceof MarkdownBlocks.Table);
        assertEquals(1, ((MarkdownBlocks.Table) blocks.get(0)).rows().size());
        assertTrue(blocks.get(1) instanceof MarkdownBlocks.Prose);
        assertTrue(((MarkdownBlocks.Prose) blocks.get(1)).markdown().contains("# Next | steps | keep"));

        String withHtml = "| A |\n| - |\nvalue\n<div>\nafter\n</div>";
        List<MarkdownBlocks.Block> htmlBlocks = MarkdownBlocks.parse(withHtml, false);
        assertEquals(2, htmlBlocks.size());
        assertTrue(htmlBlocks.get(0) instanceof MarkdownBlocks.Table);
        assertEquals(1, ((MarkdownBlocks.Table) htmlBlocks.get(0)).rows().size());
        assertTrue(htmlBlocks.get(1) instanceof MarkdownBlocks.Prose);
        assertTrue(((MarkdownBlocks.Prose) htmlBlocks.get(1)).markdown().startsWith("<div>"));

        // Closing Type 1 tag (</script>) does not interrupt a table
        String closingType1 = "| A | B |\n| - | - |\n</script> | x\nok | y";
        List<MarkdownBlocks.Block> t1Blocks = MarkdownBlocks.parse(closingType1, false);
        assertEquals(1, t1Blocks.size());
        assertEquals(2, ((MarkdownBlocks.Table) t1Blocks.get(0)).rows().size());

        String listWithFence = "1. First step\n   ```sh\n   echo hi\n   ```\n1. Second step";
        List<MarkdownBlocks.Block> listBlocks = MarkdownBlocks.parse(listWithFence, false);
        assertEquals(1, listBlocks.size());
        assertTrue(listBlocks.get(0) instanceof MarkdownBlocks.Prose);

        // A continuation line between the marker and the fence keeps the fence in the item
        List<MarkdownBlocks.Block> continued = MarkdownBlocks.parse(
                "1. Step\n   explanation\n   ```sh\n   echo hi\n   ```\n1. Next", false);
        assertEquals(1, continued.size());
        assertTrue(continued.get(0) instanceof MarkdownBlocks.Prose);

        // A paragraph ends the list, so the indented fence after it is a top-level code block
        List<MarkdownBlocks.Block> afterList = MarkdownBlocks.parse("- item\n\nparagraph\n  ```\n  x\n  ```", false);
        assertEquals(2, afterList.size());
        assertEquals("x", ((MarkdownBlocks.Code) afterList.get(1)).code());

        // A shallower line ends the item and its unclosed fence; the next fence opens its own block
        List<MarkdownBlocks.Block> unclosed = MarkdownBlocks.parse("- a\n  ```\n  x\n\ndone\n```\ny\n```", false);
        assertEquals(2, unclosed.size());
        assertEquals("y", ((MarkdownBlocks.Code) unclosed.get(1)).code());
    }

    @Test public void blocksNestedInListItemsStayWithTheirList() {
        // A table inside an item is kept as source in that item, so the numbering survives
        List<MarkdownBlocks.Block> table = MarkdownBlocks.parse(
                "1. First step\n\n   | A | B |\n   |---|---|\n   | 1 | 2 |\n\n1. Second step", false);
        assertEquals(1, table.size());
        assertTrue(((MarkdownBlocks.Prose) table.get(0)).markdown().contains("   ```\n   | A | B |"));

        List<MarkdownBlocks.Block> callout = MarkdownBlocks.parse("- a\n\n  > [!NOTE]\n  > body\n\n- b", false);
        assertEquals(1, callout.size());
        assertTrue(callout.get(0) instanceof MarkdownBlocks.Prose);

        // "1. " items continue at column 3, so a fence at column 2 is outside and opens its own block
        List<MarkdownBlocks.Block> shallow = MarkdownBlocks.parse(
                "1. a\n   ```\n   x\n  ```\n| A |\n| - |\n| v |\n```", false);
        assertEquals(2, shallow.size());
        assertEquals("| A |\n| - |\n| v |", ((MarkdownBlocks.Code) shallow.get(1)).code());

        // Spaces after an empty marker do not move the item's continuation column
        assertEquals(1, MarkdownBlocks.parse("-  \n  ```sh\n  echo hi\n  ```\n- next", false).size());

        // A bullet item continues at column 2, so the same fence closes it there
        List<MarkdownBlocks.Block> bullet = MarkdownBlocks.parse("- a\n  ```\n  x\n  ```\n| A |\n| - |\n| v |", false);
        assertEquals(2, bullet.size());
        assertTrue(bullet.get(1) instanceof MarkdownBlocks.Table);
    }

    @Test public void tableCellsThatJoinToTheSameTextStillRebuild() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            MarkdownRenderer renderer = new MarkdownRenderer(a);
            TextView tv = new TextView(a);
            LinearLayout blocks = new LinearLayout(a);
            renderer.bind(tv, blocks, "| A | B |\n|---|---|\n| a, b | c |", true, false);
            View before = blocks.getChildAt(0);
            renderer.bind(tv, blocks, "| A | B |\n|---|---|\n| a | b, c |", true, false);
            assertNotSame(before, blocks.getChildAt(0));
            View rebuilt = blocks.getChildAt(0);
            renderer.bind(tv, blocks, "| A | B |\n|---|---|\n| a | b, c |\n\nmore", true, false);
            assertSame(rebuilt, blocks.getChildAt(0));
        }
    }

    @Test public void resolvesReferenceLinkAcrossStructuredBlocks() throws Exception {
        try (var screen = ChatTest.open("https://home.example.org")) {
            ChatActivity a = screen.get();
            MarkdownRenderer renderer = new MarkdownRenderer(a);
            TextView tv = new TextView(a);
            LinearLayout blocks = new LinearLayout(a);
            // Reference without space after colon, in callout, in table, and first-definition precedence
            String md = "> [!NOTE]\n> [d]:https://first.example.org\n\n| Ref |\n|---|\n| [docs][d] |\n\n[d]: https://second.example.org\n\nSee **[docs][d]**.";
            renderer.bind(tv, blocks, md, true, false);
            assertEquals(3, blocks.getChildCount());
            TextView proseView = (TextView) blocks.getChildAt(2);
            assertEquals("See docs.", proseView.getText().toString());
            android.text.Spanned spanned = (android.text.Spanned) proseView.getText();
            var spans = spanned.getSpans(0, spanned.length(), io.noties.markwon.core.spans.LinkSpan.class);
            assertEquals(1, spans.length);
            assertEquals("https://first.example.org", spans[0].getLink());

            // 4-space indented pipe table stays plain code prose, not a Table block
            List<MarkdownBlocks.Block> indentedTable = MarkdownBlocks.parse("    | a | b |\n    |---|---|\n    | 1 | 2 |", false);
            assertEquals(1, indentedTable.size());
            assertTrue(indentedTable.get(0) instanceof MarkdownBlocks.Prose);

            // Short-hyphen GFM delimiter (:-:, -:) and single-sided outer pipe 1-col table
            List<MarkdownBlocks.Block> shortDelim = MarkdownBlocks.parse("| A | B |\n| :-: | -: |\n| 1 | 2 |", false);
            assertEquals(1, shortDelim.size());
            assertTrue(shortDelim.get(0) instanceof MarkdownBlocks.Table);
            assertEquals(List.of(MarkdownBlocks.Align.CENTER, MarkdownBlocks.Align.RIGHT),
                    ((MarkdownBlocks.Table) shortDelim.get(0)).alignments());

            List<MarkdownBlocks.Block> oneSidePipe = MarkdownBlocks.parse("| Ref\n| -\n[docs][a\\*b]\n\n[a\\*b]: HTTPS://example.org/a\\>b", false);
            assertEquals(2, oneSidePipe.size());
            assertTrue(oneSidePipe.get(0) instanceof MarkdownBlocks.Table);
            assertEquals(1, ((MarkdownBlocks.Table) oneSidePipe.get(0)).rows().size());
            renderer.bind(tv, blocks, "| Ref\n| -\n[docs][a\\*b]\n\n[a\\*b]: HTTPS://example.org/a\\>b", true, false);
            android.widget.TableLayout tl = (android.widget.TableLayout) ((android.widget.HorizontalScrollView) blocks.getChildAt(0)).getChildAt(0);
            TextView cell = (TextView) ((android.widget.TableRow) tl.getChildAt(1)).getChildAt(0);
            assertEquals("docs", cell.getText().toString());
        }
    }
}

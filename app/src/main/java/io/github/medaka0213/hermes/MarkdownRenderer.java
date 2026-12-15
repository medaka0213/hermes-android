package io.github.medaka0213.hermes;

import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.graphics.Typeface;
import android.net.Uri;
import android.text.TextUtils;
import android.text.method.ArrowKeyMovementMethod;
import android.text.method.LinkMovementMethod;
import android.text.util.Linkify;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.Button;
import android.widget.HorizontalScrollView;
import android.widget.LinearLayout;
import android.widget.TableLayout;
import android.widget.TableRow;
import android.widget.TextView;
import android.widget.Toast;
import io.noties.markwon.AbstractMarkwonPlugin;
import io.noties.markwon.Markwon;
import io.noties.markwon.MarkwonConfiguration;
import io.noties.markwon.core.MarkwonTheme;
import io.noties.markwon.ext.strikethrough.StrikethroughPlugin;
import io.noties.markwon.ext.tasklist.TaskListPlugin;
import io.noties.markwon.linkify.LinkifyPlugin;
import java.util.List;
import java.util.Locale;

/** Renders GitHub-Flavored Markdown into native Field Instrument views with copyable code cards and scrollable tables. */
final class MarkdownRenderer {
    private final Context ctx;
    private final Markwon markwon;

    MarkdownRenderer(Context context) {
        this.ctx = context;
        float d = context.getResources().getDisplayMetrics().density;
        this.markwon = Markwon.builder(context)
                .usePlugin(StrikethroughPlugin.create())
                .usePlugin(TaskListPlugin.create(
                        context.getColor(R.color.led_green),
                        context.getColor(R.color.panel_border),
                        0xFFFFFFFF))
                .usePlugin(LinkifyPlugin.create(Linkify.WEB_URLS))
                .usePlugin(new AbstractMarkwonPlugin() {
                    @Override public void configureTheme(MarkwonTheme.Builder builder) {
                        builder.codeBackgroundColor(context.getColor(R.color.panel_header))
                                .codeTextColor(context.getColor(R.color.signal_vermilion_dark))
                                .codeTypeface(Typeface.MONOSPACE)
                                .blockQuoteColor(context.getColor(R.color.panel_border))
                                .blockQuoteWidth(Math.round(3 * d))
                                .headingBreakColor(context.getColor(R.color.grid_hairline))
                                .thematicBreakColor(context.getColor(R.color.grid_hairline))
                                .linkColor(context.getColor(R.color.signal_vermilion));
                    }

                    @Override public void configureConfiguration(MarkwonConfiguration.Builder builder) {
                        builder.linkResolver((view, link) -> openSafeLink(view.getContext(), link));
                    }
                })
                .build();
    }

    static boolean isSafeExternalUrl(String link) {
        if (link == null) return false;
        String lower = link.trim().toLowerCase(Locale.ROOT);
        return lower.startsWith("https://") || lower.startsWith("http://");
    }

    private static void openSafeLink(Context context, String link) {
        if (!isSafeExternalUrl(link)) {
            Toast.makeText(context, R.string.link_open_failed, Toast.LENGTH_SHORT).show();
            return;
        }
        try {
            Intent intent = new Intent(Intent.ACTION_VIEW, Uri.parse(link.trim()));
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            context.startActivity(intent);
        } catch (RuntimeException ignored) {
            Toast.makeText(context, R.string.link_open_failed, Toast.LENGTH_SHORT).show();
        }
    }

    void bind(TextView contentView, LinearLayout blocksContainer, String raw, boolean renderMarkdown, boolean streaming) {
        if (!renderMarkdown || raw == null || raw.isEmpty()) {
            if (blocksContainer != null) {
                blocksContainer.removeAllViews();
                blocksContainer.setTag(null);
                blocksContainer.setVisibility(View.GONE);
            }
            contentView.setVisibility(View.VISIBLE);
            String plainKey = "PLAIN:" + (raw == null ? "" : raw);
            if (plainKey.equals(contentView.getTag(R.id.content))) return;
            contentView.setTag(R.id.content, plainKey);
            contentView.setMovementMethod(ArrowKeyMovementMethod.getInstance());
            contentView.setText(raw == null ? "" : raw);
            return;
        }
        String bindKey = (streaming ? "1:" : "0:") + raw;
        if (blocksContainer != null && blocksContainer.getVisibility() == View.VISIBLE
                && bindKey.equals(blocksContainer.getTag())) {
            // Identical content already rendered; keep views and horizontal scroll offsets intact.
            contentView.setVisibility(View.GONE);
            return;
        }
        List<MarkdownBlocks.Block> blocks = MarkdownBlocks.parse(raw, streaming);
        if (blocks.isEmpty()) {
            if (blocksContainer != null) {
                blocksContainer.removeAllViews();
                blocksContainer.setTag(null);
                blocksContainer.setVisibility(View.GONE);
            }
            contentView.setVisibility(View.VISIBLE);
            contentView.setTag(R.id.content, null);
            contentView.setMovementMethod(ArrowKeyMovementMethod.getInstance());
            contentView.setText(raw);
            return;
        }
        if (blocksContainer == null || !MarkdownBlocks.hasStructuredBlocks(blocks)) {
            if (blocksContainer != null) {
                blocksContainer.removeAllViews();
                blocksContainer.setTag(null);
                blocksContainer.setVisibility(View.GONE);
            }
            contentView.setVisibility(View.VISIBLE);
            if (bindKey.equals(contentView.getTag(R.id.content))) return;
            contentView.setTag(R.id.content, bindKey);
            if (!MarkdownBlocks.looksLikeMarkdown(raw)) {
                // Plain text (including leading-indented text and streaming deltas) stays verbatim.
                contentView.setMovementMethod(ArrowKeyMovementMethod.getInstance());
                contentView.setText(raw);
            } else {
                markwon.setMarkdown(contentView, raw);
                updateLinkMovement(contentView);
            }
            return;
        }
        blocksContainer.setTag(bindKey);
        contentView.setVisibility(View.GONE);
        contentView.setTag(R.id.content, null);
        contentView.setText(raw);
        blocksContainer.setVisibility(View.VISIBLE);
        String refDefs = MarkdownBlocks.collectRefDefs(blocks);
        float d = ctx.getResources().getDisplayMetrics().density;
        int gap = Math.round(8 * d);
        while (blocksContainer.getChildCount() > blocks.size()) {
            blocksContainer.removeViewAt(blocksContainer.getChildCount() - 1);
        }
        for (int i = 0; i < blocks.size(); i++) {
            MarkdownBlocks.Block block = blocks.get(i);
            BlockKey key = blockKey(block, refDefs);
            View existing = i < blocksContainer.getChildCount() ? blocksContainer.getChildAt(i) : null;
            if (existing != null && key.equals(existing.getTag(R.id.blocks))) {
                continue; // Unchanged block: preserve view & horizontal scroll offset.
            }
            if (existing != null && block instanceof MarkdownBlocks.Code c && "code_card".equals(existing.getTag())) {
                TextView codeView = existing.findViewWithTag("code_body");
                TextView langView = existing.findViewWithTag("code_lang");
                if (codeView != null) {
                    codeView.setText(SyntaxHighlighter.highlight(c.code(), c.language()));
                    if (langView != null) {
                        langView.setText(c.language() == null || c.language().isEmpty()
                                ? ctx.getString(R.string.code_plain)
                                : c.language().toUpperCase(Locale.ROOT));
                    }
                    existing.setTag(R.id.blocks, key);
                    continue; // Streaming code block updated in place without resetting HorizontalScrollView.
                }
            }
            View child;
            if (block instanceof MarkdownBlocks.Prose p) {
                child = buildProseView(p.markdown(), refDefs);
            } else if (block instanceof MarkdownBlocks.Code c) {
                child = buildCodeCard(c.language(), c.code());
            } else if (block instanceof MarkdownBlocks.Table t) {
                child = buildTableView(t, refDefs);
            } else {
                MarkdownBlocks.Callout c = (MarkdownBlocks.Callout) block;
                child = buildCalloutView(c, refDefs);
            }
            child.setTag(R.id.blocks, key);
            LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
            if (i > 0) lp.topMargin = gap;
            if (existing != null) {
                int prevScroll = captureScrollX(existing);
                blocksContainer.removeViewAt(i);
                blocksContainer.addView(child, i, lp);
                if (prevScroll > 0) restoreScrollPosition(child, prevScroll);
            } else {
                blocksContainer.addView(child, lp);
            }
        }
    }

    private static String withRefDefs(String md, String refDefs) {
        if (refDefs == null || refDefs.isEmpty()) return md;
        // Prepend document-wide definitions so first-definition-wins precedence holds everywhere.
        return refDefs + "\n\n" + md;
    }

    /** Compared structurally, so cell and field boundaries can't collide the way joined strings do. */
    private record BlockKey(MarkdownBlocks.Block block, String refDefs) {}

    private static BlockKey blockKey(MarkdownBlocks.Block block, String refDefs) {
        // Code is shown verbatim, so reference definitions never change its view.
        return new BlockKey(block, block instanceof MarkdownBlocks.Code ? "" : refDefs);
    }

    private static int captureScrollX(View blockView) {
        HorizontalScrollView hsv = findHorizontalScroll(blockView);
        return hsv == null ? 0 : hsv.getScrollX();
    }

    private static void restoreScrollPosition(View blockView, int scrollX) {
        HorizontalScrollView hsv = findHorizontalScroll(blockView);
        if (hsv != null) {
            hsv.post(() -> hsv.scrollTo(scrollX, 0));
        }
    }

    private static HorizontalScrollView findHorizontalScroll(View root) {
        if (root instanceof HorizontalScrollView hsv) return hsv;
        if (root instanceof ViewGroup vg) {
            for (int i = 0; i < vg.getChildCount(); i++) {
                HorizontalScrollView found = findHorizontalScroll(vg.getChildAt(i));
                if (found != null) return found;
            }
        }
        return null;
    }

    private TextView buildProseView(String md, String refDefs) {
        TextView tv = new TextView(ctx);
        tv.setTextColor(ctx.getColor(R.color.ink_primary));
        tv.setTextSize(15);
        tv.setLineSpacing(Math.round(3 * ctx.getResources().getDisplayMetrics().density), 1.0f);
        tv.setTextIsSelectable(true);
        boolean hasRefs = refDefs != null && !refDefs.isEmpty();
        if (!hasRefs && !MarkdownBlocks.looksLikeMarkdown(md)) {
            tv.setMovementMethod(ArrowKeyMovementMethod.getInstance());
            tv.setText(md);
        } else {
            setTrimmedMarkdown(tv, withRefDefs(md, refDefs));
            updateLinkMovement(tv);
        }
        return tv;
    }

    private void setTrimmedMarkdown(TextView tv, String md) {
        android.text.Spanned rendered = markwon.toMarkdown(md);
        int start = 0;
        int end = rendered.length();
        while (start < end && rendered.charAt(start) == '\n') start++;
        while (end > start && rendered.charAt(end - 1) == '\n') end--;
        CharSequence clean = (start == 0 && end == rendered.length()) ? rendered : rendered.subSequence(start, end);
        markwon.setParsedMarkdown(tv, clean instanceof android.text.Spanned sp
                ? sp : new android.text.SpannableString(clean));
    }

    private static void updateLinkMovement(TextView tv) {
        CharSequence cs = tv.getText();
        boolean hasLinks = cs instanceof android.text.Spanned sp
                && sp.getSpans(0, sp.length(), android.text.style.ClickableSpan.class).length > 0;
        tv.setMovementMethod(hasLinks ? LinkMovementMethod.getInstance() : ArrowKeyMovementMethod.getInstance());
    }

    private View buildCodeCard(String language, String code) {
        float d = ctx.getResources().getDisplayMetrics().density;
        LinearLayout card = new LinearLayout(ctx);
        card.setOrientation(LinearLayout.VERTICAL);
        card.setBackgroundResource(R.drawable.terminal_box);
        card.setTag("code_card");

        LinearLayout header = new LinearLayout(ctx);
        header.setOrientation(LinearLayout.HORIZONTAL);
        header.setGravity(Gravity.CENTER_VERTICAL);
        header.setBackgroundColor(0xFF1E2124);
        header.setPadding(Math.round(10 * d), Math.round(4 * d), Math.round(6 * d), Math.round(4 * d));

        TextView langView = new TextView(ctx);
        langView.setTag("code_lang");
        langView.setTypeface(Typeface.MONOSPACE, Typeface.BOLD);
        langView.setTextSize(11);
        langView.setTextColor(ctx.getColor(R.color.bezel_muted));
        langView.setText(language == null || language.isEmpty()
                ? ctx.getString(R.string.code_plain)
                : language.toUpperCase(Locale.ROOT));
        LinearLayout.LayoutParams langLp = new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f);
        header.addView(langView, langLp);

        Button copyBtn = new Button(ctx, null, android.R.attr.borderlessButtonStyle);
        copyBtn.setTag("copy_code");
        copyBtn.setAllCaps(false);
        copyBtn.setTypeface(Typeface.MONOSPACE, Typeface.BOLD);
        copyBtn.setTextSize(11);
        copyBtn.setTextColor(ctx.getColor(R.color.bezel_ink));
        copyBtn.setMinHeight(Math.round(36 * d));
        copyBtn.setMinimumHeight(Math.round(36 * d));
        copyBtn.setPadding(Math.round(10 * d), 0, Math.round(10 * d), 0);
        copyBtn.setText(R.string.copy_code);
        header.addView(copyBtn);
        card.addView(header);

        HorizontalScrollView scroll = new HorizontalScrollView(ctx);
        scroll.setHorizontalScrollBarEnabled(true);
        TextView codeView = new TextView(ctx);
        codeView.setTag("code_body");
        codeView.setTypeface(Typeface.MONOSPACE);
        codeView.setTextSize(12.5f);
        codeView.setTextColor(ctx.getColor(R.color.terminal_ink));
        codeView.setLineSpacing(Math.round(2 * d), 1.0f);
        codeView.setPadding(Math.round(10 * d), Math.round(8 * d), Math.round(10 * d), Math.round(10 * d));
        codeView.setTextIsSelectable(true);
        codeView.setHorizontallyScrolling(true);
        codeView.setText(SyntaxHighlighter.highlight(code, language));
        copyBtn.setOnClickListener(v -> {
            ClipboardManager cm = ctx.getSystemService(ClipboardManager.class);
            if (cm != null) {
                cm.setPrimaryClip(ClipData.newPlainText("code", codeView.getText().toString()));
                copyBtn.setText(R.string.copied);
                Toast.makeText(ctx, R.string.copied, Toast.LENGTH_SHORT).show();
                copyBtn.postDelayed(() -> copyBtn.setText(R.string.copy_code), 1500);
            }
        });
        scroll.addView(codeView);
        card.addView(scroll);
        return card;
    }

    private View buildTableView(MarkdownBlocks.Table table, String refDefs) {
        float d = ctx.getResources().getDisplayMetrics().density;
        HorizontalScrollView scroll = new HorizontalScrollView(ctx);
        scroll.setTag("gfm_table");
        scroll.setHorizontalScrollBarEnabled(true);
        scroll.setBackgroundResource(R.drawable.msg_card);
        // A narrow table still spans its card, so the header and row shading reach both edges.
        scroll.setFillViewport(true);

        TableLayout layout = new TableLayout(ctx);
        layout.setStretchAllColumns(true);
        layout.setPadding(Math.round(1 * d), Math.round(1 * d), Math.round(1 * d), Math.round(1 * d));

        TableRow headRow = new TableRow(ctx);
        headRow.setBackgroundColor(ctx.getColor(R.color.panel_header));
        for (int c = 0; c < table.headers().size(); c++) {
            TextView cell = makeTableCell(table.headers().get(c), table.alignments().get(c), true, d, refDefs);
            headRow.addView(cell);
        }
        layout.addView(headRow);

        for (int r = 0; r < table.rows().size(); r++) {
            List<String> rowData = table.rows().get(r);
            TableRow row = new TableRow(ctx);
            row.setBackgroundColor(ctx.getColor(r % 2 == 0 ? R.color.surface_elevated : R.color.panel_bg));
            for (int c = 0; c < rowData.size(); c++) {
                MarkdownBlocks.Align align = c < table.alignments().size() ? table.alignments().get(c) : MarkdownBlocks.Align.LEFT;
                row.addView(makeTableCell(rowData.get(c), align, false, d, refDefs));
            }
            layout.addView(row);
        }
        scroll.addView(layout);
        return scroll;
    }

    private TextView makeTableCell(String text, MarkdownBlocks.Align align, boolean header, float d, String refDefs) {
        TextView cell = new TextView(ctx);
        int padH = Math.round(10 * d);
        int padV = Math.round(6 * d);
        cell.setPadding(padH, padV, padH, padV);
        cell.setTextSize(header ? 12.5f : 13f);
        cell.setTextColor(ctx.getColor(R.color.ink_primary));
        if (header) cell.setTypeface(Typeface.DEFAULT_BOLD);
        cell.setGravity(switch (align) {
            case CENTER -> Gravity.CENTER_HORIZONTAL;
            case RIGHT -> Gravity.END;
            default -> Gravity.START;
        });
        cell.setMaxWidth(Math.round(260 * d));
        cell.setEllipsize(TextUtils.TruncateAt.END);
        cell.setTextIsSelectable(true);
        boolean hasRefs = refDefs != null && !refDefs.isEmpty();
        if (hasRefs || MarkdownBlocks.looksLikeMarkdown(text)) {
            setTrimmedMarkdown(cell, withRefDefs(text, refDefs));
            updateLinkMovement(cell);
        } else {
            cell.setText(text);
        }
        return cell;
    }

    private View buildCalloutView(MarkdownBlocks.Callout callout, String refDefs) {
        float d = ctx.getResources().getDisplayMetrics().density;
        LinearLayout outer = new LinearLayout(ctx);
        outer.setOrientation(LinearLayout.HORIZONTAL);
        outer.setTag("callout_card");
        boolean warn = callout.kind() == MarkdownBlocks.AlertKind.WARNING
                || callout.kind() == MarkdownBlocks.AlertKind.CAUTION;
        boolean tip = callout.kind() == MarkdownBlocks.AlertKind.TIP;
        int accent = warn ? ctx.getColor(R.color.signal_vermilion)
                : tip ? ctx.getColor(R.color.led_green)
                : ctx.getColor(R.color.ink_primary);
        int bg = warn ? ctx.getColor(R.color.signal_vermilion_tint)
                : tip ? ctx.getColor(R.color.led_green_tint)
                : ctx.getColor(R.color.panel_header);
        outer.setBackgroundColor(bg);

        View bar = new View(ctx);
        bar.setBackgroundColor(accent);
        outer.addView(bar, new LinearLayout.LayoutParams(Math.round(3 * d), ViewGroup.LayoutParams.MATCH_PARENT));

        LinearLayout inner = new LinearLayout(ctx);
        inner.setOrientation(LinearLayout.VERTICAL);
        inner.setPadding(Math.round(10 * d), Math.round(8 * d), Math.round(10 * d), Math.round(8 * d));

        TextView tag = new TextView(ctx);
        tag.setTypeface(Typeface.MONOSPACE, Typeface.BOLD);
        tag.setTextSize(11);
        tag.setTextColor(accent);
        tag.setText(callout.kind().name());
        inner.addView(tag);

        if (!callout.body().isEmpty()) {
            TextView body = buildProseView(callout.body(), refDefs);
            body.setTextSize(14);
            LinearLayout.LayoutParams bp = new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
            bp.topMargin = Math.round(4 * d);
            inner.addView(body, bp);
        }
        outer.addView(inner, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
        return outer;
    }
}

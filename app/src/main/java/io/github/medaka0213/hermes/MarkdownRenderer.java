package io.github.medaka0213.hermes;

import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.graphics.Typeface;
import android.net.Uri;
import android.text.TextUtils;
import android.text.method.LinkMovementMethod;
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
                .usePlugin(LinkifyPlugin.create())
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
        if (blocksContainer != null) blocksContainer.removeAllViews();
        if (!renderMarkdown || raw == null || raw.isEmpty()) {
            if (blocksContainer != null) blocksContainer.setVisibility(View.GONE);
            contentView.setVisibility(View.VISIBLE);
            contentView.setMovementMethod(null);
            contentView.setText(raw == null ? "" : raw);
            return;
        }
        List<MarkdownBlocks.Block> blocks = MarkdownBlocks.parse(raw, streaming);
        if (blocks.isEmpty()) {
            if (blocksContainer != null) blocksContainer.setVisibility(View.GONE);
            contentView.setVisibility(View.VISIBLE);
            contentView.setMovementMethod(null);
            contentView.setText(raw);
            return;
        }
        if (blocksContainer == null || !MarkdownBlocks.hasStructuredBlocks(blocks)) {
            if (blocksContainer != null) blocksContainer.setVisibility(View.GONE);
            contentView.setVisibility(View.VISIBLE);
            if (!MarkdownBlocks.looksLikeMarkdown(raw)) {
                // Plain text (including leading-indented text) stays verbatim without CommonMark indent stripping.
                contentView.setMovementMethod(null);
                contentView.setText(raw);
            } else {
                markwon.setMarkdown(contentView, raw);
                updateLinkMovement(contentView);
            }
            return;
        }
        contentView.setVisibility(View.GONE);
        contentView.setText(raw);
        blocksContainer.setVisibility(View.VISIBLE);
        float d = ctx.getResources().getDisplayMetrics().density;
        int gap = Math.round(8 * d);
        for (int i = 0; i < blocks.size(); i++) {
            MarkdownBlocks.Block block = blocks.get(i);
            View child;
            if (block instanceof MarkdownBlocks.Prose p) {
                child = buildProseView(p.markdown());
            } else if (block instanceof MarkdownBlocks.Code c) {
                child = buildCodeCard(c.language(), c.code());
            } else if (block instanceof MarkdownBlocks.Table t) {
                child = buildTableView(t);
            } else {
                MarkdownBlocks.Callout c = (MarkdownBlocks.Callout) block;
                child = buildCalloutView(c);
            }
            LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
            if (i > 0) lp.topMargin = gap;
            blocksContainer.addView(child, lp);
        }
    }

    private TextView buildProseView(String md) {
        TextView tv = new TextView(ctx);
        tv.setTextColor(ctx.getColor(R.color.ink_primary));
        tv.setTextSize(15);
        tv.setLineSpacing(Math.round(3 * ctx.getResources().getDisplayMetrics().density), 1.0f);
        tv.setTextIsSelectable(true);
        if (!MarkdownBlocks.looksLikeMarkdown(md)) {
            tv.setText(md);
        } else {
            markwon.setMarkdown(tv, md);
            updateLinkMovement(tv);
        }
        return tv;
    }

    private static void updateLinkMovement(TextView tv) {
        CharSequence cs = tv.getText();
        boolean hasLinks = cs instanceof android.text.Spanned sp
                && sp.getSpans(0, sp.length(), android.text.style.ClickableSpan.class).length > 0;
        if (hasLinks) tv.setMovementMethod(LinkMovementMethod.getInstance());
        else tv.setMovementMethod(null);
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
        copyBtn.setOnClickListener(v -> {
            ClipboardManager cm = ctx.getSystemService(ClipboardManager.class);
            if (cm != null) {
                cm.setPrimaryClip(ClipData.newPlainText("code", code));
                copyBtn.setText(R.string.copied);
                Toast.makeText(ctx, R.string.copied, Toast.LENGTH_SHORT).show();
                copyBtn.postDelayed(() -> copyBtn.setText(R.string.copy_code), 1500);
            }
        });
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
        scroll.addView(codeView);
        card.addView(scroll);
        return card;
    }

    private View buildTableView(MarkdownBlocks.Table table) {
        float d = ctx.getResources().getDisplayMetrics().density;
        HorizontalScrollView scroll = new HorizontalScrollView(ctx);
        scroll.setTag("gfm_table");
        scroll.setHorizontalScrollBarEnabled(true);
        scroll.setBackgroundResource(R.drawable.msg_card);

        TableLayout layout = new TableLayout(ctx);
        layout.setPadding(Math.round(1 * d), Math.round(1 * d), Math.round(1 * d), Math.round(1 * d));

        TableRow headRow = new TableRow(ctx);
        headRow.setBackgroundColor(ctx.getColor(R.color.panel_header));
        for (int c = 0; c < table.headers().size(); c++) {
            TextView cell = makeTableCell(table.headers().get(c), table.alignments().get(c), true, d);
            headRow.addView(cell);
        }
        layout.addView(headRow);

        for (int r = 0; r < table.rows().size(); r++) {
            List<String> rowData = table.rows().get(r);
            TableRow row = new TableRow(ctx);
            row.setBackgroundColor(r % 2 == 0 ? 0xFFFFFFFF : ctx.getColor(R.color.panel_bg));
            for (int c = 0; c < rowData.size(); c++) {
                MarkdownBlocks.Align align = c < table.alignments().size() ? table.alignments().get(c) : MarkdownBlocks.Align.LEFT;
                row.addView(makeTableCell(rowData.get(c), align, false, d));
            }
            layout.addView(row);
        }
        scroll.addView(layout);
        return scroll;
    }

    private TextView makeTableCell(String text, MarkdownBlocks.Align align, boolean header, float d) {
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
        if (MarkdownBlocks.looksLikeMarkdown(text)) {
            markwon.setMarkdown(cell, text);
        } else {
            cell.setText(text);
        }
        return cell;
    }

    private View buildCalloutView(MarkdownBlocks.Callout callout) {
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
            TextView body = buildProseView(callout.body());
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

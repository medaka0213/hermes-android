package io.github.medaka0213.hermes;

import android.text.Spannable;
import android.text.SpannableStringBuilder;
import android.text.style.ForegroundColorSpan;
import java.util.Locale;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/** Lightweight syntax colorizer for dark terminal code cards without heavy native parsers. */
final class SyntaxHighlighter {
    private static final int COLOR_KEYWORD = 0xFFFF8B66;   // Warm signal coral
    private static final int COLOR_STRING = 0xFF7CE0A3;    // Instrument emerald
    private static final int COLOR_COMMENT = 0xFF838A83;   // Muted slate
    private static final int COLOR_NUMBER = 0xFF82C8FF;    // Cool cyan
    private static final int COLOR_ANNOTATION = 0xFFFFD17A;// Amber
    private static final int COLOR_DIFF_ADD = 0xFF7CE0A3;
    private static final int COLOR_DIFF_DEL = 0xFFFF7B6B;
    private static final int COLOR_DIFF_HUNK = 0xFF82C8FF;

    private static final Pattern TOKEN = Pattern.compile(
            "(?<comment>//[^\\n]*|/\\*[\\s\\S]*?\\*/|(?m)^\\s*#[^\\n]*)"
            + "|(?<string>\"(?:\\\\.|[^\"\\\\\\n])*\"|'(?:\\\\.|[^'\\\\\\n])*'|`(?:\\\\.|[^`\\\\])*`)"
            + "|(?<annotation>@[A-Za-z_][A-Za-z0-9_]*)"
            + "|(?<keyword>\\b(?:abstract|as|async|await|boolean|break|case|catch|class|const|continue|def|default|defer|do|elif|else|enum|export|extends|false|final|finally|fn|for|from|fun|function|go|if|implements|import|in|interface|is|let|match|mut|new|nil|None|not|null|or|package|private|protected|pub|public|raise|record|return|sealed|SELECT|FROM|WHERE|JOIN|INSERT|UPDATE|DELETE|CREATE|TABLE|static|struct|super|switch|this|throw|throws|trait|true|True|False|try|type|typeof|val|var|void|while|with|yield)\\b)"
            + "|(?<number>\\b(?:0x[0-9a-fA-F_]+|\\d+(?:\\.\\d+)?)\\b)"
    );

    static CharSequence highlight(String code, String language) {
        if (code == null || code.isEmpty()) return "";
        String lang = language == null ? "" : language.trim().toLowerCase(Locale.ROOT);
        SpannableStringBuilder sb = new SpannableStringBuilder(code);
        if ("diff".equals(lang) || "patch".equals(lang)) {
            highlightDiff(sb, code);
            return sb;
        }
        if (code.length() > 32000) return sb;
        Matcher m = TOKEN.matcher(code);
        while (m.find()) {
            int color = 0;
            if (m.group("comment") != null) color = COLOR_COMMENT;
            else if (m.group("string") != null) color = COLOR_STRING;
            else if (m.group("annotation") != null) color = COLOR_ANNOTATION;
            else if (m.group("keyword") != null) color = COLOR_KEYWORD;
            else if (m.group("number") != null) color = COLOR_NUMBER;
            if (color != 0) {
                sb.setSpan(new ForegroundColorSpan(color), m.start(), m.end(), Spannable.SPAN_EXCLUSIVE_EXCLUSIVE);
            }
        }
        return sb;
    }

    private static void highlightDiff(SpannableStringBuilder sb, String code) {
        int start = 0;
        int len = code.length();
        while (start < len) {
            int end = code.indexOf('\n', start);
            if (end < 0) end = len;
            int color = 0;
            if (start < end) {
                char c = code.charAt(start);
                if (c == '+' && !code.startsWith("+++", start)) color = COLOR_DIFF_ADD;
                else if (c == '-' && !code.startsWith("---", start)) color = COLOR_DIFF_DEL;
                else if (code.startsWith("@@", start)) color = COLOR_DIFF_HUNK;
            }
            if (color != 0) {
                sb.setSpan(new ForegroundColorSpan(color), start, end, Spannable.SPAN_EXCLUSIVE_EXCLUSIVE);
            }
            start = end + 1;
        }
    }
}

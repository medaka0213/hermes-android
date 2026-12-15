package io.github.medaka0213.hermes;

import java.util.ArrayList;
import java.util.List;
import java.util.Locale;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/** Splits GFM Markdown into prose, fenced code, GFM table, and GitHub Alert callout blocks. */
final class MarkdownBlocks {
    enum Align { LEFT, CENTER, RIGHT }
    enum AlertKind { NOTE, TIP, IMPORTANT, WARNING, CAUTION }

    sealed interface Block permits Prose, Code, Table, Callout {}
    record Prose(String markdown) implements Block {}
    record Code(String language, String code) implements Block {}
    record Table(List<String> headers, List<Align> alignments, List<List<String>> rows) implements Block {}
    record Callout(AlertKind kind, String body) implements Block {}

    private static final Pattern FENCE_OPEN = Pattern.compile("^ {0,3}(`{3,}|~{3,})([^`\\r\\n]*)$");
    private static final Pattern ALERT_OPEN = Pattern.compile("^ {0,3}>\\s*\\[!(NOTE|TIP|IMPORTANT|WARNING|CAUTION)\\]\\s*$",
            Pattern.CASE_INSENSITIVE);
    private static final Pattern TABLE_DELIM = Pattern.compile("^ {0,3}\\|?(?:\\s*:?-+:?\\s*\\|)+\\s*:?-+:?\\s*\\|?\\s*$");
    private static final Pattern TABLE_SINGLE_COL_DELIM = Pattern.compile("^ {0,3}(?:\\|\\s*:?-+:?\\s*\\|?|\\s*:?-+:?\\s*\\|)\\s*$");
    private static final Pattern HTML_BLOCK_START = Pattern.compile(
            "^ {0,3}(?:<(?:pre|script|style|textarea)(?:[ \\t>]|$)|<!--|<\\?|<![A-Za-z]|<!\\[CDATA\\[|</?(?:address|article|aside|base|basefont|blockquote|body|caption|center|col|colgroup|dd|details|dialog|dir|div|dl|dt|fieldset|figcaption|figure|footer|form|frame|frameset|h1|h2|h3|h4|h5|h6|head|header|hr|html|iframe|legend|li|link|main|menu|menuitem|nav|noframes|ol|optgroup|option|p|param|search|section|summary|table|tbody|td|tfoot|th|thead|title|tr|track|ul)(?:[ \\t>]|/>|$))",
            Pattern.CASE_INSENSITIVE);
    private static final Pattern LIST_MARKER = Pattern.compile("^( *(?:[-*+]|\\d{1,9}[.)]))( +|$)");
    private static final org.commonmark.parser.Parser CM_PARSER = org.commonmark.parser.Parser.builder().build();

    static List<Block> parse(String raw, boolean streaming) {
        List<Block> out = new ArrayList<>();
        if (raw == null || raw.isEmpty()) return out;
        String[] lines = raw.replace("\r\n", "\n").replace('\r', '\n').split("\n", -1);
        StringBuilder prose = new StringBuilder();
        int i = 0;
        while (i < lines.length) {
            String line = lines[i];

            // Blocks nested in a list item stay in its prose, so the list keeps its structure and numbering.
            // 1. Fenced code block (``` or ~~~).
            Matcher fence = FENCE_OPEN.matcher(line);
            if (fence.matches()) {
                int fenceIndent = 0;
                while (fenceIndent < line.length() && line.charAt(fenceIndent) == ' ') fenceIndent++;
                String marker = fence.group(1);
                char ch = marker.charAt(0);
                int len = marker.length();
                String lang = fence.group(2).trim();
                int sp = lang.indexOf(' ');
                if (sp > 0) lang = lang.substring(0, sp);
                int column = listColumn(prose, line);
                if (column >= 0) {
                    int end = listFenceEnd(lines, i, ch, len, column);
                    for (int k = i; k <= end; k++) {
                        if (prose.length() > 0) prose.append('\n');
                        prose.append(lines[k]);
                    }
                    i = end + 1;
                    continue;
                }
                int closeIdx = -1;
                for (int j = i + 1; j < lines.length; j++) {
                    if (isFenceClose(lines[j], ch, len)) { closeIdx = j; break; }
                }
                flushProse(out, prose);
                int end = closeIdx >= 0 ? closeIdx : lines.length;
                StringBuilder code = new StringBuilder();
                for (int j = i + 1; j < end; j++) {
                    if (j > i + 1) code.append('\n');
                    code.append(stripIndent(lines[j], fenceIndent));
                }
                out.add(new Code(lang, code.toString()));
                i = closeIdx >= 0 ? closeIdx + 1 : lines.length;
                continue;
            }

            // 2. GitHub Alert callout (> [!NOTE], > [!WARNING], etc.)
            Matcher alert = ALERT_OPEN.matcher(line);
            if (alert.matches() && listColumn(prose, line) < 0) {
                flushProse(out, prose);
                AlertKind kind = AlertKind.valueOf(alert.group(1).toUpperCase(Locale.ROOT));
                StringBuilder body = new StringBuilder();
                i++;
                while (i < lines.length && lines[i].matches("^ {0,3}>.*$")) {
                    String stripped = lines[i].replaceFirst("^ {0,3}> ?", "");
                    if (body.length() > 0) body.append('\n');
                    body.append(stripped);
                    i++;
                }
                String calloutBody = body.toString().replaceAll("^(?:[ \\t]*\\n)+", "").replaceAll("(?:\\n[ \\t]*)+$", "");
                out.add(new Callout(kind, calloutBody));
                continue;
            }

            // 3. GFM Pipe Table (header row + delimiter row; ignore 4-space/tab indented code examples)
            if (i + 1 < lines.length && !isIndentedCodeLine(line) && line.contains("|") && isTableDelimiter(lines[i + 1])) {
                List<String> headers = splitTableRow(line);
                List<Align> aligns = parseAlignments(lines[i + 1]);
                if (!headers.isEmpty() && headers.size() == aligns.size()) {
                    int column = listColumn(prose, line);
                    int end = i + 2;
                    while (end < lines.length && !lines[end].trim().isEmpty() && !isTableInterrupt(lines[end])
                            && indentOf(lines[end]) >= column) end++;
                    if (column >= 0) {
                        appendNestedTable(prose, lines, i, end, column);
                        i = end;
                        continue;
                    }
                    flushProse(out, prose);
                    List<List<String>> rows = new ArrayList<>();
                    for (int j = i + 2; j < end; j++) {
                        List<String> cells = splitTableRow(lines[j]);
                        while (cells.size() < headers.size()) cells.add("");
                        if (cells.size() > headers.size()) cells = new ArrayList<>(cells.subList(0, headers.size()));
                        rows.add(cells);
                    }
                    out.add(new Table(headers, aligns, rows));
                    i = end;
                    continue;
                }
            }

            if (prose.length() > 0) prose.append('\n');
            prose.append(line);
            i++;
        }
        flushProse(out, prose);
        return out;
    }

    private static boolean isIndentedCodeLine(String line) {
        return line.startsWith("    ") || line.startsWith("\t");
    }

    static String collectRefDefs(List<Block> blocks) {
        java.util.LinkedHashMap<String, String> seen = new java.util.LinkedHashMap<>();
        for (Block b : blocks) {
            String src = null;
            if (b instanceof Prose p) src = p.markdown();
            else if (b instanceof Callout c) src = c.body();
            if (src == null || src.isEmpty()) continue;
            org.commonmark.node.Node doc = CM_PARSER.parse(src);
            doc.accept(new org.commonmark.node.AbstractVisitor() {
                @Override public void visit(org.commonmark.node.LinkReferenceDefinition def) {
                    String label = def.getLabel();
                    String dest = def.getDestination();
                    if (label == null || dest == null) return;
                    String norm = label.trim().replaceAll("\\s+", " ").toLowerCase(Locale.ROOT);
                    if (seen.containsKey(norm)) return;
                    StringBuilder line = new StringBuilder();
                    String safeDest = dest.replace("\\", "\\\\")
                            .replace("<", "\\<").replace(">", "\\>")
                            .replace("\r", "%0D").replace("\n", "%0A");
                    line.append('[').append(label).append("]: <").append(safeDest).append('>');
                    String title = def.getTitle();
                    if (title != null && !title.isEmpty()) {
                        String safeTitle = title.replace("\\", "\\\\")
                                .replace("\"", "\\\"")
                                .replace("\r", " ").replace("\n", " ");
                        line.append(" \"").append(safeTitle).append('"');
                    }
                    seen.put(norm, line.toString());
                }
            });
        }
        if (seen.isEmpty()) return "";
        return String.join("\n", seen.values());
    }

    static boolean hasStructuredBlocks(List<Block> blocks) {
        for (Block b : blocks) {
            if (!(b instanceof Prose)) return true;
        }
        return false;
    }

    static boolean looksLikeMarkdown(String text) {
        if (text == null || text.isEmpty()) return false;
        String lower = text.toLowerCase(Locale.ROOT);
        return text.contains("*") || text.contains("_") || text.contains("~~")
                || text.contains("`") || text.contains("](")
                || lower.contains("http://") || lower.contains("https://")
                || text.matches("(?s).*(?m)^ {0,3}(#{1,6}\\s|>\\s|[-*+]\\s|\\d+[.)]\\s|(?:===+|---+)[ \\t]*$).*");
    }

    private static boolean isTableInterrupt(String line) {
        if (FENCE_OPEN.matcher(line).matches()) return true;
        if (HTML_BLOCK_START.matcher(line).find()) return true;
        return line.matches("^ {0,3}(?:#{1,6}(?:\\s|$)|>|(?:[-*+]|\\d+[.)])\\s+|(?:\\*{3,}|-{3,}|_{3,})\\s*$).*");
    }

    /** Content column of the list item CommonMark puts {@code line} in after {@code prose}, or -1 at top level. */
    private static int listColumn(StringBuilder prose, String line) {
        int indent = indentOf(line);
        // List content sits at two columns or more; anything shallower is treated as top level.
        if (indent < 2 || prose.length() == 0 || !endsInListItem(prose + "\n" + line)) return -1;
        String[] prev = prose.toString().split("\n", -1);
        for (int k = prev.length - 1; k >= 0; k--) {
            Matcher marker = LIST_MARKER.matcher(prev[k]);
            if (!marker.lookingAt()) continue;
            int spaces = marker.group(2).length();
            // After an empty marker, or before five or more spaces (indented code), content starts one column on.
            boolean padded = spaces >= 1 && spaces <= 4 && marker.end() < prev[k].length();
            int column = marker.end(1) + (padded ? spaces : 1);
            if (column <= indent) return column;
        }
        return -1;
    }

    private static boolean endsInListItem(String markdown) {
        // The last line of the source belongs to the chain of last children.
        for (org.commonmark.node.Node node = CM_PARSER.parse(markdown).getLastChild();
                node != null; node = node.getLastChild()) {
            if (node instanceof org.commonmark.node.ListItem) return true;
        }
        return false;
    }

    /** Last line of a fence inside a list item: its closing fence, or where the item itself ends. */
    private static int listFenceEnd(String[] lines, int open, char ch, int minLen, int column) {
        for (int j = open + 1; j < lines.length; j++) {
            if (!lines[j].trim().isEmpty() && indentOf(lines[j]) < column) return j - 1;
            if (isFenceClose(stripIndent(lines[j], column), ch, minLen)) return j;
        }
        return lines.length - 1;
    }

    /** Markwon draws no tables, so one inside a list item is shown as aligned source in that item. */
    private static void appendNestedTable(StringBuilder prose, String[] lines, int from, int to, int column) {
        String pad = "   ".substring(0, column);
        prose.append('\n').append(pad).append("```");
        for (int k = from; k < to; k++) prose.append('\n').append(pad).append(lines[k].trim());
        prose.append('\n').append(pad).append("```");
    }

    private static int indentOf(String line) {
        int n = 0;
        while (n < line.length() && line.charAt(n) == ' ') n++;
        return n < line.length() && line.charAt(n) == '\t' ? n + 4 - n % 4 : n;
    }

    private static String stripIndent(String line, int maxSpaces) {
        if (maxSpaces <= 0 || line.isEmpty()) return line;
        int remove = 0;
        while (remove < maxSpaces && remove < line.length() && line.charAt(remove) == ' ') remove++;
        return remove == 0 ? line : line.substring(remove);
    }

    private static void flushProse(List<Block> out, StringBuilder prose) {
        if (prose.length() == 0) return;
        String chunk = prose.toString();
        prose.setLength(0);
        if (!chunk.trim().isEmpty()) {
            // Strip only leading/trailing blank lines around block boundaries, keep internal indentation.
            chunk = chunk.replaceAll("^\\n+", "").replaceAll("\\n+$", "");
            out.add(new Prose(chunk));
        }
    }

    private static boolean isFenceClose(String line, char ch, int minLen) {
        int indent = 0;
        while (indent < line.length() && line.charAt(indent) == ' ') indent++;
        if (indent > 3) return false;
        int count = 0;
        int i = indent;
        while (i < line.length() && line.charAt(i) == ch) { count++; i++; }
        if (count < minLen) return false;
        while (i < line.length()) {
            char c = line.charAt(i);
            if (c != ' ' && c != '\t') return false;
            i++;
        }
        return true;
    }

    private static boolean isTableDelimiter(String line) {
        return TABLE_DELIM.matcher(line).matches() || TABLE_SINGLE_COL_DELIM.matcher(line).matches();
    }

    static List<String> splitTableRow(String line) {
        String s = line.trim();
        if (s.startsWith("|")) s = s.substring(1);
        if (s.endsWith("|") && !s.endsWith("\\|")) s = s.substring(0, s.length() - 1);
        List<String> cells = new ArrayList<>();
        StringBuilder cur = new StringBuilder();
        for (int i = 0; i < s.length(); i++) {
            char c = s.charAt(i);
            if (c == '\\' && i + 1 < s.length() && s.charAt(i + 1) == '|') {
                cur.append('|');
                i++;
            } else if (c == '|') {
                cells.add(cur.toString().trim());
                cur.setLength(0);
            } else {
                cur.append(c);
            }
        }
        cells.add(cur.toString().trim());
        return cells;
    }

    private static List<Align> parseAlignments(String delimLine) {
        List<String> cols = splitTableRow(delimLine);
        List<Align> aligns = new ArrayList<>(cols.size());
        for (String col : cols) {
            String t = col.trim();
            boolean left = t.startsWith(":");
            boolean right = t.endsWith(":");
            if (left && right) aligns.add(Align.CENTER);
            else if (right) aligns.add(Align.RIGHT);
            else aligns.add(Align.LEFT);
        }
        return aligns;
    }
}

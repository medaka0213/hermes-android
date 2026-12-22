//! The colours of code: comments, strings, numbers and keywords, for the common languages.
//!
//! It goes by the look of the text and no more, so it needs no grammar and next to no memory. What
//! it does not know stays in the text's own colour.

use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Token {
    Comment,
    Text,
    Number,
    Keyword,
    /// Lines a diff adds and removes, and its headings.
    Added,
    Removed,
    Heading,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Language {
    line: &'static [&'static str],
    block: Option<(&'static str, &'static str)>,
    quotes: &'static [char],
    /// Strings that go on over lines.
    long: &'static [&'static str],
    keywords: &'static str,
    /// Keywords are the same in capitals (SQL).
    any_case: bool,
}

const PLAIN: Language = Language { line: &[], block: None, quotes: &[], long: &[], keywords: "", any_case: false };

const C_LIKE: Language = Language {
    line: &["//"],
    block: Some(("/*", "*/")),
    quotes: &['"', '\''],
    long: &["`"],
    keywords: " abstract as async await bool boolean break byte case catch char class const constructor continue debugger default \
        defer delete do double else enum explicit export extends extern false final finally float for from func function get go goto \
        if implements import in inline instanceof int interface internal is let long namespace new nil null nullptr object of open \
        operator override package private protected public range readonly return sealed select set short signed sizeof static struct \
        super switch template this throw throws true try type typedef typename typeof undefined union unsigned using val var virtual \
        void volatile when where while with yield string fun data companion ",
    any_case: false,
};

const RUST: Language = Language {
    quotes: &['"'],
    long: &[],
    keywords: " as async await break const continue crate dyn else enum extern false fn for if impl in let loop match mod move mut pub \
        ref return self Self static struct super trait true type unsafe use where while bool char f32 f64 i8 i16 i32 i64 i128 isize \
        str u8 u16 u32 u64 u128 usize String Vec Option Result Some None Ok Err Box ",
    ..C_LIKE
};

const PYTHON: Language = Language {
    line: &["#"],
    block: None,
    quotes: &['"', '\''],
    long: &["\"\"\"", "'''"],
    keywords: " and as assert async await break class continue def del elif else except False finally for from global if import in is \
        lambda match case None nonlocal not or pass raise return True try while with yield self begin end do then elsif unless \
        module require nil true false puts ",
    any_case: false,
};

const SHELL: Language = Language {
    line: &["#"],
    block: None,
    quotes: &['"', '\''],
    long: &[],
    keywords: " if then else elif fi for while until do done case esac in function return exit export local set unset source alias cd \
        echo sudo param foreach begin process end try catch throw switch break continue true false ",
    any_case: false,
};

const SQL: Language = Language {
    line: &["--"],
    block: Some(("/*", "*/")),
    quotes: &['\''],
    long: &[],
    keywords: " select from where and or not null insert into values update set delete create table index view drop alter add column \
        primary key foreign references unique default join left right inner outer full on group by order having limit offset as \
        distinct union all exists in is like between case when then else end begin commit rollback with returning if ",
    any_case: true,
};

const DATA: Language = Language { line: &["#"], quotes: &['"', '\''], keywords: " true false null yes no on off ", ..PLAIN };
const JSON: Language = Language { line: &["//"], quotes: &['"'], keywords: " true false null ", ..PLAIN };
const MARKUP: Language = Language { block: Some(("<!--", "-->")), quotes: &['"', '\''], ..PLAIN };
const STYLE: Language = Language { block: Some(("/*", "*/")), quotes: &['"', '\''], line: &[], ..PLAIN };

fn language(name: &str) -> Option<Language> {
    // A fence may say more than the language: `rust,ignore`, `ts title="…"`.
    let name = name.split([',', ' ', '{', ':']).next().unwrap_or_default().to_ascii_lowercase();
    Some(match name.as_str() {
        "rust" | "rs" => RUST,
        "c" | "h" | "cpp" | "c++" | "cc" | "hpp" | "cs" | "csharp" | "java" | "kotlin" | "kt" | "kts" | "swift" | "go" | "golang"
        | "javascript" | "js" | "jsx" | "mjs" | "typescript" | "ts" | "tsx" | "dart" | "scala" | "groovy" | "gradle" | "php"
        | "objc" | "zig" | "glsl" | "wgsl" => C_LIKE,
        "python" | "py" | "ruby" | "rb" | "elixir" | "ex" => PYTHON,
        "sh" | "bash" | "zsh" | "shell" | "fish" | "powershell" | "ps1" | "pwsh" | "console" | "dockerfile" | "docker" | "makefile"
        | "make" => SHELL,
        "sql" | "sqlite" | "postgres" | "mysql" => SQL,
        "yaml" | "yml" | "toml" | "ini" | "conf" | "properties" | "env" => DATA,
        "json" | "json5" | "jsonc" | "jsonl" => JSON,
        "html" | "xml" | "svg" | "vue" => MARKUP,
        "css" | "scss" | "less" => STYLE,
        _ => return None,
    })
}

/// The coloured parts of each line of `code`, in order.
pub fn lines(name: Option<&str>, code: &str) -> Vec<Vec<(Range<usize>, Token)>> {
    let name = name.unwrap_or_default().trim();
    if matches!(name.to_ascii_lowercase().as_str(), "diff" | "patch") {
        return code.lines().map(diff_line).collect();
    }
    let Some(language) = language(name) else { return code.lines().map(|_| Vec::new()).collect() };
    let mut open = None;
    code.lines().map(|line| tokens(language, line, &mut open)).collect()
}

fn diff_line(line: &str) -> Vec<(Range<usize>, Token)> {
    let token = if line.starts_with("+++") || line.starts_with("---") || line.starts_with("@@") || line.starts_with("diff ") {
        Token::Heading
    } else if line.starts_with('+') {
        Token::Added
    } else if line.starts_with('-') {
        Token::Removed
    } else {
        return Vec::new();
    };
    vec![(0..line.len(), token)]
}

/// `open`: what ends the comment or string the line begins in.
fn tokens(language: Language, line: &str, open: &mut Option<(&'static str, Token)>) -> Vec<(Range<usize>, Token)> {
    let mut out: Vec<(Range<usize>, Token)> = Vec::new();
    let mut at = 0;
    while at < line.len() {
        let rest = &line[at..];
        if let Some((end, token)) = *open {
            let stop = match rest.find(end) {
                Some(found) => {
                    *open = None;
                    at + found + end.len()
                }
                None => line.len(),
            };
            // Joined with what opened it.
            match out.last_mut().filter(|(range, kind)| range.end == at && *kind == token) {
                Some((range, _)) => range.end = stop,
                None => out.push((at..stop, token)),
            }
            at = stop;
            continue;
        }
        let c = rest.chars().next().unwrap_or(' ');
        let before = line[..at].chars().next_back();
        // `#` opens a comment only at the start of a word: `$#`, `a#b` do not.
        let begins = |mark: &&&str| rest.starts_with(**mark) && (**mark != "#" || before.is_none_or(char::is_whitespace));
        if language.line.iter().any(|mark| begins(&mark)) {
            out.push((at..line.len(), Token::Comment));
            break;
        }
        if let Some((start, end)) = language.block.filter(|(start, _)| rest.starts_with(start)) {
            out.push((at..at + start.len(), Token::Comment));
            *open = Some((end, Token::Comment));
            at += start.len();
        } else if let Some(mark) = language.long.iter().find(|mark| rest.starts_with(**mark)) {
            out.push((at..at + mark.len(), Token::Text));
            *open = Some((mark, Token::Text));
            at += mark.len();
        } else if language.quotes.contains(&c) {
            let end = at + string_end(rest, c);
            out.push((at..end, Token::Text));
            at = end;
        } else if c.is_ascii_digit() {
            let end = at + rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '_')).unwrap_or(rest.len());
            out.push((at..end, Token::Number));
            at = end;
        } else if c.is_alphanumeric() || c == '_' {
            let end = at + rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(rest.len());
            if is_keyword(language, &line[at..end]) {
                out.push((at..end, Token::Keyword));
            }
            at = end;
        } else {
            at += c.len_utf8();
        }
    }
    out
}

fn is_keyword(language: Language, word: &str) -> bool {
    let held;
    let word = if language.any_case {
        held = word.to_ascii_lowercase();
        held.as_str()
    } else {
        word
    };
    language.keywords.split_ascii_whitespace().any(|keyword| keyword == word)
}

/// Where the string that begins `text` ends; at the end of the line when it is not closed there.
fn string_end(text: &str, quote: char) -> usize {
    let mut escaped = false;
    for (i, c) in text.char_indices().skip(1) {
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == quote {
            return i + c.len_utf8();
        }
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(name: &str, code: &str) -> Vec<Vec<(String, Token)>> {
        let found = lines(Some(name), code);
        code.lines().zip(found).map(|(line, parts)| parts.into_iter().map(|(r, t)| (line[r].to_string(), t)).collect()).collect()
    }

    fn said(words: &[(&str, Token)]) -> Vec<(String, Token)> {
        words.iter().map(|(w, t)| (w.to_string(), *t)).collect()
    }

    #[test]
    fn the_parts_of_a_line_are_told_apart() {
        use Token::*;
        assert_eq!(
            told("rust", "let x = \"a \\\" b\"; // 終わり")[0],
            said(&[("let", Keyword), ("\"a \\\" b\"", Text), ("// 終わり", Comment)])
        );
        assert_eq!(told("rs,ignore", "fn f<'a>(n: u8) -> 0x1f")[0], said(&[("fn", Keyword), ("u8", Keyword), ("0x1f", Number)]));
        assert_eq!(told("sql", "SELECT 1 -- x")[0], said(&[("SELECT", Keyword), ("1", Number), ("-- x", Comment)]));
        assert_eq!(told("bash", "echo $# # n")[0], said(&[("echo", Keyword), ("# n", Comment)]));
        assert!(told("brainfuzz", "let x = 1")[0].is_empty());
    }

    #[test]
    fn a_comment_or_a_string_goes_on_over_lines() {
        use Token::*;
        let found = told("js", "a /* one\ntwo */ let\n`x\ny` 1");
        assert_eq!(found[0], said(&[("/* one", Comment)]));
        assert_eq!(found[1], said(&[("two */", Comment), ("let", Keyword)]));
        assert_eq!(found[2], said(&[("`x", Text)]));
        assert_eq!(found[3], said(&[("y`", Text), ("1", Number)]));
    }

    #[test]
    fn a_diff_is_coloured_by_line() {
        use Token::*;
        let found = told("diff", "--- a\n+new\n-old\n same");
        let kinds: Vec<_> = found.iter().map(|l| l.first().map(|(_, t)| *t)).collect();
        assert_eq!(kinds, [Some(Heading), Some(Added), Some(Removed), None]);
    }
}

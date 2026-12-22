//! How a reply is drawn: its Markdown, with code blocks that can be copied, what led to it
//! (reasoning, tool calls, changed files), and the way back to the newest message.

use iced::{Color, color};
use iced::widget::{Column, button, column, container, markdown, row, scrollable, stack, text};

use hermes_core::transcript::Work;

use super::*;
use crate::highlight::{self, Token};
use crate::select::{Words, words};

/// Text from a tool: it breaks inside a word, so a long path stays on the screen.
fn code<'a>(content: impl text::IntoFragment<'a>) -> text::Text<'a> {
    text(content).size(12).font(Font::MONOSPACE).wrapping(text::Wrapping::WordOrGlyph)
}

/// The running turn's work in the tail, opened and closed like a stored reply's.
pub(super) const LIVE_WORK: i64 = i64::MAX;
/// Scrolled this far up (logical pixels), a way back to the newest message is shown.
const AWAY: f32 = 300.0;

/// What a reply's Markdown asks for.
#[derive(Debug, Clone)]
pub enum Md {
    Link(markdown::Uri),
    Copy(String),
}

/// A code block this long is not coloured: it is laid out again with every message.
const COLOURED: usize = 40_000;

/// For the dark ground that code is set on in both themes.
fn token_color(token: Token) -> Color {
    match token {
        Token::Comment => color!(0x8FA8A6),
        Token::Text | Token::Added => color!(0x34D399),
        Token::Number => color!(0xF0B45A),
        Token::Keyword => color!(0xFF9A76),
        Token::Removed => color!(0xFFB39B),
        Token::Heading => color!(0x7FC4D6),
    }
}

fn plain_words(words: &markdown::Text, settings: markdown::Settings) -> String {
    words.spans(settings.style).iter().map(|span| span.text.as_ref()).collect()
}

/// Markdown with a copy button on each code block; by touch, code and tables scroll sideways only
/// once the finger goes that way.
struct Viewer {
    touch: bool,
    link: Color,
}

impl Viewer {
    /// Words with their links, web addresses among them. For a screen reader they are said, which
    /// text drawn this way does not do itself.
    fn text<'a>(&self, settings: markdown::Settings, shown: &markdown::Text, size: iced::Pixels) -> Element<'a, Md> {
        let spans = Words::Shared(shown.spans(settings.style)).linked(self.link);
        let text = words(spans, size).on_link(Md::Link).into();
        if self.touch { crate::access::said(text, plain_words(shown, settings)) } else { text }
    }
}

impl<'a> markdown::Viewer<'a, Md> for Viewer {
    fn on_link_click(url: markdown::Uri) -> Md {
        Md::Link(url)
    }

    fn code_block(
        &self,
        settings: markdown::Settings,
        language: Option<&'a str>,
        code: &'a str,
        lines: &'a [markdown::Text],
    ) -> Element<'a, Md> {
        let _ = lines;
        let coloured = if code.len() <= COLOURED { highlight::lines(language, code) } else { Vec::new() };
        let mut coloured = coloured.into_iter();
        let mut rows = Column::new();
        for line in code.lines() {
            let mut spans = Vec::new();
            let mut at = 0;
            for (part, token) in coloured.next().unwrap_or_default() {
                if part.start > at {
                    spans.push(iced::widget::span(&line[at..part.start]));
                }
                at = part.end;
                spans.push(iced::widget::span(&line[part]).color(token_color(token)));
            }
            if at < line.len() || spans.is_empty() {
                spans.push(iced::widget::span(&line[at..]));
            }
            rows = rows.push(words(Words::Own(spans), settings.code_size).font(Font::MONOSPACE));
        }
        let bar = scrollable::Scrollbar::default().width(settings.code_size / 2.0).scroller_width(settings.code_size / 2.0);
        let block = scrollable(container(rows).padding(settings.code_size)).direction(scrollable::Direction::Horizontal(bar));
        let block = container(block).width(Fill).padding(settings.code_size / 4.0).style(markdown_code);
        let block = Element::from(block);
        let block = if self.touch { crate::touch::lock_direction(block) } else { block };
        let language = text(language.unwrap_or_default()).size(13).style(text::secondary).width(Fill);
        let padding = if self.touch { [10, 16] } else { [2, 8] };
        let copy = button(text("コピー").size(13)).style(button::text).padding(padding).on_press_with(move || Md::Copy(code.to_string()));
        let copy = if self.touch { crate::access::pressable(copy) } else { copy.into() };
        let block = if self.touch { crate::access::said(block, code.to_string()) } else { block };
        column![row![language, copy].align_y(iced::Alignment::Center), block].spacing(2).width(Fill).into()
    }

    fn paragraph(&self, settings: markdown::Settings, words: &markdown::Text) -> Element<'a, Md> {
        self.text(settings, words, settings.text_size)
    }

    fn heading(&self, settings: markdown::Settings, level: &'a markdown::HeadingLevel, words: &'a markdown::Text, index: usize) -> Element<'a, Md> {
        use markdown::HeadingLevel;
        let size = match level {
            HeadingLevel::H1 => settings.h1_size,
            HeadingLevel::H2 => settings.h2_size,
            HeadingLevel::H3 => settings.h3_size,
            HeadingLevel::H4 => settings.h4_size,
            HeadingLevel::H5 => settings.h5_size,
            HeadingLevel::H6 => settings.h6_size,
        };
        let top = if index > 0 { settings.text_size.0 / 2.0 } else { 0.0 };
        container(self.text(settings, words, size)).padding(Padding { top, ..Padding::ZERO }).into()
    }

    fn table(&self, settings: markdown::Settings, columns: &'a [markdown::Column], rows: &'a [markdown::Row]) -> Element<'a, Md> {
        let table = markdown::table(self, settings, columns, rows);
        if self.touch { crate::touch::lock_direction(table) } else { table }
    }
}

/// What a code block is set on.
fn markdown_code(theme: &Theme) -> container::Style {
    <Theme as markdown::Catalog>::code_block().as_ref()(theme)
}

impl App {
    /// Words said by someone, their web addresses links. By touch a tap opens one.
    pub(super) fn plain_view<'a>(&'a self, said: &'a str, size: u32, style: impl Fn(&Theme) -> text::Style + 'a) -> Element<'a, Msg> {
        let touch = self.opts.touch;
        let link = move |url| if touch { Msg::Tap(Box::new(Msg::OpenLink(url))) } else { Msg::OpenLink(url) };
        let shown = words(Words::plain(said).linked(self.link_color()), size).style(style).on_link(link);
        if touch { crate::access::said(crate::touch::tap_as_click(shown), said.to_string()) } else { shown.into() }
    }

    /// A reply body, with links that open in the browser.
    pub(super) fn markdown_view<'a>(&'a self, items: &'a [markdown::Item]) -> Element<'a, Msg> {
        let mut settings = markdown::Settings::with_text_size(15, &self.theme());
        settings.style.link_color = self.link_color();
        settings.code_size = 13.into();
        let touch = self.opts.touch;
        let viewer = Viewer { touch, link: self.link_color() };
        let md = markdown::view_with(items, settings, &viewer).map(move |asked| {
            let msg = match asked {
                Md::Link(url) => Msg::OpenLink(url),
                Md::Copy(code) => Msg::CopyText(code),
            };
            // By touch, only a tap does it: not a drag that starts on it.
            if touch { Msg::Tap(Box::new(msg)) } else { msg }
        });
        if touch { crate::touch::tap_as_click(md) } else { md }
    }

    pub(super) fn work_view<'a>(&'a self, key: i64, work: &'a Work) -> Element<'a, Msg> {
        let open = self.expanded.contains(&key);
        let files = work.changed_files();
        let failed = work.calls.iter().filter(|c| c.failed).count();
        let mut parts = Vec::new();
        if !work.thinking.is_empty() {
            parts.push("思考".to_string());
        }
        if !work.calls.is_empty() {
            parts.push(format!("ツール {} 件", work.calls.len()));
        }
        if failed > 0 {
            parts.push(format!("失敗 {failed} 件"));
        }
        if !files.is_empty() {
            parts.push(format!("変更 {} ファイル", files.len()));
        }
        if !work.subagents.is_empty() {
            parts.push(format!("サブエージェント {} 件", work.subagents.len()));
        }
        let label = text(format!("{} {}", if open { "▾" } else { "▸" }, parts.join(" · "))).size(13);
        let toggle = self.tappable(label, Msg::ToggleWork(key), false, Length::Shrink, self.target([2, 4], [10, 6]));
        if !open {
            return toggle;
        }
        // Built only when opened: long reasoning and large outputs cost nothing until then.
        let mut body = Column::new().spacing(8);
        if !work.thinking.is_empty() {
            let thought = container(text(work.thinking.as_str()).size(13).style(text::secondary));
            body = body.push(column![text("思考").size(13), thought.padding(6).width(Fill).style(container::bordered_box)].spacing(2));
        }
        for call in &work.calls {
            let preview: String = call.output.lines().take(TOOL_PREVIEW_LINES).collect::<Vec<_>>().join("\n");
            let cut = call.output_bytes > call.output.len() || call.output.lines().count() > TOOL_PREVIEW_LINES;
            let more = if cut { format!("\n…（全 {} バイト）", call.output_bytes) } else { String::new() };
            let mut head = row![text(call.name.as_str()).size(13)].spacing(8);
            if call.failed {
                head = head.push(text("失敗").size(13).style(text::danger));
            }
            let mut entry = column![head, code(call.args.as_str()).style(text::secondary)].spacing(2);
            if !call.progress.is_empty() {
                entry = entry.push(code(format!("[{}]", call.progress)).style(text::secondary));
            }
            if !preview.is_empty() {
                let output = container(code(preview + &more));
                entry = entry.push(output.padding(6).width(Fill).style(container::bordered_box));
            }
            body = body.push(entry);
        }
        if !work.subagents.is_empty() {
            let mut list = column![text("サブエージェント").size(13)].spacing(2);
            for agent in &work.subagents {
                let mark = if agent.failed { "✗" } else if agent.done { "✓" } else { "◌" };
                let line = if agent.detail.is_empty() { format!("{mark} {}", agent.label) } else { format!("{mark} {} · {}", agent.label, agent.detail) };
                let shown = text(line).size(13).font(Font::MONOSPACE);
                let shown = if agent.failed { shown.style(text::danger) } else { shown };
                list = list.push(shown);
            }
            body = body.push(list);
        }
        if !files.is_empty() {
            let mut list = column![text("変更したファイル").size(13)].spacing(2);
            for file in files {
                list = list.push(code(file));
            }
            body = body.push(list);
        }
        column![toggle, body].spacing(6).into()
    }

    /// The rows with, once scrolled well up, a button back to the newest one. Two layers always,
    /// so that the scroller keeps its place (and its position) as the button comes and goes.
    pub(super) fn with_latest_button<'a>(&'a self, rows: Element<'a, Msg>) -> Element<'a, Msg> {
        let over: Element<'a, Msg> = if self.window.from_bottom > AWAY {
            let button = self.action(text("↓ 最新へ").size(13), Msg::JumpToLatest, [4, 12]);
            container(button).center_x(Fill).align_bottom(Fill).padding(8).into()
        } else {
            Column::new().into()
        };
        stack![rows, over].width(Fill).height(Fill).into()
    }
}

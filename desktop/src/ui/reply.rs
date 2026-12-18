//! How a reply is drawn: its Markdown, with code blocks that can be copied, what led to it
//! (reasoning, tool calls, changed files), and the way back to the newest message.

use iced::widget::{Column, button, column, container, markdown, row, stack, text};

use hermes_core::transcript::Work;

use super::*;

/// Text from a tool: it breaks inside a word, so a long path stays on the screen.
fn code<'a>(content: impl text::IntoFragment<'a>) -> text::Text<'a> {
    text(content)
        .size(11)
        .font(Font::MONOSPACE)
        .wrapping(text::Wrapping::WordOrGlyph)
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

fn plain_words(words: &markdown::Text, settings: markdown::Settings) -> String {
    words
        .spans(settings.style)
        .iter()
        .map(|span| span.text.as_ref())
        .collect()
}

/// Markdown with a copy button on each code block; by touch, code and tables scroll sideways only
/// once the finger goes that way.
struct Viewer {
    touch: bool,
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
        let block = markdown::code_block(settings, lines, Self::on_link_click);
        let block = if self.touch {
            crate::touch::lock_direction(block)
        } else {
            block
        };
        let language = text(language.unwrap_or_default())
            .size(12)
            .style(text::secondary)
            .width(Fill);
        let padding = if self.touch { [10, 16] } else { [2, 8] };
        let copy = button(text("コピー").size(12))
            .style(button::text)
            .padding(padding)
            .on_press_with(move || Md::Copy(code.to_string()));
        let copy = if self.touch {
            crate::access::pressable(copy)
        } else {
            copy.into()
        };
        let block = if self.touch {
            crate::access::said(block, code.to_string())
        } else {
            block
        };
        column![row![language, copy].align_y(iced::Alignment::Center), block]
            .spacing(2)
            .width(Fill)
            .into()
    }

    // Rich text does not say its words itself, so for a screen reader they are said for it.
    fn paragraph(&self, settings: markdown::Settings, words: &markdown::Text) -> Element<'a, Md> {
        let shown = markdown::paragraph(settings, words, Self::on_link_click);
        if !self.touch {
            return shown;
        }
        crate::access::said(shown, plain_words(words, settings))
    }

    fn heading(
        &self,
        settings: markdown::Settings,
        level: &'a markdown::HeadingLevel,
        words: &'a markdown::Text,
        index: usize,
    ) -> Element<'a, Md> {
        let shown = markdown::heading(settings, level, words, index, Self::on_link_click);
        if !self.touch {
            return shown;
        }
        crate::access::said(shown, plain_words(words, settings))
    }

    fn table(
        &self,
        settings: markdown::Settings,
        columns: &'a [markdown::Column],
        rows: &'a [markdown::Row],
    ) -> Element<'a, Md> {
        let table = markdown::table(self, settings, columns, rows);
        if self.touch {
            crate::touch::lock_direction(table)
        } else {
            table
        }
    }
}

impl App {
    /// A reply body, with links that open in the browser.
    pub(super) fn markdown_view<'a>(&'a self, items: &'a [markdown::Item]) -> Element<'a, Msg> {
        let mut settings = markdown::Settings::with_text_size(15, &self.theme());
        settings.style.link_color = self.link_color();
        let touch = self.opts.touch;
        let md = markdown::view_with(items, settings, &Viewer { touch }).map(move |asked| {
            let msg = match asked {
                Md::Link(url) => Msg::OpenLink(url),
                Md::Copy(code) => Msg::CopyText(code),
            };
            // By touch, only a tap does it: not a drag that starts on it.
            if touch { Msg::Tap(Box::new(msg)) } else { msg }
        });
        if touch {
            crate::touch::tap_as_click(md)
        } else {
            md
        }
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
        let label = text(format!(
            "{} {}",
            if open { "▾" } else { "▸" },
            parts.join(" · ")
        ))
        .size(12);
        let toggle = self.tappable(
            label,
            Msg::ToggleWork(key),
            false,
            Length::Shrink,
            self.target([2, 4], [10, 6]),
        );
        if !open {
            return toggle;
        }
        // Built only when opened: long reasoning and large outputs cost nothing until then.
        let mut body = Column::new().spacing(8);
        if !work.thinking.is_empty() {
            let thought = container(text(work.thinking.as_str()).size(12).style(text::secondary));
            body = body.push(
                column![
                    text("思考").size(12),
                    thought
                        .padding(6)
                        .width(Fill)
                        .style(container::bordered_box)
                ]
                .spacing(2),
            );
        }
        for call in &work.calls {
            let preview: String = call
                .output
                .lines()
                .take(TOOL_PREVIEW_LINES)
                .collect::<Vec<_>>()
                .join("\n");
            let cut = call.output_bytes > call.output.len()
                || call.output.lines().count() > TOOL_PREVIEW_LINES;
            let more = if cut {
                format!("\n…（全 {} バイト）", call.output_bytes)
            } else {
                String::new()
            };
            let mut head = row![text(call.name.as_str()).size(12)].spacing(8);
            if call.failed {
                head = head.push(text("失敗").size(12).style(text::danger));
            }
            let mut entry =
                column![head, code(call.args.as_str()).style(text::secondary)].spacing(2);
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
            let mut list = column![text("サブエージェント").size(12)].spacing(2);
            for agent in &work.subagents {
                let mark = if agent.failed {
                    "✗"
                } else if agent.done {
                    "✓"
                } else {
                    "◌"
                };
                let line = if agent.detail.is_empty() {
                    format!("{mark} {}", agent.label)
                } else {
                    format!("{mark} {} · {}", agent.label, agent.detail)
                };
                let shown = text(line).size(12).font(Font::MONOSPACE);
                let shown = if agent.failed {
                    shown.style(text::danger)
                } else {
                    shown
                };
                list = list.push(shown);
            }
            body = body.push(list);
        }
        if !files.is_empty() {
            let mut list = column![text("変更したファイル").size(12)].spacing(2);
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
            container(button)
                .center_x(Fill)
                .align_bottom(Fill)
                .padding(8)
                .into()
        } else {
            Column::new().into()
        };
        stack![rows, over].width(Fill).height(Fill).into()
    }
}

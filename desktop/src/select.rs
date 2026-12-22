//! Text that can be selected with the mouse, across the paragraphs it is set in, and copied.
//!
//! iced's text cannot be selected. [`words`] draws what its rich text draws, and marks the part of
//! it that lies between where the button went down and where the pointer is; [`area`] around a whole
//! conversation follows the pointer and, on Ctrl+C, gathers what is marked. Only the mouse selects:
//! a finger scrolls.
//!
//! There is one selection at a time. Where it is, is shared between the area and what is in it
//! through [`SELECTION`]; which of the characters it covers is kept by each piece of text itself,
//! so that it stays on them when the conversation grows or scrolls.

use std::any::Any;
use std::cell::Cell;
use std::sync::Arc;

use iced::advanced::graphics::text::cosmic_text::{Affinity, Cursor};
use iced::advanced::graphics::text::Paragraph;
use iced::advanced::text::{self, Paragraph as _, Span};
use iced::advanced::widget::{Id, Operation, Tree, operation, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, clipboard, layout, mouse, overlay, renderer};
use iced::widget::markdown::Uri;
use iced::widget::text::Style;
use iced::{Color, Element, Event, Font, Length, Pixels, Point, Rectangle, Renderer, Size, Theme, Vector, alignment, keyboard};

use hermes_core::transcript::web_links;

/// A press that moves less than this is a click.
const DRAG: f32 = 4.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Nothing is being selected; something may be.
    Idle,
    /// The button is down and has not moved.
    Pressed,
    Dragging,
    /// A double and a triple click: the word, or the whole paragraph, at the pointer.
    Word,
    Whole,
}

#[derive(Debug, Clone, Copy)]
struct Selection {
    /// Counts selections: text marked for an earlier one is not marked any more.
    number: u64,
    phase: Phase,
    /// Something was selected, and is until the next press.
    made: bool,
    /// Where the button went down and where the pointer is, as the area sees them.
    anchor: Point,
    focus: Point,
}

thread_local! {
    static SELECTION: Cell<Selection> = const {
        Cell::new(Selection { number: 0, phase: Phase::Idle, made: false, anchor: Point::ORIGIN, focus: Point::ORIGIN })
    };
}

/// Selects nothing any more: whether something was.
pub fn clear() -> bool {
    let selection = SELECTION.get();
    SELECTION.set(Selection { number: selection.number + 1, phase: Phase::Idle, made: false, ..selection });
    selection.made
}

/// Whether the pointer is being dragged over what is to be selected.
pub fn dragging() -> bool {
    SELECTION.get().phase == Phase::Dragging
}

/// As if a drag over text had begun, or ended.
#[cfg(test)]
pub fn drag(on: bool) {
    SELECTION.set(Selection { made: true, phase: if on { Phase::Dragging } else { Phase::Idle }, ..SELECTION.get() });
}

/// As if something had been selected.
#[cfg(test)]
pub fn make() {
    SELECTION.set(Selection { made: true, ..SELECTION.get() });
}

/// The words of a text, which may be links.
pub enum Words<'a> {
    Shared(Arc<[Span<'static, Uri>]>),
    Own(Vec<Span<'a, Uri>>),
}

impl<'a> Words<'a> {
    fn spans(&self) -> &[Span<'a, Uri>] {
        match self {
            Self::Shared(spans) => spans,
            Self::Own(spans) => spans,
        }
    }

    /// Plain text.
    pub fn plain(text: &'a str) -> Self {
        Self::Own(vec![Span::new(text)])
    }

    /// The same words with the web addresses among them as links. Those in code, and what is a link
    /// already, stay as they are.
    pub fn linked(self, color: Color) -> Self {
        if !self.spans().iter().any(|span| span.text.contains("http")) {
            return self;
        }
        let mut joined: Vec<Span<'a, Uri>> = Vec::new();
        for span in self.spans() {
            match joined.last_mut() {
                // A parser may end a span within an address, at a `_` or a `&`.
                Some(last) if alike(last, span) => last.text = format!("{}{}", last.text, span.text).into(),
                _ => joined.push(span.clone()),
            }
        }
        let mut spans = Vec::with_capacity(joined.len());
        for span in joined {
            let links = if span.link.is_some() || span.highlight.is_some() { Vec::new() } else { web_links(&span.text) };
            let mut at = 0;
            let part = |range: std::ops::Range<usize>| Span { text: span.text[range].to_string().into(), ..span.clone() };
            for link in links {
                if link.start > at {
                    spans.push(part(at..link.start));
                }
                let mut shown = part(link.clone());
                shown.link = Some(span.text[link.clone()].to_string());
                shown.color = Some(color);
                spans.push(shown);
                at = link.end;
            }
            if at == 0 {
                spans.push(span);
            } else if at < span.text.len() {
                spans.push(part(at..span.text.len()));
            }
        }
        Self::Own(spans)
    }
}

/// Whether two spans look the same and neither is a link.
fn alike(a: &Span<'_, Uri>, b: &Span<'_, Uri>) -> bool {
    a.link.is_none()
        && b.link.is_none()
        && a.highlight == b.highlight
        && (a.size, a.line_height, a.font, a.color) == (b.size, b.line_height, b.font, b.color)
        && (a.padding, a.underline, a.strikethrough) == (b.padding, b.underline, b.strikethrough)
}

type Class<'a> = Box<dyn Fn(&Theme) -> Style + 'a>;

/// Words that can be selected inside an [`area`], and links in them clicked.
pub struct SelectableText<'a, Message> {
    words: Words<'a>,
    size: Pixels,
    font: Font,
    class: Class<'a>,
    on_link: Option<Box<dyn Fn(Uri) -> Message + 'a>>,
}

pub fn words<'a, Message>(words: Words<'a>, size: impl Into<Pixels>) -> SelectableText<'a, Message> {
    SelectableText { words, size: size.into(), font: Font::DEFAULT, class: Box::new(|_| Style::default()), on_link: None }
}

impl<'a, Message> SelectableText<'a, Message> {
    pub fn font(mut self, font: Font) -> Self {
        self.font = font;
        self
    }

    pub fn style(mut self, style: impl Fn(&Theme) -> Style + 'a) -> Self {
        self.class = Box::new(style);
        self
    }

    pub fn on_link(mut self, message: impl Fn(Uri) -> Message + 'a) -> Self {
        self.on_link = Some(Box::new(message));
        self
    }
}

struct State {
    spans: Vec<Span<'static, Uri>>,
    paragraph: Paragraph,
    /// The link the button went down on.
    pressed: Option<usize>,
    hovered: Option<usize>,
    /// The characters marked, and for which selection.
    marked: Option<(Cursor, Cursor)>,
    number: u64,
    /// How far scrollers had moved the pointer as the button went down, and for which selection.
    pressed_at: Option<(u64, Vector)>,
}

impl State {
    /// The character at a point of the paragraph, or the nearest one.
    fn hit(&self, at: Point) -> Cursor {
        let height = self.paragraph.min_bounds().height;
        let y = at.y.clamp(0.0, (height - 1.0).max(0.0));
        self.paragraph.buffer().hit(at.x.max(0.0), y).unwrap_or_else(|| Cursor::new(0, 0))
    }

    fn end(&self) -> Cursor {
        let lines = &self.paragraph.buffer().lines;
        Cursor::new(lines.len().saturating_sub(1), lines.last().map_or(0, |line| line.text().len()))
    }

    /// What is marked of the selection there is now.
    fn current(&self) -> Option<(Cursor, Cursor)> {
        self.marked.filter(|_| self.number == SELECTION.get().number)
    }

    /// The characters between two points of a paragraph this high.
    fn between(&self, a: Point, b: Point) -> Option<(Cursor, Cursor)> {
        let (top, bottom) = if a.y <= b.y { (a, b) } else { (b, a) };
        let height = self.paragraph.min_bounds().height;
        if bottom.y < 0.0 || top.y > height {
            return None;
        }
        let start = if top.y < 0.0 { Cursor::new(0, 0) } else { self.hit(top) };
        let end = if bottom.y > height { self.end() } else { self.hit(bottom) };
        // On one line the lower point may be the left one.
        Some(if order(start) <= order(end) { (start, end) } else { (end, start) })
    }

    /// What a drag marks of a paragraph at `origin`. `moved`: how far scrollers move the pointer
    /// now; where the drag began stays on the words it was on, though they were scrolled since.
    fn dragged(&self, selection: &Selection, moved: Vector, origin: Vector) -> Option<(Cursor, Cursor)> {
        let began = self.pressed_at.filter(|(number, _)| *number == selection.number).map_or(moved, |(_, moved)| moved);
        self.between(selection.anchor + began - origin, selection.focus + moved - origin)
    }

    fn word(&self, at: Point) -> Option<(Cursor, Cursor)> {
        let hit = self.hit(at);
        let text = self.paragraph.buffer().lines.get(hit.line)?.text();
        let (start, end) = word_at(text, hit.index, hit.affinity == Affinity::Before);
        Some((Cursor::new(hit.line, start), Cursor::new(hit.line, end)))
    }

    /// The words marked. An empty line inside a selection is one too.
    fn text(&self) -> Option<String> {
        let (start, end) = self.current()?;
        let lines = &self.paragraph.buffer().lines;
        let mut out = String::new();
        for (index, line) in lines.iter().enumerate().take(end.line + 1).skip(start.line) {
            if index > start.line {
                out.push('\n');
            }
            let text = line.text();
            let from = if index == start.line { start.index.min(text.len()) } else { 0 };
            let to = if index == end.line { end.index.min(text.len()) } else { text.len() };
            out.push_str(text.get(from..to.max(from)).unwrap_or_default());
        }
        let blank = lines.iter().all(|line| line.text().is_empty());
        (!out.is_empty() || blank).then_some(out)
    }
}

fn order(cursor: Cursor) -> (usize, usize) {
    (cursor.line, cursor.index)
}

/// What kind of character it is, for telling words apart where nothing is between them.
fn kind(c: char) -> u8 {
    match c {
        c if c.is_whitespace() => 0,
        '\u{3041}'..='\u{309f}' => 2,
        '\u{30a0}'..='\u{30ff}' => 3,
        '\u{3400}'..='\u{9fff}' | '々' => 4,
        c if c.is_alphanumeric() || c == '_' => 1,
        _ => 5,
    }
}

/// The word of `text` around the character at `index`, or before it.
fn word_at(text: &str, index: usize, before: bool) -> (usize, usize) {
    let index = index.min(text.len());
    let next = text[index..].chars().next();
    let previous = text[..index].chars().next_back();
    let Some(c) = (if before { previous.or(next) } else { next.or(previous) }) else { return (index, index) };
    let same = kind(c);
    let on_next = !before && next.is_some() || previous.is_none();
    let (left, right) = if on_next { (index, index) } else { (index - c.len_utf8(), index) };
    let start = text[..left].char_indices().rev().take_while(|(_, c)| kind(*c) == same).last().map_or(left, |(i, _)| i);
    let end = text[right..].char_indices().take_while(|(_, c)| kind(*c) == same).last().map_or(right, |(i, c)| right + i + c.len_utf8());
    (start, end)
}

impl<Message> Widget<Message, Theme, Renderer> for SelectableText<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State {
            spans: Vec::new(),
            paragraph: Paragraph::default(),
            pressed: None,
            hovered: None,
            marked: None,
            number: 0,
            pressed_at: None,
        })
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Shrink, Length::Shrink)
    }

    fn layout(&mut self, tree: &mut Tree, _renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        let state = tree.state.downcast_mut::<State>();
        let spans = self.words.spans();
        let (size, font) = (self.size, self.font);
        layout::sized(limits, Length::Shrink, Length::Shrink, |limits| {
            fn text<T>(content: T, bounds: Size, size: Pixels, font: Font) -> text::Text<T, Font> {
                text::Text {
                    content,
                    bounds,
                    size,
                    line_height: text::LineHeight::default(),
                    font,
                    align_x: text::Alignment::Default,
                    align_y: alignment::Vertical::Top,
                    shaping: text::Shaping::Advanced,
                    wrapping: text::Wrapping::WordOrGlyph,
                }
            }
            let bounds = limits.max();
            if state.spans != spans {
                state.paragraph = Paragraph::with_spans(text(spans, bounds, size, font));
                state.spans = spans.iter().cloned().map(Span::to_static).collect();
                state.hovered = None;
            } else {
                match state.paragraph.compare(text((), bounds, size, font)) {
                    text::Difference::None => {}
                    text::Difference::Bounds => state.paragraph.resize(bounds),
                    text::Difference::Shape => state.paragraph = Paragraph::with_spans(text(spans, bounds, size, font)),
                }
            }
            state.paragraph.min_bounds()
        })
    }

    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, _renderer: &Renderer, operation: &mut dyn Operation) {
        operation.custom(None, layout.bounds(), tree.state.downcast_mut::<State>());
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let Event::Mouse(event) = event else { return };
        let state = tree.state.downcast_mut::<State>();
        let bounds = layout.bounds();
        let spans = self.words.spans();
        if self.on_link.is_some() {
            let over = cursor.position_in(bounds).and_then(|at| state.paragraph.hit_span(at));
            let over = over.filter(|&index| spans.get(index).is_some_and(|span| span.link.is_some()));
            if over != state.hovered {
                state.hovered = over;
                shell.request_redraw();
            }
        }
        let selection = SELECTION.get();
        match event {
            mouse::Event::ButtonPressed(mouse::Button::Left) => state.pressed = state.hovered,
            mouse::Event::ButtonReleased(mouse::Button::Left) => {
                let pressed = state.pressed.take();
                // Letting go of a selection that began on a link does not open it, nor does a double click again.
                if pressed.is_some() && pressed == state.hovered && matches!(selection.phase, Phase::Idle | Phase::Pressed) {
                    let link = pressed.and_then(|index| spans.get(index)?.link.clone());
                    if let (Some(link), Some(message)) = (link, &self.on_link) {
                        shell.publish(message(link));
                    }
                }
            }
            _ => {}
        }
        // A scroller between here and the area has moved the pointer: the points it was at are
        // moved as far.
        let Some(own) = cursor.land().position() else { return };
        let (moved, origin) = (own - selection.focus, bounds.position() - Point::ORIGIN);
        if matches!(event, mouse::Event::ButtonPressed(mouse::Button::Left)) {
            state.pressed_at = Some((selection.number, moved));
        }
        let here = |at: Point| at + moved - origin;
        let marked = match (selection.phase, event) {
            (Phase::Dragging, mouse::Event::CursorMoved { .. }) => state.dragged(&selection, moved, origin),
            (Phase::Word, mouse::Event::ButtonPressed(_)) if bounds.contains(own) => state.word(here(selection.focus)),
            (Phase::Whole, mouse::Event::ButtonPressed(_)) if bounds.contains(own) => Some((Cursor::new(0, 0), state.end())),
            _ => return,
        };
        if state.number != selection.number || state.marked != marked {
            (state.number, state.marked) = (selection.number, marked);
            shell.request_redraw();
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        defaults: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        use iced::advanced::Renderer as _;
        let bounds = layout.bounds();
        if !bounds.intersects(viewport) {
            return;
        }
        let state = tree.state.downcast_ref::<State>();
        let style = (self.class)(theme);
        let translation = layout.position() - Point::ORIGIN;
        let quad = |bounds: Rectangle| renderer::Quad { bounds, ..renderer::Quad::default() };
        for (index, span) in self.words.spans().iter().enumerate() {
            let hovered = state.hovered == Some(index);
            if span.highlight.is_none() && !span.underline && !span.strikethrough && !hovered {
                continue;
            }
            let regions = state.paragraph.span_bounds(index);
            if let Some(highlight) = span.highlight {
                for region in &regions {
                    let grown = Rectangle::new(
                        region.position() - Vector::new(span.padding.left, span.padding.top),
                        region.size() + Size::new(span.padding.x(), span.padding.y()),
                    );
                    renderer.fill_quad(renderer::Quad { border: highlight.border, ..quad(grown + translation) }, highlight.background);
                }
            }
            let size = span.size.unwrap_or(self.size).0;
            let height = span.line_height.unwrap_or_default().to_absolute(Pixels(size)).0;
            let color = span.color.or(style.color).unwrap_or(defaults.text_color);
            let baseline = translation + Vector::new(0.0, size + (height - size) / 2.0);
            let mut line = |up: f32| {
                for region in &regions {
                    let place = region.position() + baseline - Vector::new(0.0, up);
                    renderer.fill_quad(quad(Rectangle::new(place, Size::new(region.width, 1.0))), color);
                }
            };
            if span.underline || hovered {
                line(size * 0.08);
            }
            if span.strikethrough {
                line(size / 2.0);
            }
        }
        if let Some((start, end)) = state.current() {
            // Behind the text, faint enough for every colour of it. Code is set on a dark ground in
            // both themes, so it goes by the text and not by the theme.
            let mark = style.color.unwrap_or(defaults.text_color).scale_alpha(0.25);
            for run in state.paragraph.buffer().layout_runs() {
                if let Some((x, width)) = run.highlight(start, end).filter(|(_, width)| *width > 0.0) {
                    let region = Rectangle { x, y: run.line_top, width, height: run.line_height };
                    renderer.fill_quad(quad(region + translation), mark);
                }
            }
        }
        iced::advanced::widget::text::draw(renderer, defaults, bounds, &state.paragraph, style, viewport);
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        if tree.state.downcast_ref::<State>().hovered.is_some() {
            mouse::Interaction::Pointer
        } else if cursor.is_over(layout.bounds()) {
            mouse::Interaction::Text
        } else {
            mouse::Interaction::None
        }
    }
}

impl<'a, Message: 'a> From<SelectableText<'a, Message>> for Element<'a, Message> {
    fn from(text: SelectableText<'a, Message>) -> Self {
        Element::new(text)
    }
}

/// The marked words of the texts under a widget, as they are read.
#[derive(Default)]
struct Gather {
    text: String,
    last: Option<Rectangle>,
}

impl Gather {
    fn add(&mut self, bounds: Rectangle, words: &str) {
        if let Some(last) = self.last {
            let beside = bounds.y < last.y + last.height * 0.5 && last.y < bounds.y + bounds.height * 0.5;
            let gap = bounds.y - (last.y + last.height);
            self.text.push_str(if beside {
                "\t"
            } else if gap > 4.0 {
                "\n\n"
            } else {
                "\n"
            });
        }
        self.text.push_str(words);
        self.last = Some(bounds);
    }
}

impl Operation for Gather {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn custom(&mut self, _id: Option<&Id>, bounds: Rectangle, state: &mut dyn Any) {
        if let Some(words) = state.downcast_ref::<State>().and_then(State::text) {
            self.add(bounds, &words);
        }
    }

    fn finish(&self) -> operation::Outcome<()> {
        operation::Outcome::None
    }
}

/// `content`, in which text is selected with the mouse and copied with Ctrl+C. `selecting` is sent
/// as a selection is begun, and as it is let go of.
pub fn area<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    selecting: impl Fn(bool) -> Message + 'a,
) -> Element<'a, Message> {
    Element::new(Area { content: content.into(), selecting: Box::new(selecting) })
}

struct Area<'a, Message> {
    content: Element<'a, Message>,
    selecting: Box<dyn Fn(bool) -> Message + 'a>,
}

impl<Message> Widget<Message, Theme, Renderer> for Area<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Option<mouse::Click>>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(None::<mouse::Click>)
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        self.content.as_widget_mut().layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, renderer: &Renderer, operation: &mut dyn Operation) {
        self.content.as_widget_mut().operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let mut selection = SELECTION.get();
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let had = selection.made;
                selection = Selection { number: selection.number + 1, phase: Phase::Idle, made: false, ..selection };
                if let Some(at) = cursor.position_over(layout.bounds()) {
                    let last = tree.state.downcast_mut::<Option<mouse::Click>>();
                    let click = mouse::Click::new(at, mouse::Button::Left, *last);
                    *last = Some(click);
                    (selection.anchor, selection.focus) = (at, at);
                    selection.phase = match click.kind() {
                        mouse::click::Kind::Single => Phase::Pressed,
                        mouse::click::Kind::Double => Phase::Word,
                        mouse::click::Kind::Triple => Phase::Whole,
                    };
                    selection.made = matches!(selection.phase, Phase::Word | Phase::Whole);
                }
                if had {
                    shell.request_redraw();
                }
                if had != selection.made {
                    shell.publish((self.selecting)(selection.made));
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) if matches!(selection.phase, Phase::Pressed | Phase::Dragging) => {
                if let Some(at) = cursor.land().position() {
                    selection.focus = at;
                    if selection.phase == Phase::Pressed && at.distance(selection.anchor) >= DRAG {
                        selection.phase = Phase::Dragging;
                        selection.made = true;
                        shell.publish((self.selecting)(true));
                    }
                }
            }
            _ => {}
        }
        SELECTION.set(selection);
        self.content.as_widget_mut().update(&mut tree.children[0], event, layout, cursor, renderer, clipboard, shell, viewport);
        match event {
            // A button took the press: nothing is selected by dragging from it.
            Event::Mouse(mouse::Event::ButtonPressed(_)) if shell.is_event_captured() && selection.phase == Phase::Pressed => {
                SELECTION.set(Selection { phase: Phase::Idle, ..selection });
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                SELECTION.set(Selection { phase: Phase::Idle, ..selection });
            }
            Event::Keyboard(keyboard::Event::KeyPressed { key, physical_key, modifiers, .. })
                if selection.made
                    && modifiers.command()
                    && !modifiers.alt()
                    && key.to_latin(*physical_key).is_some_and(|c| c.eq_ignore_ascii_case(&'c'))
                    && !shell.is_event_captured() =>
            {
                let mut gather = Gather::default();
                self.content.as_widget_mut().operate(&mut tree.children[0], layout, renderer, &mut gather);
                if !gather.text.is_empty() {
                    clipboard.write(clipboard::Kind::Standard, gather.text);
                    shell.capture_event();
                }
            }
            _ => {}
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(&tree.children[0], renderer, theme, style, layout, cursor, viewport);
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        if SELECTION.get().phase == Phase::Dragging {
            return mouse::Interaction::Text;
        }
        self.content.as_widget().mouse_interaction(&tree.children[0], layout, cursor, viewport, renderer)
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(&mut tree.children[0], layout, renderer, viewport, translation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(text: &str) -> State {
        let paragraph = Paragraph::with_spans(text::Text {
            content: &[Span::<(), Font>::new(text)][..],
            bounds: Size::new(1000.0, 1000.0),
            size: Pixels(16.0),
            line_height: text::LineHeight::default(),
            font: Font::DEFAULT,
            align_x: text::Alignment::Default,
            align_y: alignment::Vertical::Top,
            shaping: text::Shaping::Advanced,
            wrapping: text::Wrapping::WordOrGlyph,
        });
        State { spans: Vec::new(), paragraph, pressed: None, hovered: None, marked: None, number: SELECTION.get().number, pressed_at: None }
    }

    fn selected(state: &mut State, a: Point, b: Point) -> Option<String> {
        state.marked = state.between(a, b);
        state.text()
    }

    #[test]
    fn what_lies_between_two_points_is_selected_whichever_way_it_was_dragged() {
        let mut held = state("first line\nsecond line");
        let (above, below) = (Point::new(30.0, -50.0), Point::new(5.0, 500.0));
        assert_eq!(selected(&mut held, above, below).as_deref(), Some("first line\nsecond line"));
        assert_eq!(selected(&mut held, below, above).as_deref(), Some("first line\nsecond line"));
        // From the second line on: the first is not in it.
        assert_eq!(selected(&mut held, Point::new(0.0, 30.0), below).as_deref(), Some("second line"));
        assert_eq!(selected(&mut held, Point::new(0.0, 5.0), Point::new(900.0, 5.0)).as_deref(), Some("first line"));
        assert_eq!(selected(&mut held, above, Point::new(0.0, -10.0)), None, "all of it is above");
        assert_eq!(selected(&mut held, Point::new(0.0, 5.0), Point::new(0.0, 5.0)), None, "nothing");
        // Another selection was begun elsewhere.
        held.marked = Some((Cursor::new(0, 0), held.end()));
        held.number += 1;
        assert_eq!(held.text(), None);
    }

    #[test]
    fn a_drag_begins_at_the_same_character_though_the_code_was_scrolled_since() {
        let mut held = state("abcdefghijklmnopqrstuvwxyz abcdefghijklmnopqrstuvwxyz");
        let origin = Vector::new(10.0, 20.0);
        let selection = Selection { number: held.number, phase: Phase::Dragging, made: true, anchor: Point::new(60.0, 25.0), focus: Point::new(110.0, 25.0) };
        held.pressed_at = Some((selection.number, Vector::ZERO));
        let scrolled = held.dragged(&selection, Vector::new(80.0, 0.0), origin);
        assert_eq!(scrolled, held.between(Point::new(50.0, 5.0), Point::new(180.0, 5.0)));
        // One that was not there as the button went down goes by how it is scrolled now.
        held.pressed_at = None;
        assert_ne!(held.dragged(&selection, Vector::new(80.0, 0.0), origin), scrolled);
    }

    #[test]
    fn an_empty_line_between_selected_ones_is_kept() {
        let mut held = state("");
        assert_eq!(selected(&mut held, Point::new(0.0, -10.0), Point::new(0.0, 100.0)).as_deref(), Some(""));
        let row = |y: f32, x: f32| Rectangle { x, y, width: 50.0, height: 20.0 };
        let mut gather = Gather::default();
        gather.add(row(0.0, 0.0), "a");
        gather.add(row(20.0, 0.0), "");
        gather.add(row(40.0, 0.0), "b");
        gather.add(row(80.0, 0.0), "c");
        gather.add(row(80.0, 60.0), "d");
        assert_eq!(gather.text, "a\n\nb\n\nc\td");
    }

    #[test]
    fn a_double_click_takes_the_word() {
        let word = |text: &'static str, at| {
            let (start, end) = word_at(text, at, false);
            &text[start..end]
        };
        assert_eq!(word("let foo_bar = 1", 6), "foo_bar");
        assert_eq!(word("今日はGatewayを使う", 0), "今日");
        assert_eq!(word("今日はGatewayを使う", "今日はGat".len()), "Gateway");
        assert_eq!(word("end", 3), "end");
        assert_eq!(word("", 0), "");
    }

    #[test]
    fn web_addresses_become_links_but_not_in_code() {
        let red = Color::from_rgb(1.0, 0.0, 0.0);
        let code = text::Highlight { background: Color::BLACK.into(), border: iced::Border::default() };
        let words = Words::Own(vec![
            Span::new("見て https://example.com/a"),
            Span::new("_b。"),
            Span { highlight: Some(code), ..Span::new("http://in.code") },
        ]);
        let linked = words.linked(red);
        let spans: Vec<_> = linked.spans().iter().map(|s| (s.text.as_ref(), s.link.as_deref())).collect();
        assert_eq!(
            spans,
            [("見て ", None), ("https://example.com/a_b", Some("https://example.com/a_b")), ("。", None), ("http://in.code", None)]
        );
    }
}

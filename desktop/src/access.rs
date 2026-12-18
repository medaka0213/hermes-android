//! What a screen reader is told (Android's TalkBack): the texts on screen, where each is, and
//! which of them are buttons or the fields typed in. iced has no accessibility of its own, so it is
//! read from the widgets: an operation walks them, and the parts that do not say what they are
//! (Markdown, buttons made of a touch area, the editor) are wrapped to say it.

use iced::advanced::widget::operation::{Outcome, Scrollable, TextInput};
use iced::advanced::widget::{Id, Operation, Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer};
use iced::{Element, Event, Length, Rectangle, Size, Task, Vector};

/// One thing to be read, and acted on by tapping its middle.
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub label: String,
    /// Left, top, width and height, in the window's logical pixels.
    pub bounds: [f32; 4],
    pub pressable: bool,
    pub editable: bool,
    /// The one chosen among its neighbours.
    pub selected: bool,
    /// A button that does nothing for now.
    pub disabled: bool,
}

/// What a button says of itself beyond the texts inside it.
#[derive(Debug, Clone, Default)]
pub struct Button {
    /// Read instead of those texts, for a button that shows only a sign.
    pub name: Option<&'static str>,
    pub selected: bool,
    pub disabled: bool,
}

/// What a wrapped part says it is.
#[derive(Debug, Clone)]
enum Mark {
    /// A button: the texts inside it are its name, unless it has one.
    Press(Button),
    /// A field, with its name and what is typed in it.
    Edit(String),
}

/// `content`, told to a reader as a button.
pub fn pressable<'a, Message: 'a, Theme: 'a, Renderer: iced::advanced::Renderer + 'a>(
    content: impl Into<Element<'a, Message, Theme, Renderer>>,
) -> Element<'a, Message, Theme, Renderer> {
    pressable_as(content, Button::default())
}

/// `content`, told to a reader as the chosen one of its neighbours, or not.
pub fn choice<'a, Message: 'a, Theme: 'a, Renderer: iced::advanced::Renderer + 'a>(
    content: impl Into<Element<'a, Message, Theme, Renderer>>,
    selected: bool,
) -> Element<'a, Message, Theme, Renderer> {
    pressable_as(
        content,
        Button {
            selected,
            ..Button::default()
        },
    )
}

/// `content`, told to a reader as a button with more to say than its texts.
pub fn pressable_as<'a, Message: 'a, Theme: 'a, Renderer: iced::advanced::Renderer + 'a>(
    content: impl Into<Element<'a, Message, Theme, Renderer>>,
    button: Button,
) -> Element<'a, Message, Theme, Renderer> {
    Element::new(Marked {
        content: content.into(),
        says: Says::Mark(Mark::Press(button)),
    })
}

/// `content`, a field told to a reader as `label`.
pub fn editable<'a, Message: 'a, Theme: 'a, Renderer: iced::advanced::Renderer + 'a>(
    content: impl Into<Element<'a, Message, Theme, Renderer>>,
    label: String,
) -> Element<'a, Message, Theme, Renderer> {
    Element::new(Marked {
        content: content.into(),
        says: Says::Mark(Mark::Edit(label)),
    })
}

/// `content`, whose words the widgets do not say themselves (rich text), read as `words`.
pub fn said<'a, Message: 'a, Theme: 'a, Renderer: iced::advanced::Renderer + 'a>(
    content: impl Into<Element<'a, Message, Theme, Renderer>>,
    words: String,
) -> Element<'a, Message, Theme, Renderer> {
    Element::new(Marked {
        content: content.into(),
        says: Says::Words(words),
    })
}

enum Says {
    Mark(Mark),
    Words(String),
}

struct Marked<'a, Message, Theme, Renderer> {
    content: Element<'a, Message, Theme, Renderer>,
    says: Says,
}

impl<Message, Theme, Renderer: iced::advanced::Renderer> Widget<Message, Theme, Renderer>
    for Marked<'_, Message, Theme, Renderer>
{
    fn tag(&self) -> tree::Tag {
        self.content.as_widget().tag()
    }

    fn state(&self) -> tree::State {
        self.content.as_widget().state()
    }

    fn children(&self) -> Vec<Tree> {
        self.content.as_widget().children()
    }

    fn diff(&self, tree: &mut Tree) {
        self.content.as_widget().diff(tree);
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content.as_widget_mut().layout(tree, renderer, limits)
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
        self.content
            .as_widget()
            .draw(tree, renderer, theme, style, layout, cursor, viewport);
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        match &self.says {
            Says::Mark(mark) => operation.custom(None, layout.bounds(), &mut mark.clone()),
            Says::Words(words) => operation.text(None, layout.bounds(), words),
        }
        self.content
            .as_widget_mut()
            .operate(tree, layout, renderer, operation);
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
        self.content.as_widget_mut().update(
            tree, event, layout, cursor, renderer, clipboard, shell, viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content
            .as_widget()
            .mouse_interaction(tree, layout, cursor, viewport, renderer)
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.content
            .as_widget_mut()
            .overlay(tree, layout, renderer, viewport, translation)
    }
}

/// Where the walk is: what is in view there, and how far scrolling has moved it.
#[derive(Debug, Clone, Copy)]
struct View {
    clip: Rectangle,
    shift: Vector,
}

/// Collects the screen's texts and marks.
#[derive(Debug)]
pub struct Reading {
    texts: Vec<(Rectangle, String)>,
    presses: Vec<(Rectangle, Button)>,
    fields: Vec<(Rectangle, String)>,
    views: Vec<View>,
    /// The view of what the next traversal goes into, after a scroller.
    entering: Option<View>,
}

impl Default for Reading {
    fn default() -> Self {
        let everywhere = Rectangle {
            x: -1e6,
            y: -1e6,
            width: 2e6,
            height: 2e6,
        };
        Self {
            texts: Vec::new(),
            presses: Vec::new(),
            fields: Vec::new(),
            views: vec![View {
                clip: everywhere,
                shift: Vector::ZERO,
            }],
            entering: None,
        }
    }
}

impl Reading {
    fn view(&self) -> View {
        self.views[self.views.len() - 1]
    }

    /// What of `bounds` is on screen.
    fn seen(&self, bounds: Rectangle) -> Option<Rectangle> {
        let view = self.view();
        let moved = Rectangle {
            x: bounds.x - view.shift.x,
            y: bounds.y - view.shift.y,
            ..bounds
        };
        moved
            .intersection(&view.clip)
            .filter(|r| r.width >= 1.0 && r.height >= 1.0)
    }

    /// The nodes: a button is one, named by all the texts inside it; a text outside every button
    /// is its own. Top to bottom as the widgets are walked.
    fn nodes(&self) -> Vec<Node> {
        let node = |bounds: Rectangle, label: String| Node {
            label,
            bounds: [bounds.x, bounds.y, bounds.width, bounds.height],
            pressable: false,
            editable: false,
            selected: false,
            disabled: false,
        };
        let mut nodes: Vec<Node> = Vec::new();
        let mut buttons: Vec<Option<usize>> = vec![None; self.presses.len()];
        for (bounds, words) in self
            .texts
            .iter()
            .filter(|(_, words)| !words.trim().is_empty())
        {
            let middle = bounds.center();
            // Inside a field, the words are the field's (its placeholder).
            if self.fields.iter().any(|(field, _)| field.contains(middle)) {
                continue;
            }
            // The smallest button around it.
            let around = self
                .presses
                .iter()
                .enumerate()
                .filter(|(_, (p, _))| p.contains(middle))
                .min_by(|(_, (a, _)), (_, (b, _))| {
                    (a.width * a.height).total_cmp(&(b.width * b.height))
                });
            match around {
                Some((index, (bounds, button))) => match buttons[index] {
                    Some(at) => {
                        if button.name.is_none() {
                            nodes[at].label.push_str("、");
                            nodes[at].label.push_str(words.trim());
                        }
                    }
                    None => {
                        buttons[index] = Some(nodes.len());
                        let label = button.name.unwrap_or(words.trim()).to_string();
                        nodes.push(Node {
                            pressable: true,
                            selected: button.selected,
                            disabled: button.disabled,
                            ..node(*bounds, label)
                        });
                    }
                },
                None => nodes.push(node(*bounds, words.trim().to_string())),
            }
        }
        for (bounds, label) in &self.fields {
            let at = nodes
                .iter()
                .position(|n| n.bounds[1] > bounds.y)
                .unwrap_or(nodes.len());
            nodes.insert(
                at,
                Node {
                    pressable: true,
                    editable: true,
                    ..node(*bounds, label.clone())
                },
            );
        }
        nodes
    }
}

impl Operation<Vec<Node>> for Reading {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<Vec<Node>>)) {
        let view = self.entering.take().unwrap_or_else(|| self.view());
        self.views.push(view);
        operate(self);
        self.views.pop();
    }

    fn scrollable(
        &mut self,
        _id: Option<&Id>,
        bounds: Rectangle,
        _content: Rectangle,
        translation: Vector,
        _state: &mut dyn Scrollable,
    ) {
        let outer = self.view();
        let clip = self.seen(bounds).unwrap_or_default();
        self.entering = Some(View {
            clip,
            shift: outer.shift + translation,
        });
    }

    fn text(&mut self, _id: Option<&Id>, bounds: Rectangle, words: &str) {
        if let Some(bounds) = self.seen(bounds) {
            self.texts.push((bounds, words.to_string()));
        }
    }

    fn text_input(&mut self, _id: Option<&Id>, bounds: Rectangle, state: &mut dyn TextInput) {
        // The value, or the placeholder while empty.
        if let Some(bounds) = self.seen(bounds) {
            self.fields.push((bounds, state.text().to_string()));
        }
    }

    fn custom(&mut self, _id: Option<&Id>, bounds: Rectangle, state: &mut dyn std::any::Any) {
        let (Some(mark), Some(bounds)) = (state.downcast_ref::<Mark>(), self.seen(bounds)) else {
            return;
        };
        match mark {
            Mark::Press(button) => self.presses.push((bounds, button.clone())),
            Mark::Edit(label) => self.fields.push((bounds, label.clone())),
        }
    }

    fn finish(&self) -> Outcome<Vec<Node>> {
        Outcome::Some(self.nodes())
    }
}

/// Reads what is on screen now.
pub fn read() -> Task<Vec<Node>> {
    iced::advanced::widget::operate(Reading::default())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rectangle(x: f32, y: f32, width: f32, height: f32) -> Rectangle {
        Rectangle {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn a_button_is_one_node_named_by_its_texts() {
        let mut reading = Reading::default();
        reading.custom(
            None,
            rectangle(0.0, 0.0, 100.0, 40.0),
            &mut Mark::Press(Button::default()),
        );
        reading.text(None, rectangle(5.0, 5.0, 50.0, 10.0), "会話の名前");
        reading.text(None, rectangle(5.0, 20.0, 50.0, 10.0), "3 件");
        reading.text(None, rectangle(5.0, 60.0, 50.0, 10.0), "ただの文");
        reading.custom(
            None,
            rectangle(0.0, 80.0, 100.0, 30.0),
            &mut Mark::Edit("入力欄".into()),
        );
        reading.text(None, rectangle(5.0, 85.0, 40.0, 10.0), "メッセージ");
        let nodes = reading.nodes();
        let read: Vec<_> = nodes
            .iter()
            .map(|n| (n.label.as_str(), n.pressable, n.editable))
            .collect();
        assert_eq!(
            read,
            [
                ("会話の名前、3 件", true, false),
                ("ただの文", false, false),
                ("入力欄", true, true)
            ]
        );
        assert_eq!(nodes[0].bounds, [0.0, 0.0, 100.0, 40.0]);
    }

    #[test]
    fn a_named_button_keeps_its_name_and_state() {
        let mut reading = Reading::default();
        let menu = Button {
            name: Some("会話の操作"),
            disabled: true,
            ..Button::default()
        };
        reading.custom(
            None,
            rectangle(0.0, 0.0, 40.0, 40.0),
            &mut Mark::Press(menu),
        );
        // The area it wraps says it is a button too.
        reading.custom(
            None,
            rectangle(0.0, 0.0, 40.0, 40.0),
            &mut Mark::Press(Button::default()),
        );
        reading.text(None, rectangle(10.0, 10.0, 10.0, 10.0), "…");
        let nodes = reading.nodes();
        assert_eq!(nodes.len(), 1);
        assert_eq!(
            (
                nodes[0].label.as_str(),
                nodes[0].disabled,
                nodes[0].selected
            ),
            ("会話の操作", true, false)
        );
    }

    #[test]
    fn what_is_scrolled_out_of_view_is_not_read() {
        struct Still;
        impl Scrollable for Still {
            fn snap_to(&mut self, _offset: iced::widget::scrollable::RelativeOffset<Option<f32>>) {}
            fn scroll_to(
                &mut self,
                _offset: iced::widget::scrollable::AbsoluteOffset<Option<f32>>,
            ) {
            }
            fn scroll_by(
                &mut self,
                _offset: iced::widget::scrollable::AbsoluteOffset,
                _bounds: Rectangle,
                _content: Rectangle,
            ) {
            }
        }
        let mut reading = Reading::default();
        let view = rectangle(0.0, 0.0, 100.0, 100.0);
        reading.scrollable(None, view, view, Vector::new(0.0, 200.0), &mut Still);
        reading.traverse(&mut |inner| {
            inner.text(None, rectangle(0.0, 10.0, 50.0, 10.0), "上に流れた行");
            inner.text(None, rectangle(0.0, 250.0, 50.0, 10.0), "見えている行");
        });
        let nodes = reading.nodes();
        assert_eq!(nodes.len(), 1);
        assert_eq!(
            (nodes[0].label.as_str(), nodes[0].bounds[1]),
            ("見えている行", 50.0)
        );
    }
}

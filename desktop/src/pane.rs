//! What the mouse does around the list: dragging its edge, and asking for a menu where it is.

use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer};
use iced::{Border, Element, Event, Length, Point, Rectangle, Size, Vector};

/// How wide the edge is to the mouse; the line drawn in it is thinner.
const GRIP: f32 = 6.0;

/// The edge between two panes. `drag` is given how far across the window it is dragged, `done` is
/// sent as it is let go, and `reset` on a double click.
pub fn divider<'a, Message: Clone + 'a, Renderer: renderer::Renderer + 'a>(
    drag: impl Fn(f32) -> Message + 'a,
    done: Message,
    reset: Message,
) -> Element<'a, Message, iced::Theme, Renderer> {
    Element::new(Divider { drag: Box::new(drag), done, reset })
}

struct Divider<'a, Message> {
    drag: Box<dyn Fn(f32) -> Message + 'a>,
    done: Message,
    reset: Message,
}

#[derive(Default)]
struct Drag {
    /// Where in the grip it is held.
    held: Option<f32>,
    last: Option<mouse::Click>,
}

impl<Message: Clone, Renderer: renderer::Renderer> Widget<Message, iced::Theme, Renderer> for Divider<'_, Message> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(GRIP), Length::Fill)
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Drag>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Drag::default())
    }

    fn layout(&mut self, _tree: &mut Tree, _renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        layout::atomic(limits, GRIP, Length::Fill)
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
        let state = tree.state.downcast_mut::<Drag>();
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let Some(at) = cursor.position_over(layout.bounds()) else { return };
                let click = mouse::Click::new(at, mouse::Button::Left, state.last);
                state.last = Some(click);
                if click.kind() == mouse::click::Kind::Double {
                    state.held = None;
                    shell.publish(self.reset.clone());
                } else {
                    state.held = Some(at.x - layout.bounds().x);
                }
                shell.capture_event();
                shell.request_redraw();
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                if let Some(held) = state.held {
                    shell.publish((self.drag)(position.x - held));
                    shell.capture_event();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if state.held.take().is_some() {
                    shell.publish(self.done.clone());
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            _ => {}
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &iced::Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        let held = tree.state.downcast_ref::<Drag>().held.is_some();
        let bounds = layout.bounds();
        let background = theme.extended_palette().background;
        let (width, pair) = if held || cursor.is_over(bounds) { (3.0, background.stronger) } else { (1.0, background.strong) };
        let line = Rectangle { x: bounds.x + (bounds.width - width) / 2.0, width, ..bounds };
        renderer.fill_quad(renderer::Quad { bounds: line, border: Border::default(), ..renderer::Quad::default() }, pair.color);
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        let held = tree.state.downcast_ref::<Drag>().held.is_some();
        if held || cursor.is_over(layout.bounds()) { mouse::Interaction::ResizingHorizontally } else { mouse::Interaction::default() }
    }
}

/// `content`, and where in the window its right button was pressed. What is in it hears of the
/// press first, and says what it was on; a scroller around that has moved the pointer for it.
pub fn right_press_at<'a, Message: 'a, Theme: 'a, Renderer: renderer::Renderer + 'a>(
    content: impl Into<Element<'a, Message, Theme, Renderer>>,
    message: impl Fn(Point) -> Message + 'a,
) -> Element<'a, Message, Theme, Renderer> {
    Element::new(RightPress { content: content.into(), message: Box::new(message) })
}

struct RightPress<'a, Message, Theme, Renderer> {
    content: Element<'a, Message, Theme, Renderer>,
    message: Box<dyn Fn(Point) -> Message + 'a>,
}

impl<Message, Theme, Renderer: renderer::Renderer> Widget<Message, Theme, Renderer> for RightPress<'_, Message, Theme, Renderer> {
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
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
        self.content.as_widget_mut().update(&mut tree.children[0], event, layout, cursor, renderer, clipboard, shell, viewport);
        if let Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)) = event {
            if let Some(at) = cursor.position().filter(|_| cursor.is_over(layout.bounds())) {
                shell.publish((self.message)(at));
            }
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

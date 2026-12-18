//! Touch scrolling through code blocks and tables, and what a long press acts on.
//!
//! iced's Markdown puts code blocks and tables in sideways scrollers. By touch, the innermost
//! scroller takes every drag that starts on it and passes none of it on, so a conversation full
//! of code could not be scrolled by dragging on the code. [`lock_direction`] keeps a touch from
//! such a scroller until the finger has gone [`SLOP`] one way: sideways, the scroller gets it;
//! up or down, the conversation does.
//!
//! [`on_hold`] names what a long press on its content does, as the finger lands; whether the
//! touch becomes a long press is decided by the app, which follows the finger.
//!
//! [`tap_as_click`] gives its content a finger landing and lifting as a mouse click: iced's rich
//! text, where Markdown links are, answers only the mouse.

use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer};
use iced::{Element, Event, Length, Point, Rectangle, Size, Vector, touch};

/// How far a finger goes before its direction is decided.
pub const SLOP: f32 = 10.0;

/// `content` gets a touch only once it has gone sideways (see the module's documentation).
pub fn lock_direction<'a, Message: 'a, Theme: 'a, Renderer: iced::advanced::Renderer + 'a>(
    content: impl Into<Element<'a, Message, Theme, Renderer>>,
) -> Element<'a, Message, Theme, Renderer> {
    Element::new(DirectionLock {
        content: content.into(),
    })
}

struct DirectionLock<'a, Message, Theme, Renderer> {
    content: Element<'a, Message, Theme, Renderer>,
}

/// The touch on this widget, if any.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
enum Lock {
    #[default]
    Idle,
    /// Pressed here at this point; held back until it moves `SLOP`.
    Undecided(Point),
    /// Going sideways: passed on.
    Sideways,
    /// Going up or down: kept from `content` until it lifts.
    Along,
}

impl<Message, Theme, Renderer: iced::advanced::Renderer> Widget<Message, Theme, Renderer>
    for DirectionLock<'_, Message, Theme, Renderer>
{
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
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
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
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Lock>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Lock::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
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
        let Event::Touch(touch_event) = event else {
            self.content.as_widget_mut().update(
                &mut tree.children[0],
                event,
                layout,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
            return;
        };
        let lock = *tree.state.downcast_ref::<Lock>();
        let (next, pass) = decide(
            lock,
            touch_event,
            cursor.position_over(layout.bounds()),
            cursor.position(),
        );
        *tree.state.downcast_mut::<Lock>() = next;
        let content = &mut tree.children[0];
        match pass {
            Pass::Nothing => {}
            Pass::Event => {
                self.content.as_widget_mut().update(
                    content, event, layout, cursor, renderer, clipboard, shell, viewport,
                );
                shell.capture_event();
            }
            // The press it was held back from, where the finger is now, then the move.
            Pass::PressThenEvent(id, position) => {
                let press = Event::Touch(touch::Event::FingerPressed { id, position });
                let widget = self.content.as_widget_mut();
                widget.update(
                    content, &press, layout, cursor, renderer, clipboard, shell, viewport,
                );
                widget.update(
                    content, event, layout, cursor, renderer, clipboard, shell, viewport,
                );
                shell.capture_event();
            }
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

/// `content` (Markdown, or a text editor), which also gets a finger landing on it and lifting as
/// a mouse button going down and up, so a tap on a link follows it and a tap on an editor
/// focuses it. Only the messages of that come out: the touch itself is not taken, and still
/// scrolls what is around it.
pub fn tap_as_click<'a, Message: 'a, Theme: 'a, Renderer: iced::advanced::Renderer + 'a>(
    content: impl Into<Element<'a, Message, Theme, Renderer>>,
) -> Element<'a, Message, Theme, Renderer> {
    Element::new(TapAsClick {
        content: content.into(),
    })
}

struct TapAsClick<'a, Message, Theme, Renderer> {
    content: Element<'a, Message, Theme, Renderer>,
}

/// Where a press at `at` lands in `bounds`, or nowhere. The cursor that comes with a batch of
/// events is where the batch ended, so a finger that came down just inside and has slid less than
/// a tap allows still pressed inside. (The touch's own position would not do: unlike the cursor,
/// it is not moved by the scrolling around the widget.)
fn pressed_at(bounds: Rectangle, at: Point) -> Option<Point> {
    let near = at.x >= bounds.x - SLOP
        && at.x <= bounds.x + bounds.width + SLOP
        && at.y >= bounds.y - SLOP
        && at.y <= bounds.y + bounds.height + SLOP;
    near.then(|| {
        let x =
            at.x.clamp(bounds.x, bounds.x + (bounds.width - 1.0).max(0.0));
        let y =
            at.y.clamp(bounds.y, bounds.y + (bounds.height - 1.0).max(0.0));
        Point::new(x, y)
    })
}

/// The mouse event a touch event stands for.
fn click_of(event: &Event) -> Option<Event> {
    let button = mouse::Button::Left;
    match event {
        Event::Touch(touch::Event::FingerPressed { .. }) => {
            Some(Event::Mouse(mouse::Event::ButtonPressed(button)))
        }
        Event::Touch(touch::Event::FingerLifted { .. }) => {
            Some(Event::Mouse(mouse::Event::ButtonReleased(button)))
        }
        _ => None,
    }
}

impl<Message, Theme, Renderer: iced::advanced::Renderer> Widget<Message, Theme, Renderer>
    for TapAsClick<'_, Message, Theme, Renderer>
{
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
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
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
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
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
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        if matches!(event, Event::Touch(touch::Event::FingerLost { .. })) {
            // A cancelled touch ends the press it began without a click: the release goes with
            // the cursor nowhere, and what it says is dropped.
            let release = Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
            let mut dropped = Vec::new();
            let mut local = Shell::new(&mut dropped);
            let nowhere = mouse::Cursor::Unavailable;
            self.content.as_widget_mut().update(
                &mut tree.children[0],
                &release,
                layout,
                nowhere,
                renderer,
                clipboard,
                &mut local,
                viewport,
            );
            return;
        }
        let Some(click) = click_of(event) else { return };
        // A press elsewhere would take the focus from a field, and hide the keyboard under it;
        // a release is passed wherever it is, to end what a press began.
        let mut cursor = cursor;
        if matches!(click, Event::Mouse(mouse::Event::ButtonPressed(_))) {
            let Some(at) = cursor
                .position()
                .and_then(|at| pressed_at(layout.bounds(), at))
            else {
                return;
            };
            cursor = mouse::Cursor::Available(at);
        }
        let mut messages = Vec::new();
        let mut local = Shell::new(&mut messages);
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            &click,
            layout,
            cursor,
            renderer,
            clipboard,
            &mut local,
            viewport,
        );
        for message in messages {
            shell.publish(message);
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

/// `content`, which publishes `message` when a finger lands on it. The touch still goes on to
/// whatever is under it (a scroller, a control), unlike with `mouse_area`'s `on_press`.
pub fn on_hold<'a, Message: Clone + 'a, Theme: 'a, Renderer: iced::advanced::Renderer + 'a>(
    content: impl Into<Element<'a, Message, Theme, Renderer>>,
    message: Message,
) -> Element<'a, Message, Theme, Renderer> {
    Element::new(Hold {
        content: content.into(),
        message,
    })
}

struct Hold<'a, Message, Theme, Renderer> {
    content: Element<'a, Message, Theme, Renderer>,
    message: Message,
}

impl<Message: Clone, Theme, Renderer: iced::advanced::Renderer> Widget<Message, Theme, Renderer>
    for Hold<'_, Message, Theme, Renderer>
{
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
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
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
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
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
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        // Not captured: a drag that starts here still scrolls.
        if matches!(event, Event::Touch(touch::Event::FingerPressed { .. }))
            && cursor.is_over(layout.bounds())
        {
            shell.publish(self.message.clone());
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

/// What reaches the content of a [`DirectionLock`].
#[derive(Debug, Clone, Copy, PartialEq)]
enum Pass {
    Nothing,
    Event,
    PressThenEvent(touch::Finger, Point),
}

/// The next state, and what of `event` to pass on. `over` is the finger if it is on the widget,
/// `at` wherever it is.
fn decide(
    lock: Lock,
    event: &touch::Event,
    over: Option<Point>,
    at: Option<Point>,
) -> (Lock, Pass) {
    match (lock, event) {
        (_, touch::Event::FingerPressed { .. }) => {
            (over.map_or(Lock::Idle, Lock::Undecided), Pass::Nothing)
        }
        (Lock::Undecided(start), touch::Event::FingerMoved { id, .. }) => {
            let Some(at) = at else {
                return (lock, Pass::Nothing);
            };
            let moved = at - start;
            if moved.x.abs().max(moved.y.abs()) < SLOP {
                (lock, Pass::Nothing)
            } else if moved.x.abs() > moved.y.abs() {
                (Lock::Sideways, Pass::PressThenEvent(*id, at))
            } else {
                (Lock::Along, Pass::Nothing)
            }
        }
        (Lock::Sideways, touch::Event::FingerMoved { .. }) => (lock, Pass::Event),
        (Lock::Sideways, touch::Event::FingerLifted { .. } | touch::Event::FingerLost { .. }) => {
            (Lock::Idle, Pass::Event)
        }
        (_, touch::Event::FingerLifted { .. } | touch::Event::FingerLost { .. }) => {
            (Lock::Idle, Pass::Nothing)
        }
        (_, touch::Event::FingerMoved { .. }) => (lock, Pass::Nothing),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const F: touch::Finger = touch::Finger(0);

    fn moved(x: f32, y: f32) -> touch::Event {
        touch::Event::FingerMoved {
            id: F,
            position: Point::new(x, y),
        }
    }

    fn step(lock: Lock, event: touch::Event, at: Point) -> (Lock, Pass) {
        decide(lock, &event, Some(at), Some(at))
    }

    #[test]
    fn a_press_is_held_back_until_the_finger_shows_a_direction() {
        let start = Point::new(100.0, 100.0);
        let (lock, pass) = step(
            Lock::Idle,
            touch::Event::FingerPressed {
                id: F,
                position: start,
            },
            start,
        );
        assert_eq!((lock, pass), (Lock::Undecided(start), Pass::Nothing));
        // Within the slop: still undecided, nothing passed.
        let (lock, pass) = step(lock, moved(104.0, 103.0), Point::new(104.0, 103.0));
        assert_eq!((lock, pass), (Lock::Undecided(start), Pass::Nothing));

        // Sideways: the press, then everything until the lift.
        let (side, pass) = step(lock, moved(120.0, 104.0), Point::new(120.0, 104.0));
        assert_eq!(
            (side, pass),
            (
                Lock::Sideways,
                Pass::PressThenEvent(F, Point::new(120.0, 104.0))
            )
        );
        assert_eq!(
            step(side, moved(140.0, 150.0), Point::new(140.0, 150.0)),
            (Lock::Sideways, Pass::Event)
        );
        let lift = touch::Event::FingerLifted {
            id: F,
            position: Point::new(140.0, 150.0),
        };
        assert_eq!(
            step(side, lift, Point::new(140.0, 150.0)),
            (Lock::Idle, Pass::Event)
        );

        // Up or down: nothing at all, even when it later goes sideways.
        let (along, pass) = step(lock, moved(103.0, 130.0), Point::new(103.0, 130.0));
        assert_eq!((along, pass), (Lock::Along, Pass::Nothing));
        assert_eq!(
            step(along, moved(200.0, 130.0), Point::new(200.0, 130.0)),
            (Lock::Along, Pass::Nothing)
        );
        assert_eq!(
            step(along, lift, Point::new(200.0, 130.0)),
            (Lock::Idle, Pass::Nothing)
        );
    }

    #[test]
    fn a_press_elsewhere_is_not_followed() {
        let press = touch::Event::FingerPressed {
            id: F,
            position: Point::ORIGIN,
        };
        assert_eq!(
            decide(Lock::Idle, &press, None, Some(Point::ORIGIN)),
            (Lock::Idle, Pass::Nothing)
        );
        assert_eq!(
            decide(
                Lock::Idle,
                &moved(50.0, 0.0),
                None,
                Some(Point::new(50.0, 0.0))
            ),
            (Lock::Idle, Pass::Nothing)
        );
    }

    #[test]
    fn a_press_just_past_the_edge_by_the_batch_s_end_is_still_a_press_inside() {
        let field = Rectangle {
            x: 10.0,
            y: 10.0,
            width: 100.0,
            height: 40.0,
        };
        assert_eq!(
            pressed_at(field, Point::new(50.0, 30.0)),
            Some(Point::new(50.0, 30.0))
        );
        assert_eq!(
            pressed_at(field, Point::new(50.0, 52.0)),
            Some(Point::new(50.0, 49.0))
        );
        assert_eq!(pressed_at(field, Point::new(50.0, 80.0)), None);
    }
}

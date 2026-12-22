//! The window itself: where it was left, how large the text in it is, and its keyboard shortcuts.

use iced::advanced::widget::Id;

use super::*;

/// Text sizes to choose from, as a multiple of the normal one.
pub(super) const SCALES: [f32; 8] = [0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0];
/// Smaller than this a window was being minimized or is not one that was left by hand.
const SMALLEST: Size = Size::new(320.0, 240.0);

/// Where the window was left, its size in the units the system measures windows in (not the text's).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    pub size: Size,
    /// In pixels, which are the same on every screen, and how many of them the one it was on counts
    /// to a unit. None where it was never told.
    pub at: Option<(Point, f32)>,
    pub maximized: bool,
}

/// What a key asks for, wherever the focus is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shortcut {
    NewChat,
    /// To the list's search field.
    Search,
    Models,
    /// To the composer.
    Compose,
    Settings,
    Larger,
    Smaller,
    NormalSize,
    Reload,
    /// The conversation above or below the one shown.
    Previous,
    Next,
}

/// The shortcuts and what they do, for the settings.
pub(super) const SHORTCUTS: [(&str, &str); 13] = [
    ("Ctrl+N", "新しい会話"),
    ("Ctrl+K", "会話を検索"),
    ("Ctrl+M", "モデルを選択"),
    ("Ctrl+L", "入力欄へ移動"),
    ("Ctrl+,", "設定"),
    ("Ctrl++ / Ctrl+-", "文字を大きく / 小さく"),
    ("Ctrl+0", "文字を標準の大きさに"),
    ("Alt+↑ / Alt+↓", "前 / 次の会話"),
    ("F5", "一覧を更新"),
    ("Enter / Shift+Enter", "送信 / 改行"),
    ("Ctrl+C", "会話で選択した文字をコピー"),
    ("Tab", "次の入力欄へ"),
    ("Esc", "閉じる・戻る"),
];

/// The shortcut a key press is, if any.
pub(super) fn shortcut(
    key: &keyboard::Key,
    modified: &keyboard::Key,
    physical: keyboard::key::Physical,
    modifiers: keyboard::Modifiers,
) -> Option<Shortcut> {
    use keyboard::key::Named;
    if let keyboard::Key::Named(named) = key {
        return match named {
            Named::F5 if modifiers.is_empty() => Some(Shortcut::Reload),
            Named::ArrowUp if modifiers == keyboard::Modifiers::ALT => Some(Shortcut::Previous),
            Named::ArrowDown if modifiers == keyboard::Modifiers::ALT => Some(Shortcut::Next),
            _ => None,
        };
    }
    // AltGr is Ctrl+Alt: it types a character.
    if !modifiers.command() || modifiers.alt() {
        return None;
    }
    // `+` is typed with Shift on some keyboards, and is the unshifted `=` or `;` key on others.
    if let keyboard::Key::Character(typed) = modified {
        match typed.as_str() {
            "+" => return Some(Shortcut::Larger),
            "-" => return Some(Shortcut::Smaller),
            _ => {}
        }
    }
    match key.to_latin(physical)?.to_ascii_lowercase() {
        '=' | '+' => Some(Shortcut::Larger),
        '-' => Some(Shortcut::Smaller),
        '0' => Some(Shortcut::NormalSize),
        _ if modifiers.shift() => None,
        'n' => Some(Shortcut::NewChat),
        'k' | 'f' => Some(Shortcut::Search),
        'm' => Some(Shortcut::Models),
        'l' => Some(Shortcut::Compose),
        ',' => Some(Shortcut::Settings),
        _ => None,
    }
}

pub(super) fn search_id() -> Id {
    Id::new("search")
}

/// The sign-in form's fields.
pub(super) fn field_id(field: &'static str) -> Id {
    Id::new(field)
}

impl App {
    /// How much larger than the system's everything is drawn.
    pub fn scale(&self) -> f32 {
        self.settings.scale
    }

    /// Everything drawn `scale` times its normal size, from now on.
    pub(super) fn set_scale(&mut self, scale: f32) -> Task<Msg> {
        let scale = scale.clamp(SCALES[0], SCALES[SCALES.len() - 1]);
        let before = std::mem::replace(&mut self.settings.scale, scale);
        if (before - scale).abs() < 0.001 {
            return Task::none();
        }
        // The window keeps its size, so what fits in it changes.
        let was_narrow = self.narrow();
        let ratio = before / scale;
        self.width *= ratio;
        self.height *= ratio;
        self.settings.keep();
        self.read_insets();
        // Rows keep their heights in the text's own units, unless they wrap elsewhere, which
        // measuring them again tells.
        self.restore(self.reappearing(was_narrow))
    }

    /// The next larger or smaller of [`SCALES`].
    pub(super) fn step_scale(&mut self, larger: bool) -> Task<Msg> {
        let now = self.settings.scale;
        let next = if larger {
            SCALES.iter().copied().find(|s| *s > now + 0.01)
        } else {
            SCALES.iter().rev().copied().find(|s| *s < now - 0.01)
        };
        next.map_or_else(Task::none, |scale| self.set_scale(scale))
    }

    /// The window was resized, or moved to `at`: it is remembered as it is now, once it is known
    /// whether it is maximized, whose size is the screen's and not one to go back to.
    pub(super) fn ask_place(&self, at: Option<Point>) -> Task<Msg> {
        if self.opts.touch || self.opts.settings.is_none() {
            return Task::none();
        }
        let scale = self.settings.scale;
        let size = Size::new(self.width * scale, self.height * scale);
        window::latest().and_then(move |id| {
            window::is_maximized(id).then(move |maximized| {
                window::scale_factor(id).map(move |density| {
                    // The event has it in the units of the screen the window is on.
                    let at = at.map(|at| (Point::new(at.x * scale * density, at.y * scale * density), density));
                    Msg::Placed(Place { size, at, maximized })
                })
            })
        })
    }

    pub(super) fn placed(&mut self, now: Place) {
        let Place { size, at, maximized } = now;
        // A minimized window is far off the screen, or has no size.
        let minimized = size.width < SMALLEST.width || size.height < SMALLEST.height || at.is_some_and(|(p, _)| p.x < -30_000.0 || p.y < -30_000.0);
        if minimized {
            return;
        }
        let place = self.settings.place.get_or_insert(now);
        place.maximized = maximized;
        if !maximized {
            (place.size, place.at) = (size, at.or(place.at));
        }
    }

    /// A narrow window shows the conversation chosen instead of the list.
    fn show_thread(&mut self) -> Task<Msg> {
        match self.selected.clone() {
            Some(id) if self.narrow() && !self.thread_in_front() => self.select(id),
            _ => Task::none(),
        }
    }

    pub(super) fn on_shortcut(&mut self, shortcut: Shortcut) -> Task<Msg> {
        // Before a sign-in there is only the text to size.
        let online = !self.signing_in();
        match shortcut {
            Shortcut::Larger => return self.step_scale(true),
            Shortcut::Smaller => return self.step_scale(false),
            Shortcut::NormalSize => return self.set_scale(1.0),
            _ if !online => {}
            Shortcut::NewChat => {
                let made = self.new_chat();
                return Task::batch([made, self.focus_composer()]);
            }
            Shortcut::Search => {
                if self.narrow() {
                    self.pane = Pane::List;
                }
                self.settings.shown = false;
                self.close_actions();
                return Task::batch([self.list_update(list::ListMsg::Tab(list::Tab::Chats)), operation::focus(search_id())]);
            }
            Shortcut::Models => {
                let hidden = self.narrow() && !self.thread_in_front();
                let shown = self.show_thread();
                if matches!(self.chat.picker, controls::Picker::Models(_)) {
                    if hidden {
                        return shown;
                    }
                    self.close_picker();
                    return self.focus_composer();
                }
                if self.chat.live.is_some() {
                    self.chat.controls_open = true;
                    return Task::batch([shown, self.on_control(controls::ControlMsg::Models)]);
                }
                return shown;
            }
            Shortcut::Compose => {
                let shown = self.show_thread();
                return Task::batch([shown, self.focus_composer()]);
            }
            Shortcut::Settings => {
                let msg = if self.settings.shown { settings::SettingsMsg::Hide } else { settings::SettingsMsg::Show };
                if self.narrow() {
                    self.pane = Pane::List;
                }
                return self.settings_update(msg);
            }
            Shortcut::Reload => self.read_list(),
            Shortcut::Previous => return self.select_beside(-1),
            Shortcut::Next => return self.select_beside(1),
        }
        Task::none()
    }

    /// Escape in a field, which only took the focus from it: closes what is open around it, but
    /// does not go back as it does outside of one.
    pub(super) fn escape(&mut self) -> Task<Msg> {
        if self.close_offers() || self.close_picker() || self.close_menu() || self.close_selection() || self.close_panel() {
            return self.focus_composer();
        }
        if crate::select::clear() {
            self.held_rows = None;
        }
        Task::none()
    }

    /// To the first empty field of the sign-in form.
    pub(super) fn focus_sign_in(&self) -> Task<Msg> {
        if self.opts.touch || !self.signing_in() {
            return Task::none();
        }
        let field = match () {
            () if self.url_input.is_empty() => "url",
            () if self.user_input.is_empty() => "user",
            () => "password",
        };
        operation::focus(field_id(field))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keyboard::key::{Code, Named, Physical};
    use keyboard::{Key, Modifiers};

    fn press(key: Key, modified: Key, code: Code, modifiers: Modifiers) -> Option<Shortcut> {
        shortcut(&key, &modified, Physical::Code(code), modifiers)
    }

    fn letter(c: &str) -> Key {
        Key::Character(c.into())
    }

    #[test]
    fn escape_drops_what_was_selected_before_it_goes_back() {
        let mut app = App::new(Options::default(), std::time::Instant::now()).0;
        for escape in [Msg::Escape, Msg::Back] {
            crate::select::make();
            app.held_rows = Some(Default::default());
            let _ = app.update(escape);
            assert!(app.held_rows.is_none());
            assert!(!crate::select::clear(), "nothing is left selected");
        }
    }

    #[test]
    fn keys_are_shortcuts_only_with_their_modifier() {
        let n = |modifiers| press(letter("n"), letter("n"), Code::KeyN, modifiers);
        assert_eq!(n(Modifiers::COMMAND), Some(Shortcut::NewChat));
        assert_eq!(n(Modifiers::empty()), None);
        assert_eq!(n(Modifiers::COMMAND | Modifiers::ALT), None, "AltGr types");
        // Typing kana, the key is still the one with N on it.
        assert_eq!(press(letter("み"), letter("み"), Code::KeyN, Modifiers::COMMAND), Some(Shortcut::NewChat));
        // A Japanese keyboard's `+` is Shift and `;`.
        assert_eq!(press(letter(";"), letter("+"), Code::Semicolon, Modifiers::COMMAND | Modifiers::SHIFT), Some(Shortcut::Larger));
        assert_eq!(press(letter("="), letter("="), Code::Equal, Modifiers::COMMAND), Some(Shortcut::Larger));
        assert_eq!(press(Key::Named(Named::ArrowDown), Key::Named(Named::ArrowDown), Code::ArrowDown, Modifiers::ALT), Some(Shortcut::Next));
        assert_eq!(press(Key::Named(Named::ArrowDown), Key::Named(Named::ArrowDown), Code::ArrowDown, Modifiers::empty()), None);
    }

    #[test]
    fn larger_text_leaves_less_room_and_the_window_is_remembered_in_its_own_units() {
        let dir = std::env::temp_dir().join(format!("hermes-frame-{}", std::process::id()));
        let path = dir.join("settings.json");
        let mut app = App::new(Options { settings: Some(path.clone()), ..Options::default() }, Instant::now()).0;
        let _ = app.update(Msg::Resized(Size::new(1000.0, 800.0)));
        let (size, at) = (Size::new(1000.0, 800.0), Some((Point::new(75.0, 90.0), 1.5)));
        app.placed(Place { size, at, maximized: false });
        let _ = app.set_scale(2.0);
        assert!(app.narrow(), "half the room");
        // Resized only: it is where it was.
        app.placed(Place { size, at: None, maximized: false });
        assert_eq!(app.settings.place, Some(Place { size, at, maximized: false }));
        // Maximized or minimized, it is not resized for the next start.
        app.placed(Place { size: Size::new(1920.0, 1080.0), at: Some((Point::ORIGIN, 1.0)), maximized: true });
        app.placed(Place { size, at: Some((Point::new(-32_000.0, -32_000.0), 1.0)), maximized: false });
        app.settings.keep();
        let kept = settings::Settings::load(Some(path), false);
        assert_eq!(kept.place, Some(Place { size, at, maximized: true }));
        assert_eq!(kept.scale, 2.0);
        let _ = std::fs::remove_dir_all(dir);
    }
}

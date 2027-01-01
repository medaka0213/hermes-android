//! What the reader sets, shown in the list's place: the theme, the size of the text, and
//! notifications. How the window and the list were left is kept with them.
//!
//! The themes are the Android client's: Field Instrument (light) and Olympus Dark. Either one, or
//! whichever the system uses.

use std::path::PathBuf;
use std::sync::LazyLock;

use iced::theme::palette::{Background, Extended, Pair, Secondary};
use iced::theme::{Mode, Palette};
use iced::widget::{column, row, text};
use iced::{Color, color};
use serde_json::{Value, json};

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeChoice {
    const ALL: [(Self, &'static str, &'static str); 3] =
        [(Self::System, "system", "システム"), (Self::Light, "light", "ライト"), (Self::Dark, "dark", "ダーク")];

    fn stored(self) -> &'static str {
        Self::ALL.iter().find(|(c, ..)| *c == self).map_or("system", |(_, name, _)| name)
    }

    fn from_stored(name: &str) -> Self {
        Self::ALL.iter().find(|(_, stored, _)| *stored == name).map_or(Self::System, |(choice, ..)| *choice)
    }
}

#[derive(Debug, Clone)]
pub enum SettingsMsg {
    Show,
    Hide,
    Theme(ThemeChoice),
    /// How large everything is drawn.
    Scale(f32),
    /// Whether the desktop is told of a finished turn or a question.
    Announce(bool),
}

fn rgb(hex: u32) -> Color {
    let [_, r, g, b] = hex.to_be_bytes();
    Color::from_rgb8(r, g, b)
}

/// A theme of the Android client's colours. `surfaces` are its backgrounds from the faintest to the
/// strongest, which iced would otherwise derive (and tint) from the page's colour; `ink` is the
/// fainter text.
fn instrument(name: &'static str, palette: Palette, surfaces: [Color; 7], ink: [u32; 3]) -> Theme {
    Theme::custom_with_fn(name, palette, move |palette| {
        let mut extended = Extended::generate(palette);
        let pair = |color| Pair::new(color, palette.text);
        let [weakest, weaker, weak, neutral, strong, stronger, strongest] = surfaces.map(pair);
        let base = extended.background.base;
        extended.background = Background { base, weakest, weaker, weak, neutral, strong, stronger, strongest };
        let [base, weak, strong] = ink.map(|hex| pair(rgb(hex)));
        extended.secondary = Secondary { base, weak, strong };
        extended
    })
}

static FIELD_INSTRUMENT: LazyLock<Theme> = LazyLock::new(|| {
    let palette = Palette {
        background: color!(0xF7F8F6),
        text: color!(0x0E0F10),
        primary: color!(0x0E0F10),
        success: color!(0x0B8A55),
        warning: color!(0xC2410C),
        danger: color!(0x9C290B),
    };
    let surfaces = [0xF4F5F2, 0xEFEFED, 0xECEEEB, 0xE6E8E4, 0xD4D7D1, 0xBDC1BB, 0x8E938C];
    instrument("Field Instrument", palette, surfaces.map(rgb), [0x4D514B, 0x757A73, 0x3A3D38])
});

static OLYMPUS_DARK: LazyLock<Theme> = LazyLock::new(|| {
    let palette = Palette {
        background: color!(0x081E1E),
        text: color!(0xF5EDE0),
        primary: color!(0x155E54),
        success: color!(0x34D399),
        warning: color!(0xF2643A),
        danger: color!(0xFFB39B),
    };
    let surfaces = [0x061919, 0x0A2323, 0x0D2929, 0x0E2D2D, 0x1F4242, 0x295454, 0x3A6B6B];
    instrument("Olympus Dark", palette, surfaces.map(rgb), [0xA9BEBC, 0x7C9694, 0xB3C7C5])
});

#[derive(Debug)]
pub(super) struct Settings {
    /// The settings are in the list's place.
    pub shown: bool,
    /// The theme chosen, which is kept.
    choice: ThemeChoice,
    /// The command line asked for the dark theme: for this run only, until one is chosen.
    forced_dark: bool,
    system_dark: bool,
    /// How the system's bars were last told to look.
    bars: Option<bool>,
    /// How much larger than normal everything is drawn.
    pub scale: f32,
    /// The width of the list beside the conversation.
    pub sidebar: f32,
    /// The desktop is told of a finished turn or a question in a conversation not on screen.
    pub announce: bool,
    /// Check for newer releases automatically at startup.
    pub check_updates: bool,
    /// Where the window was left.
    pub place: Option<Place>,
    path: Option<PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            shown: false,
            choice: ThemeChoice::default(),
            forced_dark: false,
            system_dark: false,
            bars: None,
            scale: 1.0,
            sidebar: SIDEBAR_WIDTH,
            announce: true,
            check_updates: true,
            place: None,
            path: None,
        }
    }
}

fn number(value: &Value, key: &str) -> Option<f32> {
    value.get(key).and_then(Value::as_f64).map(|n| n as f32).filter(|n| n.is_finite())
}

fn read(path: &std::path::Path) -> Option<Value> {
    serde_json::from_slice::<Value>(&std::fs::read(path).ok()?).ok().filter(Value::is_object)
}

fn place(kept: &Value) -> Option<Place> {
    let window = kept.get("window")?;
    let size = Size::new(number(window, "w")?, number(window, "h")?);
    let sane = |n: f32| (200.0..=20_000.0).contains(&n);
    let density = number(window, "density").filter(|d| (0.25..=16.0).contains(d)).unwrap_or(1.0);
    (sane(size.width) && sane(size.height)).then(|| Place {
        size,
        at: number(window, "x").zip(number(window, "y")).map(|(x, y)| (Point::new(x, y), density)),
        maximized: window.get("maximized").and_then(Value::as_bool).unwrap_or(false),
    })
}

/// Where the window was left, as kept in `path`: read before there is a window.
pub fn kept_place(path: &std::path::Path) -> Option<Place> {
    place(&read(path)?)
}

/// How large everything is drawn, as kept in `path`.
pub fn kept_scale(path: &std::path::Path) -> f32 {
    read(path).map_or(1.0, |kept| scale(&kept))
}

fn scale(kept: &Value) -> f32 {
    number(kept, "scale").map_or(1.0, |s| s.clamp(frame::SCALES[0], frame::SCALES[frame::SCALES.len() - 1]))
}

impl Settings {
    /// As kept in `path`; `dark` (from the command line) wins until another is chosen.
    pub fn load(path: Option<PathBuf>, dark: bool) -> Self {
        let kept = path.as_deref().and_then(read).unwrap_or_default();
        let theme = kept.get("theme").and_then(Value::as_str).map_or(ThemeChoice::System, ThemeChoice::from_stored);
        Self {
            choice: theme,
            forced_dark: dark,
            scale: scale(&kept),
            sidebar: number(&kept, "sidebar").map_or(SIDEBAR_WIDTH, |w| w.clamp(SIDEBAR_MIN, SIDEBAR_MAX)),
            announce: kept.get("announce").and_then(Value::as_bool).unwrap_or(true),
            check_updates: kept.get("check_updates").and_then(Value::as_bool).unwrap_or(true),
            place: place(&kept),
            path,
            ..Self::default()
        }
    }

    pub fn keep(&self) {
        let Some(path) = &self.path else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        // What a later version keeps here stays.
        let before = read(path);
        let mut kept = before.clone().unwrap_or_else(|| json!({}));
        kept["theme"] = json!(self.choice.stored());
        kept["scale"] = json!(self.scale);
        kept["sidebar"] = json!(self.sidebar);
        kept["announce"] = json!(self.announce);
        kept["check_updates"] = json!(self.check_updates);
        if let Some(Place { size, at, maximized }) = self.place {
            let mut window = json!({"w": size.width, "h": size.height, "maximized": maximized});
            if let Some((at, density)) = at {
                (window["x"], window["y"], window["density"]) = (json!(at.x), json!(at.y), json!(density));
            }
            kept["window"] = window;
        }
        if before.as_ref() != Some(&kept) {
            // Lost, it only means choosing again.
            let _ = std::fs::write(path, kept.to_string());
        }
    }

    /// The theme everything is drawn in now.
    fn theme(&self) -> ThemeChoice {
        if self.forced_dark { ThemeChoice::Dark } else { self.choice }
    }

    pub fn dark(&self) -> bool {
        match self.theme() {
            ThemeChoice::System => self.system_dark,
            ThemeChoice::Light => false,
            ThemeChoice::Dark => true,
        }
    }
}

impl App {
    pub fn theme(&self) -> Theme {
        if self.settings.dark() { OLYMPUS_DARK.clone() } else { FIELD_INSTRUMENT.clone() }
    }

    /// Links in replies: the themes' accent, which their buttons do not use.
    pub(super) fn link_color(&self) -> Color {
        if self.settings.dark() { color!(0xF2643A) } else { color!(0x9C290B) }
    }

    pub(super) fn system_theme(&mut self, mode: Mode) {
        self.settings.system_dark = mode == Mode::Dark;
    }

    /// Asks the platform whether it is in dark mode, where iced cannot say (Android).
    pub(super) fn read_night(&mut self) {
        if let Some(night) = self.opts.night {
            self.settings.system_dark = night();
        }
    }

    /// Asks the system whether it is dark, off the interface's thread: it may take a moment.
    pub(super) fn ask_night(&self) -> Task<Msg> {
        match self.opts.night {
            Some(night) => Task::perform(async move { night() }, Msg::NightRead),
            None => Task::none(),
        }
    }

    /// Has the system's bars drawn to be read on the theme's background.
    pub(super) fn report_bars(&mut self) {
        let Some(bars) = self.opts.bars else { return };
        let dark = self.settings.dark();
        if self.settings.bars != Some(dark) {
            self.settings.bars = Some(dark);
            bars(dark);
        }
    }

    pub(super) fn settings_update(&mut self, msg: SettingsMsg) -> Task<Msg> {
        match msg {
            SettingsMsg::Show => {
                self.fling = None;
                self.settings.shown = true;
                self.refresh_notices();
            }
            SettingsMsg::Hide => {
                self.settings.shown = false;
                return self.restore(Some(Scroller::List));
            }
            SettingsMsg::Theme(choice) => {
                (self.settings.choice, self.settings.forced_dark) = (choice, false);
                self.settings.keep();
            }
            SettingsMsg::Scale(scale) => return self.set_scale(scale),
            SettingsMsg::Announce(on) => {
                self.settings.announce = on;
                self.settings.keep();
            }
        }
        Task::none()
    }

    pub(super) fn settings_view(&self) -> Element<'_, Msg> {
        let back = text("‹ 一覧").size(14);
        let back = self.tappable(back, Msg::Settings(SettingsMsg::Hide), false, Length::Shrink, self.target([4, 8], [12, 12]));
        let mut themes = row![].spacing(4);
        for (choice, _, label) in ThemeChoice::ALL {
            let msg = Msg::Settings(SettingsMsg::Theme(choice));
            let selected = self.settings.theme() == choice;
            let chip = self.tappable(text(label).size(13), msg, selected, Length::Shrink, self.target([4, 10], [10, 14]));
            themes = themes.push(crate::access::choice(chip, selected));
        }
        let mut panel = column![back, text("テーマ").size(15), themes].spacing(10).width(Fill);
        let mut scales = row![].spacing(4);
        for scale in frame::SCALES {
            let selected = (self.settings.scale - scale).abs() < 0.01;
            let label = text(format!("{}%", (scale * 100.0).round())).size(13);
            let chip = self.tappable(label, Msg::Settings(SettingsMsg::Scale(scale)), selected, Length::Shrink, self.target([4, 8], [10, 12]));
            scales = scales.push(crate::access::choice(chip, selected));
        }
        panel = panel.push(text("文字サイズ").size(15)).push(scales.wrap());
        if let Some(notices) = self.notices_section() {
            panel = panel.push(notices);
        }
        if let Some(update) = self.update_section() {
            panel = panel.push(update);
        }
        if self.opts.announce.is_some() {
            let mut chips = row![].spacing(4);
            for (on, label) in [(true, "オン"), (false, "オフ")] {
                let selected = self.settings.announce == on;
                let msg = Msg::Settings(SettingsMsg::Announce(on));
                let chip = self.tappable(text(label).size(13), msg, selected, Length::Shrink, self.target([4, 10], [10, 14]));
                chips = chips.push(crate::access::choice(chip, selected));
            }
            let what = text("返信の完了と、承認・質問の待ちを通知します。").size(13).style(text::secondary);
            panel = panel.push(text("デスクトップ通知").size(15)).push(what).push(chips);
        }
        if !self.opts.touch {
            let mut keys = column![].spacing(4);
            for (key, what) in frame::SHORTCUTS {
                let key = text(key).size(13).width(Length::Fixed(140.0));
                keys = keys.push(row![key, text(what).size(13).style(text::secondary).width(Fill)].spacing(8));
            }
            panel = panel.push(text("ショートカット").size(15)).push(keys);
        }
        list::scrolled(panel.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(options: Options) -> App {
        App::new(options, Instant::now()).0
    }

    fn background(app: &App) -> Color {
        app.theme().palette().background
    }

    #[test]
    fn the_theme_follows_the_system_until_one_is_chosen_and_is_kept() {
        let dir = std::env::temp_dir().join(format!("hermes-settings-{}", std::process::id()));
        let path = dir.join("settings.json");
        let _ = std::fs::remove_file(&path);
        let mut first = app(Options { settings: Some(path.clone()), ..Options::default() });
        let light = background(&first);
        let _ = first.update(Msg::SystemTheme(Mode::Dark));
        assert_ne!(background(&first), light, "the system's");
        let _ = first.update(Msg::Settings(SettingsMsg::Theme(ThemeChoice::Light)));
        assert_eq!(background(&first), light);
        let again = app(Options { settings: Some(path.clone()), ..Options::default() });
        assert_eq!(again.settings.choice, ThemeChoice::Light);
        // The command line's --dark wins over what was kept.
        let mut forced = app(Options { settings: Some(path.clone()), dark: true, ..Options::default() });
        assert!(forced.settings.dark());
        // It is for that run: keeping something else does not keep it.
        let _ = forced.set_scale(1.25);
        let kept = Settings::load(Some(path), false);
        assert_eq!((kept.choice, kept.scale), (ThemeChoice::Light, 1.25));
        let _ = forced.update(Msg::Settings(SettingsMsg::Theme(ThemeChoice::Light)));
        assert!(!forced.settings.dark(), "until one is chosen");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_phone_says_when_it_is_dark() {
        let mut phone = app(Options { night: Some(|| true), touch: true, ..Options::default() });
        assert!(phone.settings.dark());
        let (handle, _sent) = Handle::detached();
        let _ = phone.on_gateway(Event::Connected { handle, cookies: None });
        let _ = phone.update(Msg::Settings(SettingsMsg::Show));
        let _ = phone.update(Msg::Back);
        assert!(!phone.settings.shown);
    }
}

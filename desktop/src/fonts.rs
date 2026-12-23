//! Which of the installed fonts the interface is set in.
//!
//! Left alone, iced's default finds no Japanese face it knows of on Windows and falls back to a
//! thin one, and code to one that is not monospaced. `DESIGN.md` names the faces wanted; where they
//! are not installed, the most readable one that is takes their place. Nothing is downloaded.

use iced::advanced::graphics::text::font_system;

/// Text: a face with both Latin and Japanese, so that a line is not set in two.
const TEXT: [&str; 10] = [
    "IBM Plex Sans JP",
    "Noto Sans JP",
    "Noto Sans CJK JP",
    "Hiragino Sans",
    "BIZ UDPGothic",
    "Meiryo UI",
    "Meiryo",
    "Yu Gothic UI",
    "Noto Sans",
    "DejaVu Sans",
];

const CODE: [&str; 9] = [
    "JetBrains Mono",
    "IBM Plex Mono",
    "Cascadia Mono",
    "Consolas",
    "Menlo",
    "Noto Sans Mono",
    "DejaVu Sans Mono",
    "Liberation Mono",
    "Courier New",
];

/// The first of `wanted` that is installed.
fn first<'a>(wanted: &[&'a str], installed: impl Fn(&str) -> bool) -> Option<&'a str> {
    wanted.iter().copied().find(|name| installed(name))
}

/// Has text and code drawn in the best of the installed faces. Before the first text is laid out.
pub fn choose() {
    let Ok(mut system) = font_system().write() else { return };
    let db = system.raw().db_mut();
    // Only one with a regular weight: a variable font may say it is a thin one, and is drawn so.
    let installed = |name: &str| {
        db.faces().any(|face| {
            (350..=450).contains(&face.weight.0) && face.families.iter().any(|(family, _)| family.eq_ignore_ascii_case(name))
        })
    };
    let (text, code) = (first(&TEXT, installed), first(&CODE, installed));
    if let Some(text) = text {
        db.set_sans_serif_family(text);
    }
    if let Some(code) = code {
        db.set_monospace_family(code);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_installed_face_is_used() {
        assert_eq!(first(&CODE, |name| matches!(name, "Consolas" | "Courier New")), Some("Consolas"));
        assert_eq!(first(&TEXT, |_| false), None);
    }

    #[test]
    #[cfg(windows)]
    fn windows_has_a_japanese_and_a_monospaced_face() {
        use iced::advanced::graphics::text::cosmic_text::fontdb::Family;
        choose();
        let mut system = font_system().write().unwrap();
        let db = system.raw().db_mut();
        let named = |family| db.family_name(&family).to_string();
        let (text, code) = (named(Family::SansSerif), named(Family::Monospace));
        assert!(TEXT.contains(&text.as_str()) && CODE.contains(&code.as_str()), "{text}, {code}");
    }
}

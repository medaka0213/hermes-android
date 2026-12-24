//! Speaking to the composer and hearing a reply. The platform records and plays ([`Voice`]); the
//! Gateway turns the one into text and the other into sound ([`hermes_core::voice`]).
//!
//! What was said goes into the composer, to be read before it is sent. Nothing is kept of a
//! recording once it is text, and leaving the conversation ends both.

use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};

use hermes_core::{voice, watch};
use iced::widget::{Row, column, container, text, text_editor};

use super::*;

/// A recording ends by itself after this long.
const LONGEST: Duration = Duration::from_secs(5 * 60);

/// What the platform records and plays with. Every call returns at once; what came of it arrives
/// on [`Voice::events`] with the number it was made with.
pub trait Voice: std::fmt::Debug + Send + Sync {
    /// Starts recording, once the reader has allowed it.
    fn record(&self, id: u64);
    /// Ends the recording and gives it.
    fn finish(&self);
    /// Ends the recording and drops it.
    fn cancel(&self);
    fn play(&self, id: u64, mime: String, sound: Vec<u8>);
    fn silence(&self);
    /// Taken once.
    fn events(&self) -> BoxStream<'static, VoiceEvent>;
}

#[derive(Clone, PartialEq, Eq)]
pub enum VoiceEvent {
    /// The microphone is on.
    Started { id: u64 },
    Recorded { id: u64, mime: String, sound: Vec<u8> },
    /// It was played to its end.
    Played { id: u64 },
    /// It could not be recorded or played, and why.
    Failed { id: u64, reason: String },
}

/// Without the sound.
impl std::fmt::Debug for VoiceEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Started { id } => write!(f, "Started({id})"),
            Self::Recorded { id, mime, sound } => write!(f, "Recorded({id}, {mime}, {} bytes)", sound.len()),
            Self::Played { id } => write!(f, "Played({id})"),
            Self::Failed { id, reason } => write!(f, "Failed({id}, {reason})"),
        }
    }
}

#[derive(Clone)]
pub enum VoiceMsg {
    Record,
    Finish,
    Cancel,
    /// A second of the recording went by.
    Tick,
    Event(VoiceEvent),
    /// What was said, as text.
    Heard { id: u64, result: Result<String, String> },
    /// Reads this row aloud.
    Speak(i64),
    /// The row as sound.
    Spoken { id: u64, result: Result<(String, Vec<u8>), String> },
    Silence,
}

impl std::fmt::Debug for VoiceMsg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Record => f.write_str("Record"),
            Self::Finish => f.write_str("Finish"),
            Self::Cancel => f.write_str("Cancel"),
            Self::Tick => f.write_str("Tick"),
            Self::Event(event) => event.fmt(f),
            Self::Heard { id, result } => write!(f, "Heard({id}, {})", result.is_ok()),
            Self::Speak(key) => write!(f, "Speak({key})"),
            Self::Spoken { id, result } => write!(f, "Spoken({id}, {})", result.is_ok()),
            Self::Silence => f.write_str("Silence"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// The microphone is asked for.
    Starting,
    Recording(Instant),
    /// The recording is on its way from the platform.
    Finishing,
    /// The Gateway writes down what was said.
    Writing,
}

#[derive(Debug, Default)]
pub(super) struct State {
    /// The number of the last recording or reading aloud.
    last: u64,
    input: Option<(u64, Step)>,
    /// The row being read aloud, and whether its sound plays yet.
    speaking: Option<(u64, i64, bool)>,
}

impl State {
    pub(super) fn recording(&self) -> bool {
        matches!(self.input, Some((_, Step::Recording(_))))
    }

    /// Whether this row is being read aloud, or about to be.
    fn speaks(&self, key: i64) -> bool {
        self.speaking.is_some_and(|(_, row, _)| row == key)
    }
}

/// The platform's stream, as an iced subscription.
#[derive(Clone)]
struct Events(Arc<dyn Voice>);

impl Hash for Events {
    fn hash<H: Hasher>(&self, state: &mut H) {
        "voice".hash(state);
    }
}

fn events(from: &Events) -> BoxStream<'static, VoiceEvent> {
    from.0.events()
}

impl App {
    pub(super) fn voice_events(&self) -> Vec<Subscription<Msg>> {
        let Some(voice) = self.opts.voice.clone() else { return Vec::new() };
        let mut subs = vec![Subscription::run_with(Events(voice), events).map(|event| Msg::Voice(VoiceMsg::Event(event)))];
        if self.voice.recording() {
            subs.push(iced::time::every(Duration::from_secs(1)).map(|_| Msg::Voice(VoiceMsg::Tick)));
        }
        subs
    }

    pub(super) fn on_voice(&mut self, msg: VoiceMsg) -> Task<Msg> {
        let Some(platform) = self.opts.voice.clone() else { return Task::none() };
        match msg {
            VoiceMsg::Record => {
                if self.voice.input.is_none() && self.chat.live.is_some() {
                    // What is read aloud would be recorded too.
                    self.hush();
                    self.voice.last += 1;
                    self.voice.input = Some((self.voice.last, Step::Starting));
                    self.chat.notice = None;
                    platform.record(self.voice.last);
                }
            }
            VoiceMsg::Finish => {
                if let Some((id, Step::Recording(_))) = self.voice.input {
                    self.voice.input = Some((id, Step::Finishing));
                    platform.finish();
                }
            }
            VoiceMsg::Cancel => self.drop_recording(),
            VoiceMsg::Tick => {
                if matches!(self.voice.input, Some((_, Step::Recording(since))) if since.elapsed() >= LONGEST) {
                    return self.on_voice(VoiceMsg::Finish);
                }
            }
            VoiceMsg::Event(event) => return self.on_voice_event(event),
            VoiceMsg::Heard { id, result } => {
                if self.voice.input != Some((id, Step::Writing)) {
                    return Task::none();
                }
                self.voice.input = None;
                match result {
                    Ok(words) if words.is_empty() => self.chat.notice = Some("音声を聞き取れませんでした".into()),
                    Ok(words) => return self.dictate(&words),
                    Err(reason) => self.chat.notice = Some(format!("文字起こしできませんでした（{}）", say(&reason))),
                }
            }
            VoiceMsg::Speak(key) => return self.speak(key),
            VoiceMsg::Spoken { id, result } => {
                let Some((_, key, _)) = self.voice.speaking.filter(|(asked, _, _)| *asked == id) else { return Task::none() };
                match result {
                    Ok((mime, sound)) => {
                        self.voice.speaking = Some((id, key, true));
                        platform.play(id, mime, sound);
                    }
                    Err(reason) => {
                        self.voice.speaking = None;
                        self.chat.notice = Some(format!("読み上げできませんでした（{}）", say(&reason)));
                    }
                }
            }
            VoiceMsg::Silence => self.hush(),
        }
        Task::none()
    }

    fn on_voice_event(&mut self, event: VoiceEvent) -> Task<Msg> {
        match event {
            VoiceEvent::Started { id } => {
                if self.voice.input == Some((id, Step::Starting)) {
                    self.voice.input = Some((id, Step::Recording(Instant::now())));
                }
            }
            // Also one the platform ended by itself, as when the app was left.
            VoiceEvent::Recorded { id, mime, sound } => {
                if self.voice.input.is_none_or(|(asked, step)| asked != id || step == Step::Writing) {
                    return Task::none();
                }
                let Some((endpoint, auth)) = self.media_source() else {
                    self.voice.input = None;
                    self.chat.notice = Some("接続していないため、文字起こしできませんでした".into());
                    return Task::none();
                };
                self.voice.input = Some((id, Step::Writing));
                let profile = self.profiles.chosen.clone();
                let write = async move { voice::transcribe(&endpoint, &auth, profile.as_deref(), &mime, &sound).await };
                return Task::perform(write, move |result| Msg::Voice(VoiceMsg::Heard { id, result }));
            }
            VoiceEvent::Played { id } => {
                if self.voice.speaking.is_some_and(|(asked, _, _)| asked == id) {
                    self.voice.speaking = None;
                }
            }
            VoiceEvent::Failed { id, reason } => {
                if self.voice.input.is_some_and(|(asked, _)| asked == id) {
                    self.voice.input = None;
                    self.chat.notice = Some(reason);
                } else if self.voice.speaking.is_some_and(|(asked, _, _)| asked == id) {
                    self.voice.speaking = None;
                    self.chat.notice = Some(reason);
                }
            }
        }
        Task::none()
    }

    /// Puts what was said after what is in the composer, an answer to a question included.
    fn dictate(&mut self, words: &str) -> Task<Msg> {
        let typed = self.chat.composer.text();
        let typed = typed.trim_end();
        let next = if typed.is_empty() { words.to_string() } else { format!("{typed}\n{words}") };
        self.chat.composer = text_editor::Content::with_text(&next);
        self.chat.composer.perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
        self.focus_composer()
    }

    fn speak(&mut self, key: i64) -> Task<Msg> {
        if self.voice.speaks(key) {
            self.hush();
            return Task::none();
        }
        if self.voice.input.is_some() {
            self.chat.notice = Some("音声入力を終えてから読み上げてください".into());
            return Task::none();
        }
        let entry = self.thread.as_ref().and_then(|t| t.entries.iter().find(|e| e.key == key));
        let words = entry.map(|e| watch::plain(&e.text)).filter(|w| !w.trim().is_empty());
        let (Some(words), Some((endpoint, auth))) = (words, self.media_source()) else {
            self.chat.notice = Some("読み上げできませんでした".into());
            return Task::none();
        };
        self.hush();
        self.voice.last += 1;
        let id = self.voice.last;
        self.voice.speaking = Some((id, key, false));
        let profile = self.profiles.chosen.clone();
        let read = async move { voice::speak(&endpoint, &auth, profile.as_deref(), &words).await };
        Task::perform(read, move |result| Msg::Voice(VoiceMsg::Spoken { id, result }))
    }

    /// Ends the reading aloud, if there is one.
    fn hush(&mut self) {
        if let (Some((_, _, true)), Some(platform)) = (self.voice.speaking.take(), &self.opts.voice) {
            platform.silence();
        }
    }

    fn drop_recording(&mut self) {
        if let (Some((_, step)), Some(platform)) = (self.voice.input.take(), &self.opts.voice) {
            if step != Step::Writing {
                platform.cancel();
            }
        }
    }

    /// The conversation is being left: what was said was meant for it.
    pub(super) fn leave_voice(&mut self) {
        self.hush();
        self.drop_recording();
    }

    /// The button that starts a recording, among the composer's controls.
    pub(super) fn record_button(&self) -> Option<Element<'_, Msg>> {
        self.opts.voice.as_ref()?;
        let free = self.voice.input.is_none() && self.gateway.is_some() && self.chat.live.is_some();
        Some(self.command("音声入力", free.then_some(Msg::Voice(VoiceMsg::Record)), false))
    }

    /// The button under a reply that reads it aloud, or stops.
    pub(super) fn speak_label(&self, key: i64) -> Option<&'static str> {
        self.opts.voice.as_ref()?;
        Some(if self.voice.speaks(key) { "読み上げを停止" } else { "読み上げ" })
    }

    /// What a recording is at, above the composer whether or not the controls are open.
    pub(super) fn recording_view(&self) -> Option<Element<'_, Msg>> {
        let (_, step) = self.voice.input?;
        let doing = match step {
            Step::Starting => "マイクを準備しています…".to_string(),
            Step::Recording(since) => {
                let seconds = since.elapsed().as_secs();
                format!("● 録音中 {}:{:02}", seconds / 60, seconds % 60)
            }
            Step::Finishing | Step::Writing => "文字に起こしています…".to_string(),
        };
        let mut line = Row::new().spacing(8).align_y(iced::Alignment::Center);
        if matches!(step, Step::Recording(_)) {
            line = line.push(self.command("録音を終える", Some(Msg::Voice(VoiceMsg::Finish)), true));
        }
        line = line.push(self.command("取り消す", Some(Msg::Voice(VoiceMsg::Cancel)), false));
        let held = column![text(doing).size(13), line].spacing(6);
        Some(container(held).padding(8).width(Fill).style(container::bordered_box).into())
    }
}

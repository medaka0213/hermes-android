//! Pictures and files on the way into a conversation, and the small previews of pictures a reply
//! names.
//!
//! Choosing one is the platform's (`Options::pick_images`, `Options::pick_files`): Android opens a
//! document, the desktop a file dialog. A picture is checked and re-encoded here, then
//! `image.attach_bytes` keeps it on the session until the message is accepted or `image.detach`
//! drops one. Any other file, a PDF included, goes as it is with `file.attach`, which puts it among
//! the conversation's files and gives the reference the message names it by.

use std::collections::HashMap;

use hermes_core::images::{self, MediaCache, MediaState, Raster};
use hermes_core::net;
use iced::widget::{column, container, image, mouse_area, row, text, text_editor};
use iced::{Element, Length, Task};

use super::*;

/// How many previews are decoded at once, and how many are kept.
const PREVIEW_CAP: usize = 16;
const PREVIEW_IN_FLIGHT: usize = 3;
/// Pictures and files waiting to be encoded, besides the one on its way.
const ATTACH_QUEUE: usize = 4;
const ATTACHING: &str = "画像を添付中…";
const ATTACHING_FILE: &str = "ファイルを添付中…";
const TOO_MANY: &str = "一度に添付できるのは 4 件までです";

/// What a pick was started for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum PickKind {
    #[default]
    Pictures,
    /// Sent as they are, pictures too.
    Files,
    /// Dropped or pasted: a picture is attached as one, anything else as a file.
    Any,
}

impl PickKind {
    fn failed(self) -> &'static str {
        match self {
            Self::Pictures => "画像を添付できませんでした",
            Self::Files | Self::Any => "添付できませんでした（空のファイルと 20 MB を超えるファイルは添付できません）",
        }
    }
}

/// One chosen, not encoded yet.
pub(super) struct Waiting {
    session: String,
    name: String,
    bytes: Vec<u8>,
    send: As,
}

/// How what was picked goes to the Gateway.
#[derive(Clone, Copy, PartialEq)]
enum As {
    /// `image.attach_bytes`.
    Picture,
    /// `file.attach`.
    File,
    /// It starts like a picture: a file when it turns out not to be one.
    Either,
}

#[derive(Clone)]
pub(super) struct Attachment {
    pub path: String,
    pub name: String,
    /// None for a file that is not a picture.
    pub thumb: Option<Raster>,
    /// How the message names a file (`@file:…`). Empty for a picture, which the server adds itself.
    pub reference: String,
}

pub(super) struct Previews {
    cache: MediaCache,
    handles: HashMap<String, image::Handle>,
}

impl Default for Previews {
    fn default() -> Self {
        Self { cache: MediaCache::new(PREVIEW_CAP), handles: HashMap::new() }
    }
}

impl Previews {
    fn clear(&mut self) {
        self.cache.clear();
        self.handles.clear();
    }
}

/// One `image.attach_bytes` or `file.attach` that has been answered.
pub(super) struct ImageAttach {
    pub id: u64,
    pub session: String,
    pub name: String,
    /// None for a file.
    pub thumb: Option<Raster>,
    pub profile: Option<String>,
    pub account: Option<String>,
}

/// Where an image was chosen: another conversation, profile or account must not receive it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageScope {
    pub session: String,
    pub profile: Option<String>,
    pub account: Option<String>,
}

#[derive(Clone)]
pub enum ImageMsg {
    Pick,
    PickFiles,
    /// What was on the clipboard as text; a picture there is looked for when there is none.
    /// The text on the clipboard, and the conversation it was asked for in.
    Pasted(Option<ImageScope>, Option<String>),
    /// Files are held over the window, or no longer.
    Hovered(bool),
    /// A file was dropped. They come one at a time.
    Dropped(std::path::PathBuf),
    /// All of those dropped together are here.
    DropSettled(u64),
    Encoded { id: u64, session: String, name: String, result: Result<images::Encoded, String> },
    /// A file, as the data URL it is sent as.
    Wrapped { id: u64, session: String, name: String, data_url: String },
    Remove(String),
    Retry(String),
    Preview { path: String, result: Result<Vec<u8>, String>, epoch: u64 },
}

impl std::fmt::Debug for ImageMsg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ImageMsg::Pick => f.write_str("Pick"),
            ImageMsg::PickFiles => f.write_str("PickFiles"),
            ImageMsg::Wrapped { id, session, name, data_url } => {
                f.debug_struct("Wrapped").field("id", id).field("session", session).field("name", name).field("length", &data_url.len()).finish()
            }
            ImageMsg::Pasted(_, text) => f.debug_tuple("Pasted").field(&text.is_some()).finish(),
            ImageMsg::Hovered(over) => f.debug_tuple("Hovered").field(over).finish(),
            ImageMsg::Dropped(_) => f.write_str("Dropped"),
            ImageMsg::DropSettled(drop) => f.debug_tuple("DropSettled").field(drop).finish(),
            ImageMsg::Encoded { id, session, name, result } => {
                f.debug_struct("Encoded").field("id", id).field("session", session).field("name", name).field("ok", &result.is_ok()).finish()
            }
            ImageMsg::Remove(path) => f.debug_tuple("Remove").field(path).finish(),
            ImageMsg::Retry(path) => f.debug_tuple("Retry").field(path).finish(),
            ImageMsg::Preview { path, result, epoch } => {
                let bytes = result.as_ref().map(|b| b.len()).map_err(|e| e.as_str());
                f.debug_struct("Preview").field("path", path).field("bytes", &bytes).field("epoch", epoch).finish()
            }
        }
    }
}

fn handle_of(raster: &Raster) -> image::Handle {
    image::Handle::from_rgba(raster.width, raster.height, raster.pixels.as_ref().clone())
}

impl App {
    pub(super) fn clear_previews(&mut self) {
        self.previews.clear();
    }

    #[cfg(test)]
    pub(super) fn preview_state(&self, path: &str) -> MediaState {
        self.previews.cache.state(path)
    }

    /// Reads previews for the pictures of the open conversation that are not kept yet.
    pub(super) fn preload_previews(&mut self) -> Task<Msg> {
        if self.media_source().is_none() {
            return Task::none();
        }
        // Newest first, and no more than the cache holds. Asking for every picture would evict
        // one and immediately ask for it again.
        let paths = self.preview_candidates();
        let mut tasks = Vec::new();
        for path in paths {
            if self.previews.cache.loading() >= PREVIEW_IN_FLIGHT {
                break;
            }
            if self.previews.cache.begin(&path) {
                tasks.push(self.fetch_preview(path));
            }
        }
        Task::batch(tasks)
    }

    fn fetch_preview(&self, path: String) -> Task<Msg> {
        let Some((endpoint, auth)) = self.media_source() else {
            return Task::none();
        };
        let epoch = self.image_epoch;
        let asked = path.clone();
        let fetch = async move { net::media(&endpoint, &auth, &asked).await };
        Task::perform(fetch, move |result| Msg::ImageOp(ImageMsg::Preview { path, result, epoch }))
    }

    pub(super) fn on_image(&mut self, msg: ImageMsg) -> Task<Msg> {
        match msg {
            ImageMsg::Pick => {
                let Some(pick) = self.opts.pick_images else {
                    self.chat.notice = Some("この環境では画像を選べません".into());
                    return Task::none();
                };
                if let Some(id) = self.begin_pick(PickKind::Pictures) {
                    pick(id);
                }
            }
            ImageMsg::PickFiles => {
                let Some(pick) = self.opts.pick_files else { return Task::none() };
                if let Some(id) = self.begin_pick(PickKind::Files) {
                    pick(id);
                }
            }
            ImageMsg::Pasted(scope, _) if scope != self.image_scope() => {}
            ImageMsg::Pasted(_, Some(text)) if !text.is_empty() => {
                let paste = text_editor::Edit::Paste(Arc::new(text));
                return self.update(Msg::Compose(text_editor::Action::Edit(paste)));
            }
            ImageMsg::Pasted(..) => {
                if let Some(paste) = self.opts.paste_images {
                    if let Some(id) = self.begin_pick(PickKind::Any) {
                        paste(id);
                    }
                }
            }
            ImageMsg::Hovered(over) => self.chat.hovered = over,
            ImageMsg::Dropped(path) => {
                self.chat.hovered = false;
                self.chat.dropped.push(path);
                self.chat.drops += 1;
                let drop = self.chat.drops;
                let settle = async { tokio::time::sleep(std::time::Duration::from_millis(50)).await };
                return Task::perform(settle, move |()| Msg::ImageOp(ImageMsg::DropSettled(drop)));
            }
            ImageMsg::DropSettled(drop) => {
                if drop != self.chat.drops {
                    return Task::none();
                }
                let paths = std::mem::take(&mut self.chat.dropped);
                let Some(read) = self.opts.drop_images else { return Task::none() };
                match self.begin_pick(PickKind::Any) {
                    Some(id) => {
                        if paths.len() > ATTACH_QUEUE {
                            self.chat.notice = Some(TOO_MANY.into());
                        }
                        read(id, paths);
                    }
                    None if self.selected.is_some() => self.chat.notice = Some("今は添付できません".into()),
                    None => {}
                }
            }
            ImageMsg::Encoded { id, session, name, result } => {
                // A newer encode, or one cancelled by leaving, still owns the flag.
                if self.chat.encoding != Some(id) {
                    return Task::none();
                }
                self.chat.encoding = None;
                let next = match result {
                    Ok(encoded) if self.image_scope().is_some_and(|scope| scope.session == session) && self.gateway.is_some() => {
                        self.begin_attach(session, name, encoded)
                    }
                    Ok(_) => Task::none(),
                    Err(reason) => {
                        self.chat.notice = Some(reason);
                        Task::none()
                    }
                };
                return Task::batch([next, self.pump_images()]);
            }
            ImageMsg::Wrapped { id, session, name, data_url } => {
                if self.chat.encoding != Some(id) {
                    return Task::none();
                }
                self.chat.encoding = None;
                if self.selected.as_deref() == Some(session.as_str()) && self.gateway.is_some() {
                    self.begin_attach_file(session, name, data_url);
                }
                return self.pump_images();
            }
            ImageMsg::Remove(path) => return self.detach_image(path),
            ImageMsg::Retry(path) => {
                if self.media_source().is_none() {
                    return Task::none();
                }
                if self.previews.cache.retry(&path) {
                    return self.fetch_preview(path);
                }
            }
            ImageMsg::Preview { epoch, .. } if epoch != self.image_epoch => {}
            ImageMsg::Preview { path, result, .. } => match result {
                Ok(bytes) => match images::decode_preview(&bytes, images::PREVIEW_EDGE) {
                    Ok(raster) => {
                        let handle = handle_of(&raster);
                        for old in self.previews.cache.store(&path, raster) {
                            self.previews.handles.remove(&old);
                        }
                        self.previews.handles.insert(path, handle);
                    }
                    Err(_) => self.previews.cache.fail(&path),
                },
                Err(_) => self.previews.cache.fail(&path),
            },
        }
        Task::none()
    }

    /// The number of a new pick for the conversation shown, if it takes any now.
    fn begin_pick(&mut self, kind: PickKind) -> Option<u64> {
        if !self.can_attach() {
            return None;
        }
        self.image_seq = self.image_seq.wrapping_add(1);
        self.chat.pick_id = Some(self.image_seq);
        self.chat.pick_kind = kind;
        self.chat.pick_scope = self.image_scope();
        self.chat.pick_id
    }

    /// Says that what is held over the window can be dropped.
    pub(super) fn drop_hint(&self) -> Element<'_, Msg> {
        if !self.chat.hovered || self.opts.drop_images.is_none() {
            return column![].into();
        }
        let (what, style): (_, fn(&Theme) -> text::Style) = if self.can_attach() {
            ("ここにドロップすると添付します", text::success)
        } else {
            ("今は添付できません", text::secondary)
        };
        container(text(what).size(14).style(style)).padding(12).center_x(Fill).style(container::bordered_box).into()
    }

    pub(super) fn on_picked(&mut self, picked: Picked) -> Task<Msg> {
        let id = match &picked {
            Picked::Expect { id, .. } | Picked::File { id, .. } | Picked::Failed { id } => *id,
        };
        if self.chat.pick_id != Some(id) {
            return Task::none();
        }
        if matches!(picked, Picked::Expect { .. }) {
            let Picked::Expect { count, .. } = picked else { return Task::none() };
            self.chat.pending_picks = count;
            if count == 0 {
                self.chat.pick_id = None;
                self.chat.pick_scope = None;
            }
            return Task::none();
        }
        let wanted = self.chat.pick_scope.clone();
        let same = wanted.is_some() && self.image_scope() == wanted;
        if self.chat.pending_picks > 0 {
            self.chat.pending_picks -= 1;
        }
        if !same {
            return Task::none();
        }
        match picked {
            Picked::Expect { .. } => return Task::none(),
            Picked::Failed { .. } => {
                self.chat.notice = Some(self.chat.pick_kind.failed().into());
                // The last read of this launch may have failed after earlier pictures were queued.
                return self.pump_images();
            }
            Picked::File { name, bytes, .. } => {
                let Some(session) = self.selected.clone().filter(|_| self.gateway.is_some()) else { return Task::none() };
                if self.chat.attach_queue.len() >= ATTACH_QUEUE {
                    self.chat.notice = Some(TOO_MANY.into());
                    return Task::none();
                }
                let send = match self.chat.pick_kind {
                    PickKind::Pictures => As::Picture,
                    PickKind::Any if images::sniff(&bytes) => As::Either,
                    PickKind::Files | PickKind::Any => As::File,
                };
                let name = if send != As::Picture && name.trim().is_empty() { "file".to_string() } else { images::attachment_name(&name) };
                self.chat.attach_queue.push_back(Waiting { session, name, bytes, send });
                return self.pump_images();
            }
        }
        Task::none()
    }

    pub(super) fn image_scope(&self) -> Option<ImageScope> {
        Some(ImageScope { session: self.selected.clone()?, profile: self.profiles.chosen.clone(), account: self.context.clone() })
    }

    /// The newest pictures, and no more than the preview cache can hold.
    pub(super) fn preview_candidates(&self) -> Vec<String> {
        let mut paths = Vec::new();
        let mut push = |path: &str| {
            if paths.len() < PREVIEW_CAP && !paths.iter().any(|kept: &String| kept == path) {
                paths.push(path.to_string());
            }
        };
        if let Some(live) = &self.chat.live {
            for path in transcript::media(&live.stream) {
                push(path);
            }
        }
        if let Some(thread) = &self.thread {
            for entry in thread.entries.iter().rev().filter(|entry| entry.role == Role::Assistant) {
                for path in transcript::media(&entry.text) {
                    push(path);
                }
            }
        }
        paths
    }

    fn can_attach(&self) -> bool {
        let live = self.chat.live.as_ref();
        let waiting = live.is_some_and(|l| l.waiting());
        self.gateway.is_some()
            && live.is_some()
            && !waiting
            && !self.chat.answering()
            && !self.chat.image_busy()
            && self.chat.sending.is_none()
            && self.selected.as_ref().is_none_or(|id| !self.chat.is_steering(id))
    }

    fn pump_images(&mut self) -> Task<Msg> {
        if self.chat.image_busy() {
            return Task::none();
        }
        let Some(Waiting { session, name, bytes, send }) = self.chat.attach_queue.pop_front() else { return Task::none() };
        if self.selected.as_deref() != Some(session.as_str()) || self.gateway.is_none() {
            return self.pump_images();
        }
        self.image_seq = self.image_seq.wrapping_add(1);
        let id = self.image_seq;
        self.chat.encoding = Some(id);
        if send == As::File {
            self.chat.notice = Some(ATTACHING_FILE.into());
            return Task::perform(wrap_file(bytes), move |data_url| Msg::ImageOp(ImageMsg::Wrapped { id, session, name, data_url }));
        }
        self.chat.notice = Some(ATTACHING.into());
        let spare = (send == As::Either).then(|| bytes.clone());
        Task::perform(encode_or_wrap(id, session, name, bytes, spare), Msg::ImageOp)
    }

    fn begin_attach(&mut self, session: String, name: String, encoded: images::Encoded) -> Task<Msg> {
        self.image_seq = self.image_seq.wrapping_add(1);
        let id = self.image_seq;
        let profile = self.profiles.chosen.clone();
        let account = self.context.clone();
        let params = json!({"session_id": session, "content_base64": encoded.base64, "filename": name});
        let purpose = Call::AttachImage { id, session, name, thumb: encoded.thumb, profile, account };
        if self.call("image.attach_bytes", params, Decode::Value, purpose) {
            self.chat.attaching = Some(id);
        } else {
            self.chat.notice = Some("画像を添付できませんでした".into());
        }
        Task::none()
    }

    fn begin_attach_file(&mut self, session: String, name: String, data_url: String) {
        self.image_seq = self.image_seq.wrapping_add(1);
        let id = self.image_seq;
        let (profile, account) = (self.profiles.chosen.clone(), self.context.clone());
        let params = json!({"session_id": session, "data_url": data_url, "name": name});
        if self.call("file.attach", params, Decode::Value, Call::AttachFile { id, session, name, profile, account }) {
            self.chat.attaching = Some(id);
        } else {
            self.chat.notice = Some("ファイルを添付できませんでした".into());
        }
    }

    pub(super) fn on_image_attached(&mut self, done: ImageAttach, reply: Reply) -> Task<Msg> {
        let ImageAttach { id, session, name: fallback, thumb, profile, account } = done;
        let failed = if thumb.is_some() { "画像を添付できませんでした" } else { "ファイルを添付できませんでした" };
        let current = self.chat.attaching == Some(id) && self.context == account;
        if current {
            self.chat.attaching = None;
        }
        let here = current && self.selected.as_deref() == Some(session.as_str()) && self.profiles.chosen == profile;
        let notice = match reply {
            Reply::Value(result) if result.get("attached").and_then(serde_json::Value::as_bool) == Some(true) => {
                let path = text_of(&result, "path");
                let reference = if thumb.is_some() { String::new() } else { text_of(&result, "ref_text") };
                if path.is_empty() || (thumb.is_none() && reference.is_empty()) {
                    here.then(|| failed.into())
                } else if here {
                    let given = text_of(&result, "name");
                    let name = if given.is_empty() { fallback } else { given };
                    self.chat.attachments.push(Attachment { path, name, thumb, reference });
                    None
                } else if thumb.is_none() {
                    // Among the conversation's files, and named by no message: nothing to take back.
                    None
                } else {
                    // The conversation or profile changed while this was on its way.
                    self.detach_image_as(&session, &path, profile);
                    None
                }
            }
            Reply::Failed(reason) if here => Some(format!("{failed}（{}）", say(&reason))),
            _ if here => Some(failed.into()),
            _ => None,
        };
        if here {
            self.chat.notice = notice;
        }
        if current { self.pump_images() } else { Task::none() }
    }

    /// Drops pictures the server is still holding for the conversation being left.
    pub(super) fn detach_staged_images(&mut self) {
        let Some(session) = self.selected.clone() else { return };
        let profile = self.profiles.chosen.clone();
        let paths: Vec<String> = self.chat.attachments.iter().filter(|a| a.reference.is_empty()).map(|item| item.path.clone()).collect();
        for path in paths {
            self.detach_image_as(&session, &path, profile.clone());
        }
    }

    fn detach_image(&mut self, path: String) -> Task<Msg> {
        // The server keeps no list of files for the next message: leaving its name out is all.
        if self.chat.attachments.iter().any(|a| a.path == path && !a.reference.is_empty()) {
            self.chat.attachments.retain(|a| a.path != path);
            return Task::none();
        }
        let Some(session) = self.selected.clone() else { return Task::none() };
        if self.chat.attaching.is_some() || self.gateway.is_none() {
            return Task::none();
        }
        self.detach_image_as(&session, &path, self.profiles.chosen.clone());
        Task::none()
    }

    fn detach_image_as(&mut self, session: &str, path: &str, profile: Option<String>) {
        let params = json!({"session_id": session, "path": path});
        let purpose = Call::DetachImage { session: session.to_string(), path: path.to_string() };
        self.send_call("image.detach", params, Decode::Value, purpose, profile);
    }

    pub(super) fn on_image_detached(&mut self, session: &str, path: &str, reply: Reply) {
        if self.selected.as_deref() != Some(session) {
            return;
        }
        let gone = match &reply {
            Reply::Value(result) => result.get("detached").and_then(serde_json::Value::as_bool) != Some(false),
            _ => false,
        };
        if gone {
            self.chat.attachments.retain(|item| item.path != path);
            if self.chat.notice.as_deref() == Some(ATTACHING) {
                self.chat.notice = None;
            }
        } else {
            let reason = match reply {
                Reply::Failed(reason) => format!("（{}）", say(&reason)),
                _ => String::new(),
            };
            self.chat.notice = Some(format!("添付画像を解除できませんでした{reason}"));
        }
    }

    /// The pictures and files waiting to go with the next message.
    pub(super) fn attachment_bar(&self) -> Element<'_, Msg> {
        if self.chat.attachments.is_empty() {
            return column![].into();
        }
        let mut chips = column![].spacing(6);
        for item in &self.chat.attachments {
            let side = if self.opts.touch { 44.0 } else { 36.0 };
            let face: Element<'_, Msg> = match &item.thumb {
                Some(thumb) => image(handle_of(thumb)).content_fit(iced::ContentFit::Cover).width(Length::Fill).height(Length::Fill).into(),
                None => text(kind_label(&item.name)).size(11).style(text::secondary).wrapping(text::Wrapping::None).into(),
            };
            // Cover fills the square; the frame clips the rest, so a wide picture cannot
            // draw past the chip's rounded border.
            let preview = container(face)
            .width(Length::Fixed(side))
            .height(Length::Fixed(side))
            .align_x(iced::alignment::Horizontal::Center)
            .align_y(iced::alignment::Vertical::Center)
            .clip(true);
            let label = text(format!("{}  ×", item.name)).size(13);
            let face = row![preview, label].spacing(6).align_y(iced::Alignment::Center);
            let remove = Msg::ImageOp(ImageMsg::Remove(item.path.clone()));
            let remove = if self.opts.touch { Msg::Tap(Box::new(remove)) } else { remove };
            let chip = mouse_area(container(face).padding([4, 8]).style(container::rounded_box).clip(true)).on_release(remove);
            let chip = access::said(chip, format!("{} を外す", item.name));
            chips = chips.push(access::pressable(chip));
        }
        chips.width(Length::Fill).into()
    }

    /// A picture a reply names: its preview once read, and a button until then or if that failed.
    pub(super) fn preview_view<'a>(&'a self, path: &'a str) -> Element<'a, Msg> {
        let name = transcript::file_name(path);
        if let Some(handle) = self.previews.handles.get(path).filter(|_| self.previews.cache.state(path) == MediaState::Ready) {
            let (width, height) = self.previews.cache.get(path).map(|r| (r.width as f32, r.height as f32)).unwrap_or((160.0, 120.0));
            let max_w = if self.narrow() { 240.0 } else { 320.0 };
            let max_h = 180.0;
            let scale = (max_w / width).min(max_h / height).min(1.0);
            let shown = image(handle.clone())
                .content_fit(iced::ContentFit::Contain)
                .width(Length::Fixed((width * scale).max(48.0)))
                .height(Length::Fixed((height * scale).max(48.0)));
            let open = Msg::OpenImage(path.to_string());
            let open = if self.opts.touch { Msg::Tap(Box::new(open)) } else { open };
            let card = column![
                text(format!("MEDIA // {name}  · 拡大")).size(12).style(text::secondary),
                mouse_area(shown).on_release(open),
            ]
            .spacing(4);
            return access::pressable(access::said(container(card).padding(6).style(container::bordered_box), format!("画像 {name} を開く")));
        }
        match self.previews.cache.state(path) {
            MediaState::Loading => self.command(format!("画像を読み込み中… {name}"), None, false),
            MediaState::Failed => self.command(format!("再読み込み · {name}"), Some(Msg::ImageOp(ImageMsg::Retry(path.to_string()))), false),
            MediaState::Ready | MediaState::Absent => self.image_button(path),
        }
    }
}

/// A file's kind as its extension says, short enough for its chip.
fn kind_label(name: &str) -> String {
    let kind = name.rsplit_once('.').map(|(_, kind)| kind).filter(|k| (1..=4).contains(&k.chars().count()));
    kind.map_or_else(|| "FILE".to_string(), str::to_uppercase)
}

fn text_of(value: &serde_json::Value, key: &str) -> String {
    value.get(key).and_then(serde_json::Value::as_str).unwrap_or_default().to_string()
}

/// `spare` goes as a file when `bytes` are no picture after all.
async fn encode_or_wrap(id: u64, session: String, name: String, bytes: Vec<u8>, spare: Option<Vec<u8>>) -> ImageMsg {
    let (session, name, result) = encode_image(session, name, bytes).await;
    match (result, spare) {
        (Err(_), Some(bytes)) => ImageMsg::Wrapped { id, session, name, data_url: wrap_file(bytes).await },
        (result, _) => ImageMsg::Encoded { id, session, name, result },
    }
}

async fn wrap_file(bytes: Vec<u8>) -> String {
    let wrap = move || format!("data:application/octet-stream;base64,{}", images::base64_encode(&bytes));
    tokio::task::spawn_blocking(wrap).await.unwrap_or_default()
}

async fn encode_image(session: String, name: String, bytes: Vec<u8>) -> (String, String, Result<images::Encoded, String>) {
    let result = tokio::task::spawn_blocking(move || images::encode_for_upload(&bytes))
        .await
        .unwrap_or(Err("画像を添付できませんでした"))
        .map_err(str::to_string);
    (session, name, result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_only_starts_like_a_picture_goes_as_a_file() {
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let text = b"BMabcdefghijklmnopqrstuvwxyz0123456789".to_vec();
        assert!(images::sniff(&text));
        let sent = |spare| runtime.block_on(encode_or_wrap(1, "s".into(), "report.txt".into(), text.clone(), spare));
        let ImageMsg::Wrapped { name, data_url, .. } = sent(Some(text.clone())) else { panic!("not a file") };
        assert_eq!((name.as_str(), data_url.ends_with(&images::base64_encode(&text))), ("report.txt", true));
        assert!(matches!(sent(None), ImageMsg::Encoded { result: Err(_), .. }), "picked as a picture, it is refused");
    }
}

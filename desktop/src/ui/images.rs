//! Pictures on the way into a conversation, and the small previews of pictures a reply names.
//!
//! Choosing one is the platform's (`Options::pick_images`): Android opens a document, the desktop
//! a file dialog. The bytes are checked and re-encoded here, then `image.attach_bytes` keeps them
//! on the session until the message is accepted or `image.detach` drops one.

use std::collections::HashMap;

use hermes_core::images::{self, MediaCache, MediaState, Raster};
use hermes_core::net;
use iced::widget::{column, container, image, mouse_area, row, text};
use iced::{Element, Length, Task};

use super::*;

/// How many previews are decoded at once, and how many are kept.
const PREVIEW_CAP: usize = 16;
const PREVIEW_IN_FLIGHT: usize = 3;
/// Pictures waiting to be encoded, besides the one on its way.
const ATTACH_QUEUE: usize = 4;

#[derive(Clone)]
pub(super) struct Attachment {
    pub path: String,
    pub name: String,
    pub thumb: Raster,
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

#[derive(Clone)]
pub enum ImageMsg {
    Pick,
    Encoded { session: String, name: String, result: Result<images::Encoded, String> },
    Remove(String),
    Retry(String),
    Preview { path: String, result: Result<Vec<u8>, String>, epoch: u64 },
}

impl std::fmt::Debug for ImageMsg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ImageMsg::Pick => f.write_str("Pick"),
            ImageMsg::Encoded { session, name, result } => f.debug_struct("Encoded").field("session", session).field("name", name).field("ok", &result.is_ok()).finish(),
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
        let mut paths = Vec::new();
        if let Some(thread) = &self.thread {
            for entry in thread.entries.iter().filter(|e| e.role == Role::Assistant) {
                paths.extend(transcript::media(&entry.text).into_iter().map(str::to_string));
            }
        }
        if let Some(live) = &self.chat.live {
            paths.extend(transcript::media(&live.stream).into_iter().map(str::to_string));
        }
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
                if self.can_attach() {
                    pick();
                }
            }
            ImageMsg::Encoded { session, name, result } => {
                self.chat.encoding = false;
                let next = match result {
                    Ok(encoded) if self.selected.as_deref() == Some(session.as_str()) && self.gateway.is_some() => {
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
            ImageMsg::Remove(path) => return self.detach_image(path),
            ImageMsg::Retry(path) => {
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

    pub(super) fn on_picked(&mut self, picked: Picked) -> Task<Msg> {
        match picked {
            Picked::Failed => self.chat.notice = Some("画像を添付できませんでした".into()),
            Picked::File { name, bytes } => {
                let Some(session) = self.selected.clone().filter(|_| self.gateway.is_some()) else { return Task::none() };
                if self.chat.attach_queue.len() >= ATTACH_QUEUE {
                    self.chat.notice = Some("一度に添付できる画像は 4 枚までです".into());
                    return Task::none();
                }
                self.chat.attach_queue.push_back((session, images::attachment_name(&name), bytes));
                return self.pump_images();
            }
        }
        Task::none()
    }

    fn can_attach(&self) -> bool {
        let live = self.chat.live.as_ref();
        let waiting = live.is_some_and(|l| l.waiting());
        self.gateway.is_some()
            && live.is_some()
            && !waiting
            && !self.chat.answering()
            && !self.chat.attaching
            && !self.chat.encoding
            && self.chat.sending.is_none()
            && self.selected.as_ref().is_none_or(|id| !self.chat.is_steering(id))
    }

    fn pump_images(&mut self) -> Task<Msg> {
        if self.chat.encoding || self.chat.attaching {
            return Task::none();
        }
        let Some((session, name, bytes)) = self.chat.attach_queue.pop_front() else { return Task::none() };
        if self.selected.as_deref() != Some(session.as_str()) || self.gateway.is_none() {
            return self.pump_images();
        }
        self.chat.encoding = true;
        self.chat.notice = Some("画像を添付中…".into());
        Task::perform(encode_image(session, name, bytes), |(session, name, result)| Msg::ImageOp(ImageMsg::Encoded { session, name, result }))
    }

    fn begin_attach(&mut self, session: String, name: String, encoded: images::Encoded) -> Task<Msg> {
        let params = json!({"session_id": session, "content_base64": encoded.base64, "filename": name});
        let purpose = Call::AttachImage { session, name, thumb: encoded.thumb };
        if self.call("image.attach_bytes", params, Decode::Value, purpose) {
            self.chat.attaching = true;
        } else {
            self.chat.notice = Some("画像を添付できませんでした".into());
        }
        Task::none()
    }

    pub(super) fn on_image_attached(&mut self, session: String, fallback: String, thumb: Raster, reply: Reply) -> Task<Msg> {
        self.chat.attaching = false;
        let notice = match reply {
            Reply::Value(result) if result.get("attached").and_then(serde_json::Value::as_bool) == Some(true) => {
                let path = text_of(&result, "path");
                if path.is_empty() || self.selected.as_deref() != Some(session.as_str()) {
                    Some("画像を添付できませんでした".into())
                } else {
                    let given = text_of(&result, "name");
                    let name = if given.is_empty() { fallback } else { given };
                    self.chat.attachments.push(Attachment { path, name, thumb });
                    None
                }
            }
            Reply::Failed(reason) => Some(format!("画像を添付できませんでした（{reason}）")),
            _ => Some("画像を添付できませんでした".into()),
        };
        if self.selected.as_deref() == Some(session.as_str()) {
            self.chat.notice = notice;
        }
        self.pump_images()
    }

    fn detach_image(&mut self, path: String) -> Task<Msg> {
        let Some(session) = self.selected.clone() else { return Task::none() };
        if self.chat.attaching || self.gateway.is_none() {
            return Task::none();
        }
        let params = json!({"session_id": session, "path": path});
        self.call("image.detach", params, Decode::Value, Call::DetachImage { session, path });
        Task::none()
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
            if self.chat.notice.as_deref() == Some("画像を添付中…") {
                self.chat.notice = None;
            }
        } else {
            let reason = match reply {
                Reply::Failed(reason) => format!("（{reason}）"),
                _ => String::new(),
            };
            self.chat.notice = Some(format!("添付画像を解除できませんでした{reason}"));
        }
    }

    /// The pictures waiting to go with the next message.
    pub(super) fn attachment_bar(&self) -> Element<'_, Msg> {
        if self.chat.attachments.is_empty() {
            return column![].into();
        }
        let mut chips = column![].spacing(6);
        for item in &self.chat.attachments {
            let handle = handle_of(&item.thumb);
            let side = if self.opts.touch { 44.0 } else { 36.0 };
            // Cover fills the square; the frame clips the rest, so a wide picture cannot
            // draw past the chip's rounded border.
            let preview = container(
                image(handle).content_fit(iced::ContentFit::Cover).width(Length::Fill).height(Length::Fill),
            )
            .width(Length::Fixed(side))
            .height(Length::Fixed(side))
            .align_x(iced::alignment::Horizontal::Center)
            .align_y(iced::alignment::Vertical::Center)
            .clip(true);
            let label = text(format!("{}  ×", item.name)).size(12);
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
                text(format!("MEDIA // {name}  · 拡大")).size(11).style(text::secondary),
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

fn text_of(value: &serde_json::Value, key: &str) -> String {
    value.get(key).and_then(serde_json::Value::as_str).unwrap_or_default().to_string()
}

async fn encode_image(session: String, name: String, bytes: Vec<u8>) -> (String, String, Result<images::Encoded, String>) {
    let result = tokio::task::spawn_blocking(move || images::encode_for_upload(&bytes))
        .await
        .unwrap_or(Err("画像を添付できませんでした"))
        .map_err(str::to_string);
    (session, name, result)
}

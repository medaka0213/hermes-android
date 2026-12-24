//! The model, the reasoning effort and the working directory, and the todo list.
//!
//! `model.options` lists models, `session.mutate` changes the model, `config.set` the effort, and
//! `session.cwd.set` changes the directory to one `projects.list` offered. A todo list comes from
//! `todo.updated` and from the snapshot, and stays collapsed until it is opened.

use hermes_core::controls::{self, Applied, Choice, Folder, Switched};
use iced::widget::{Column, column, container, row, scrollable, text, text_input};
use iced::{Element, Fill, Task};

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Busy {
    Models,
    Folders,
    Model,
    Effort,
    Folder,
}

#[derive(Debug, Clone, Default)]
pub(super) enum Picker {
    #[default]
    Closed,
    Models(ModelPicker),
    Effort,
    Folders(Vec<Folder>),
    /// The Gateway asks before it changes to this model; `token` is the yes.
    Confirm { model: String, provider: String, token: String, message: String },
}

/// The models, and which of them the search keeps.
#[derive(Debug, Clone, Default)]
pub(super) struct ModelPicker {
    pub choices: Vec<Choice>,
    query: String,
    /// The one the arrow keys are on, counted among those shown.
    at: usize,
}

/// A line of the model list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Line<'a> {
    Provider(&'a str),
    /// Counted among those shown, and its place in `choices`.
    Model(usize, usize),
}

impl ModelPicker {
    pub(super) fn new(choices: Vec<Choice>) -> Self {
        let at = choices.iter().position(|c| c.active).unwrap_or(0);
        Self { choices, query: String::new(), at }
    }

    /// The places in `choices` of the models the search keeps.
    fn shown(&self) -> Vec<usize> {
        let query = self.query.trim().to_lowercase();
        (0..self.choices.len()).filter(|&i| self.choices[i].matches(&query)).collect()
    }

    /// The models shown, each provider's under its name.
    fn lines(&self) -> Vec<Line<'_>> {
        let mut lines = Vec::new();
        let mut provider = None;
        for (nth, index) in self.shown().into_iter().enumerate() {
            let choice = &self.choices[index];
            if provider != Some(&choice.provider) {
                provider = Some(&choice.provider);
                if !choice.provider_name.is_empty() {
                    lines.push(Line::Provider(&choice.provider_name));
                }
            }
            lines.push(Line::Model(nth, index));
        }
        lines
    }

    /// How far down the list the model the arrow keys are on begins, for rows of these heights.
    fn offset(&self, head: f32, row: f32) -> f32 {
        let above = self.lines().into_iter().take_while(|line| !matches!(line, Line::Model(nth, _) if *nth == self.at));
        above.map(|line| if matches!(line, Line::Provider(_)) { head } else { row }).sum()
    }
}

fn model_query_id() -> iced::widget::Id {
    iced::widget::Id::new("model-query")
}

#[derive(Debug, Clone)]
pub enum ControlMsg {
    Models,
    Effort,
    Folder,
    ModelQuery(String),
    /// Moves the arrow keys' place in the model list.
    Step(i32),
    /// Changes to the model the arrow keys are on.
    ChooseMarked,
    /// By its place in the list as it came.
    ChooseModel(usize),
    ConfirmModel,
    ChooseEffort(String),
    ChooseFolder(usize),
    Close,
    ToggleTodos,
}

impl App {
    pub(super) fn on_control(&mut self, msg: ControlMsg) -> Task<Msg> {
        match msg {
            ControlMsg::Models => self.ask_models(),
            ControlMsg::Effort => {
                if self.controls_free(false) {
                    self.chat.picker = Picker::Effort;
                }
            }
            ControlMsg::Folder => self.ask_folders(),
            ControlMsg::ModelQuery(query) => {
                if let Picker::Models(picker) = &mut self.chat.picker {
                    picker.query = query;
                    let shown = picker.shown();
                    // What is in use, while it is among them; otherwise the first match.
                    let using = shown.iter().position(|&i| picker.choices[i].active);
                    picker.at = using.filter(|_| picker.query.trim().is_empty()).unwrap_or(0);
                    return self.reveal_model();
                }
            }
            ControlMsg::Step(by) => {
                if let Picker::Models(picker) = &mut self.chat.picker {
                    let last = picker.shown().len().saturating_sub(1);
                    picker.at = picker.at.saturating_add_signed(by as isize).min(last);
                    return self.reveal_model();
                }
            }
            ControlMsg::ChooseMarked => {
                if let Picker::Models(picker) = &self.chat.picker {
                    if let Some(index) = picker.shown().get(picker.at).copied() {
                        self.choose_model(index);
                        return self.focus_composer();
                    }
                }
            }
            ControlMsg::ChooseModel(index) => {
                self.choose_model(index);
                return self.focus_composer();
            }
            ControlMsg::ConfirmModel => {
                if let Picker::Confirm { model, provider, token, .. } = self.chat.picker.clone() {
                    self.set_model(model, provider, Some(token));
                }
            }
            ControlMsg::ChooseEffort(level) => self.set_effort(level),
            ControlMsg::ChooseFolder(index) => self.set_folder(index),
            ControlMsg::Close => {
                self.close_picker();
                return self.focus_composer();
            }
            ControlMsg::ToggleTodos => self.chat.todos_open = !self.chat.todos_open,
        }
        Task::none()
    }

    /// Closes the list of models, efforts or folders. True if one was open.
    pub(super) fn close_picker(&mut self) -> bool {
        self.chat.pending_folders.clear();
        !matches!(std::mem::take(&mut self.chat.picker), Picker::Closed)
    }

    /// Back to typing, on a keyboard of its own.
    pub(super) fn focus_composer(&self) -> Task<Msg> {
        if self.opts.touch || self.selected.is_none() { Task::none() } else { operation::focus(chat::composer_id()) }
    }

    /// The heights of a provider's name and of a model, in the model list.
    fn model_heights(&self) -> (f32, f32) {
        if self.opts.touch { (32.0, 48.0) } else { (28.0, 30.0) }
    }

    /// Scrolls the model list so that the model the arrow keys are on is in view, with some of
    /// what is around it.
    fn reveal_model(&self) -> Task<Msg> {
        let Picker::Models(picker) = &self.chat.picker else { return Task::none() };
        let (head, row) = self.model_heights();
        let y = (picker.offset(head, row) - self.picker_height() * 0.35).max(0.0);
        operation::scroll_to(picker_scroller_id(), scrollable::AbsoluteOffset { x: 0.0, y })
    }

    /// How tall the list of a picker may be.
    fn picker_height(&self) -> f32 {
        ((self.height - self.insets.top - self.insets.bottom) * 0.45).clamp(110.0, 360.0)
    }

    fn controls_free(&self, folder: bool) -> bool {
        let live = self.chat.live.as_ref();
        let running = live.is_some_and(|l| l.running);
        self.gateway.is_some()
            && live.is_some()
            && !self.opening
            && !self.chat.image_busy()
            && self.chat.sending.is_none()
            && self.chat.control_busy.is_none()
            && !(folder && running)
    }

    fn ask_models(&mut self) {
        if !self.controls_free(false) {
            return;
        }
        let Some(session) = self.chat.live.as_ref().map(|l| l.session_id.clone()) else { return };
        self.chat.control_busy = Some(Busy::Models);
        self.chat.picker = Picker::Closed;
        if !self.call("model.options", json!({"session_id": session}), Decode::Value, Call::ModelOptions { session }) {
            self.chat.control_busy = None;
            self.chat.notice = Some("モデル一覧を取得できませんでした".into());
        }
    }

    pub(super) fn on_model_options(&mut self, session: &str, reply: Reply) -> Task<Msg> {
        if self.chat.control_busy == Some(Busy::Models) {
            self.chat.control_busy = None;
        }
        if self.selected.as_deref() != Some(session) {
            return Task::none();
        }
        let Reply::Value(result) = reply else {
            self.chat.notice = Some("モデル一覧を取得できませんでした".into());
            return Task::none();
        };
        let Some((active, choices)) = controls::model_choices(&result) else {
            self.chat.notice = Some("モデル一覧を取得できませんでした".into());
            return Task::none();
        };
        if !active.is_empty() {
            if let Some(live) = &mut self.chat.live {
                live.model = active;
            }
        }
        if choices.is_empty() {
            self.chat.notice = Some("利用可能なモデルを取得できませんでした。".into());
            return Task::none();
        }
        self.chat.notice = None;
        if !self.chat.controls_open {
            // The panel is closed: keep the active model but don't reopen the list.
            return Task::none();
        }
        self.chat.picker = Picker::Models(ModelPicker::new(choices));
        let reveal = self.reveal_model();
        // By touch the keyboard would cover the list: it comes when the field is tapped.
        if self.opts.touch { reveal } else { Task::batch([operation::focus(model_query_id()), reveal]) }
    }

    fn choose_model(&mut self, index: usize) {
        let Picker::Models(picker) = &self.chat.picker else { return };
        let Some(choice) = picker.choices.get(index).cloned() else { return };
        self.set_model(choice.value, choice.provider, None);
    }

    /// Asks for the model, once more with `token` when the Gateway asked first.
    fn set_model(&mut self, model: String, provider: String, token: Option<String>) {
        let Some(session) = self.selected.clone().filter(|_| self.gateway.is_some()) else { return };
        let Some(generation) = self.chat.live.as_ref().map(|l| l.execution_generation.max(0) as u64) else { return };
        self.chat.picker = Picker::Closed;
        self.chat.notice = None;
        self.chat.control_busy = Some(Busy::Model);
        let change = list::Mutation::Model { model, provider, token };
        if !self.mutate(session, change, 0, Some(generation), false) {
            self.chat.control_busy = None;
            self.chat.notice = Some("モデルを変更できませんでした".into());
        }
    }

    /// The change of the model was refused, or could not be sent again.
    pub(super) fn model_refused(&mut self, session: &str, why: String) {
        if self.selected.as_deref() == Some(session) && self.chat.control_busy == Some(Busy::Model) {
            self.chat.control_busy = None;
        }
        self.note(session, why);
    }

    pub(super) fn on_model_set(&mut self, session: &str, model: String, provider: String, token: Option<String>, result: &serde_json::Value) {
        if self.selected.as_deref() != Some(session) {
            return;
        }
        if self.chat.control_busy == Some(Busy::Model) {
            self.chat.control_busy = None;
        }
        let value = match controls::switched(result) {
            // Asked again although it was answered: what was agreed to is not what would be done.
            Switched::Confirm { .. } if token.is_some() => {
                self.chat.notice = Some("モデルの状況が変わったため、変更しませんでした。もう一度選んでください。".into());
                return;
            }
            Switched::Confirm { token, message } => {
                let message = if message.is_empty() { format!("{} に変更しますか？", controls::short_model(&model)) } else { message };
                self.chat.controls_open = true;
                self.chat.picker = Picker::Confirm { model, provider, token, message };
                return;
            }
            Switched::Done(value) => value.unwrap_or(model),
        };
        let running = self.chat.live.as_ref().is_some_and(|l| l.running);
        if let Some(live) = &mut self.chat.live {
            live.model = value.clone();
        }
        let when = if running { "（次の返信から）" } else { "" };
        self.chat.notice = Some(format!("モデルを変更しました：{}{when}", controls::short_model(&value)));
    }

    fn set_effort(&mut self, level: String) {
        let Some(session) = self.selected.clone().filter(|_| self.gateway.is_some()) else { return };
        self.chat.picker = Picker::Closed;
        self.chat.control_busy = Some(Busy::Effort);
        let params = json!({"key": "reasoning", "value": level, "session_id": session, "scope": "session"});
        if !self.call("config.set", params, Decode::Value, Call::SetEffort { session, level }) {
            self.chat.control_busy = None;
            self.chat.notice = Some("推論強度を変更できませんでした".into());
        }
    }

    pub(super) fn on_effort_set(&mut self, session: &str, level: &str, reply: Reply) {
        if self.chat.control_busy == Some(Busy::Effort) {
            self.chat.control_busy = None;
        }
        if self.selected.as_deref() != Some(session) {
            return;
        }
        let result = match reply {
            Reply::Value(result) => result,
            Reply::Failed(reason) => {
                self.chat.notice = Some(format!("推論強度を変更できませんでした（{}）", say(&reason)));
                return;
            }
            _ => return,
        };
        let Some(Applied { value }) = controls::config_applied(&result) else {
            self.chat.notice = Some("推論強度を変更できませんでした".into());
            return;
        };
        let effort = if level == "default" { String::new() } else if value.is_empty() { level.to_string() } else { value };
        if let Some(live) = &mut self.chat.live {
            live.set_effort(effort.clone());
        }
        self.chat.notice = Some(format!("推論強度：{}", controls::effort_name(&effort)));
    }

    fn ask_folders(&mut self) {
        if !self.controls_free(true) {
            return;
        }
        let Some(session) = self.chat.live.as_ref().map(|l| l.session_id.clone()) else { return };
        self.chat.control_busy = Some(Busy::Folders);
        self.chat.picker = Picker::Closed;
        if !self.call("projects.list", json!({}), Decode::Value, Call::ListFolders { session }) {
            self.chat.control_busy = None;
            self.chat.notice = Some("プロジェクト一覧を取得できませんでした。".into());
        }
    }

    pub(super) fn on_folders(&mut self, session: &str, reply: Reply) {
        if self.chat.control_busy == Some(Busy::Folders) {
            self.chat.control_busy = None;
        }
        if self.selected.as_deref() != Some(session) {
            return;
        }
        let Reply::Value(result) = reply else {
            self.chat.notice = Some("プロジェクト一覧を取得できませんでした。".into());
            return;
        };
        let Some(folders) = controls::project_folders(&result) else {
            self.chat.notice = Some("プロジェクト一覧を取得できませんでした。".into());
            return;
        };
        if folders.is_empty() {
            self.chat.notice = Some("サーバーにプロジェクトが登録されていません。".into());
            return;
        }
        self.chat.notice = None;
        if !self.chat.controls_open {
            // The panel is closed: don't reopen the folder list.
            return;
        }
        self.chat.pending_folders = folders.clone();
        self.chat.picker = Picker::Folders(folders);
    }

    fn set_folder(&mut self, index: usize) {
        let Some(folder) = self.chat.pending_folders.get(index).cloned() else { return };
        let Some(session) = self.selected.clone().filter(|_| self.gateway.is_some()) else { return };
        if self.chat.live.as_ref().is_some_and(|l| l.running) {
            return;
        }
        self.chat.picker = Picker::Closed;
        self.chat.control_busy = Some(Busy::Folder);
        let params = json!({"session_id": session, "cwd": folder.path});
        if !self.call("session.cwd.set", params, Decode::Value, Call::SetCwd { session, path: folder.path, name: folder.name }) {
            self.chat.control_busy = None;
            self.chat.notice = Some("作業フォルダーを変更できませんでした。".into());
        }
    }

    pub(super) fn on_cwd_set(&mut self, session: &str, path: String, name: String, reply: Reply) {
        if self.chat.control_busy == Some(Busy::Folder) {
            self.chat.control_busy = None;
        }
        if self.selected.as_deref() != Some(session) {
            return;
        }
        if let Reply::Failed(reason) = reply {
            self.chat.notice = Some(format!("作業フォルダーを変更できませんでした（{}）", say(&reason)));
            return;
        }
        if let Some(live) = &mut self.chat.live {
            live.cwd = path.clone();
            live.project = name;
            live.branch.clear();
        }
        self.chat.notice = Some(format!("作業フォルダー：{}", controls::short_path(&path)));
    }

    /// The model, the effort, the working folder and the image button, shown when the composer's
    /// controls are expanded. The toggle that opens and collapses them sits beside the input.
    pub(super) fn controls_panel(&self) -> Element<'_, Msg> {
        let Some(live) = &self.chat.live else { return column![].into() };
        let free = self.controls_free(false);
        let model = match self.chat.control_busy {
            Some(Busy::Models | Busy::Model) => "…".to_string(),
            _ => controls::model_label(&live.model),
        };
        let effort = controls::effort_label(&live.effort);
        let folder = match self.chat.control_busy {
            Some(Busy::Folders | Busy::Folder) => "…".to_string(),
            _ => controls::cwd_label(&live.project, &live.cwd, &live.branch),
        };
        let running = live.running;
        let model_msg = free.then_some(Msg::Control(ControlMsg::Models));
        let effort_msg = (free && self.chat.control_busy != Some(Busy::Effort)).then_some(Msg::Control(ControlMsg::Effort));
        // controls_free(false) ignores running; the folder is refused while a turn runs.
        let folder_msg = (free && !running && !matches!(self.chat.control_busy, Some(Busy::Folders | Busy::Folder))).then_some(Msg::Control(ControlMsg::Folder));
        let model = self.command(model, model_msg, false);
        let effort = self.command(effort, effort_msg, false);
        let folder = self.command(folder, folder_msg, false);
        let tasks = self.command("処理", self.gateway.is_some().then_some(Msg::Tasks(super::tasks::TaskMsg::Open)), false);
        let voice = self.record_button();
        if self.narrow() {
            // What is chosen by name takes a line; the short ones share one.
            let short = row![self.image_attach_button()].push(self.file_attach_button()).push(voice).push(tasks);
            column![model, effort, folder, short.spacing(6).wrap()].spacing(4).width(Fill).into()
        } else {
            let all = row![model, effort, folder, self.image_attach_button()].push(self.file_attach_button()).push(voice).push(tasks);
            all.spacing(8).wrap().into()
        }
    }

    /// Whether something can be attached now: the same idle and busy rules as the composer's send
    /// path.
    fn attach_free(&self) -> bool {
        let live = self.chat.live.as_ref();
        let waiting = live.is_some_and(|l| l.waiting());
        let steering = self.selected.as_ref().is_some_and(|s| self.chat.steering.contains(s));
        let idle = self.gateway.is_some() && live.is_some()
            && self.chat.sending.is_none() && !steering && !waiting && !self.chat.image_busy();
        idle && !self.chat.answering()
    }

    fn file_attach_button(&self) -> Option<Element<'_, Msg>> {
        self.opts.pick_files?;
        let pick = self.attach_free().then_some(Msg::ImageOp(super::images::ImageMsg::PickFiles));
        Some(self.command("ファイル", pick, false))
    }

    fn image_attach_button(&self) -> Element<'_, Msg> {
        let can_attach = self.attach_free() && self.opts.pick_images.is_some();
        let label = if self.chat.image_busy() { "添付中…" } else { "画像" };
        self.command(label, can_attach.then_some(Msg::ImageOp(super::images::ImageMsg::Pick)), false)
    }

    pub(super) fn picker_view(&self) -> Element<'_, Msg> {
        let body: Element<'_, Msg> = match &self.chat.picker {
            Picker::Closed => return column![].into(),
            Picker::Models(picker) => return self.model_list(picker),
            Picker::Effort => {
                let effort = self.chat.live.as_ref().map(|l| l.effort.as_str()).unwrap_or("");
                let rows = controls::EFFORTS
                    .iter()
                    .map(|level| {
                        let mark = if *level == effort || (*level == "default" && effort.is_empty()) { "● " } else { "   " };
                        (format!("{mark}{}", controls::effort_name(level)), Msg::Control(ControlMsg::ChooseEffort((*level).to_string())))
                    })
                    .collect();
                self.choice_list("推論強度", rows)
            }
            Picker::Folders(folders) => {
                let cwd = self.chat.live.as_ref().map(|l| l.cwd.as_str()).unwrap_or("");
                let rows = folders.iter().enumerate().map(|(i, folder)| (controls::folder_label(folder, cwd), Msg::Control(ControlMsg::ChooseFolder(i)))).collect();
                self.choice_list("作業フォルダーを変更", rows)
            }
            Picker::Confirm { message, .. } => {
                let ok = self.command("変更する", Some(Msg::Control(ControlMsg::ConfirmModel)), true);
                let cancel = self.command("キャンセル", Some(Msg::Control(ControlMsg::Close)), false);
                column![text("モデル切替の確認").size(14), text(message.as_str()).size(13), row![ok, cancel].spacing(8)].spacing(8).into()
            }
        };
        let close = self.command("閉じる", Some(Msg::Control(ControlMsg::Close)), false);
        let list = scrollable(column![body, close].spacing(6)).id(picker_scroller_id());
        self.picker_touch(container(list).max_height(self.picker_height()).padding([4, 0]).width(Fill).into())
    }

    /// A flick that starts on a picker scrolls the picker, not the conversation behind it.
    fn picker_touch<'a>(&self, picker: Element<'a, Msg>) -> Element<'a, Msg> {
        if self.opts.touch { crate::touch::on_hold(picker, Msg::PickerTouched) } else { picker }
    }

    /// The models under their providers, with a search field above them that does not scroll away.
    fn model_list<'a>(&'a self, picker: &'a ModelPicker) -> Element<'a, Msg> {
        let (head, height) = self.model_heights();
        let search = text_input("モデルを検索", &picker.query)
            .id(model_query_id())
            .on_input(|query| Msg::Control(ControlMsg::ModelQuery(query)))
            .on_submit(Msg::Control(ControlMsg::ChooseMarked))
            .size(14)
            .padding(self.target([7, 10], [12, 12]));
        let search: Element<'_, Msg> = if self.opts.touch { crate::touch::tap_as_click(search) } else { search.into() };
        let close = self.command("閉じる", Some(Msg::Control(ControlMsg::Close)), false);
        let mut list = Column::new().width(Fill);
        let lines = picker.lines();
        if lines.is_empty() {
            list = list.push(container(text("一致するモデルがありません").size(13).style(text::secondary)).padding([8, 10]));
        }
        for line in lines {
            list = list.push(match line {
                Line::Provider(name) => Element::from(
                    container(text(name).size(13).style(text::secondary).wrapping(text::Wrapping::None))
                        .padding([0, 10])
                        .align_y(iced::alignment::Vertical::Bottom)
                        .height(head)
                        .width(Fill)
                        .clip(true),
                ),
                Line::Model(nth, index) => {
                    let choice = &picker.choices[index];
                    let mark = text(if choice.active { "●" } else { "" }).size(10).width(14);
                    let name = text(choice.value.as_str()).size(14).wrapping(text::Wrapping::None);
                    let line = row![mark, name].spacing(4).align_y(iced::Alignment::Center);
                    let marked = nth == picker.at && !self.opts.touch;
                    self.offer(line, Msg::Control(ControlMsg::ChooseModel(index)), marked, height)
                }
            });
        }
        let list = scrollable(list).id(picker_scroller_id()).width(Fill);
        let list = container(list).max_height(self.picker_height()).style(container::bordered_box);
        let top = row![container(search).width(Fill), close].spacing(8).align_y(iced::Alignment::Center);
        self.picker_touch(column![top, list].spacing(6).padding([4, 0]).width(Fill).into())
    }

    /// One of several things to choose, in a list of rows of one height. `marked`: the arrow keys
    /// are on it.
    pub(super) fn offer<'a>(&self, content: impl Into<Element<'a, Msg>>, msg: Msg, marked: bool, height: f32) -> Element<'a, Msg> {
        let line = container(content).align_y(iced::alignment::Vertical::Center).height(height).width(Fill).padding([0, 10]).clip(true);
        if self.opts.touch {
            return access::pressable(mouse_area(line).on_release(Msg::Tap(Box::new(msg))));
        }
        let style = move |theme: &Theme, status| {
            let palette = theme.extended_palette();
            let background = match status {
                _ if marked => Some(palette.primary.weak),
                button::Status::Hovered | button::Status::Pressed => Some(palette.background.strong),
                _ => None,
            };
            button::Style {
                background: background.map(|pair| pair.color.into()),
                text_color: background.map_or(palette.background.base.text, |pair| pair.text),
                ..button::Style::default()
            }
        };
        button(line).padding(0).width(Fill).style(style).on_press(msg).into()
    }

    fn choice_list<'a>(&'a self, title: &'a str, rows: Vec<(String, Msg)>) -> Element<'a, Msg> {
        let mut list = column![text(title).size(13).style(text::secondary)].spacing(4);
        for (label, msg) in rows {
            list = list.push(self.command(label, Some(msg), false));
        }
        list.into()
    }

    /// The conversation's todo list, collapsed to one line until it is opened.
    pub(super) fn todo_card(&self) -> Element<'_, Msg> {
        let Some(items) = self.chat.live.as_ref().map(|l| l.todos.as_slice()).filter(|items| !items.is_empty()) else {
            return column![].into();
        };
        let open = self.chat.todos_open;
        let head = self.command(transcript::todo_title(items, open), Some(Msg::Control(ControlMsg::ToggleTodos)), false);
        if !open {
            return container(head).padding([0, 10]).width(Fill).into();
        }
        let mut lines = column![].spacing(2);
        for item in items {
            let line = text(transcript::todo_line(item)).size(13);
            let line = if item.done { line.style(text::secondary) } else if item.in_progress { line.style(text::success) } else { line };
            lines = lines.push(line);
        }
        container(column![head, lines].spacing(4)).padding(iced::Padding { top: 0.0, right: 10.0, bottom: 4.0, left: 10.0 }).width(Fill).into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choice(provider: &str, value: &str, active: bool) -> Choice {
        Choice { value: value.into(), provider: provider.into(), provider_name: provider.to_uppercase(), active }
    }

    #[test]
    fn the_model_list_is_grouped_searched_and_starts_at_the_one_in_use() {
        let mut picker = ModelPicker::new(vec![choice("a", "one", false), choice("a", "two", false), choice("b", "two", true)]);
        assert_eq!(picker.at, 2);
        assert_eq!(picker.offset(28.0, 30.0), 28.0 * 2.0 + 30.0 * 2.0);
        assert_eq!(picker.lines()[0], Line::Provider("A"));
        assert_eq!(picker.lines()[3], Line::Provider("B"));
        picker.query = "TWO b".into();
        assert_eq!(picker.shown(), vec![2]);
        assert_eq!(picker.lines(), vec![Line::Provider("B"), Line::Model(0, 2)]);
        picker.query = "none".into();
        assert!(picker.lines().is_empty());
    }
}

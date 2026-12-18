//! The model, the reasoning effort and the working directory, and the todo list.
//!
//! `model.options` lists models, `config.set` changes the model or the effort, and `session.cwd.set`
//! changes the directory to one `projects.list` offered. A todo list comes from `todo.updated` and
//! from the snapshot, and stays collapsed until it is opened.

use hermes_core::controls::{self, Applied, Choice, Folder};
use iced::widget::{column, container, row, scrollable, text};
use iced::{Element, Fill, Length, Task};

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
    Models(Vec<Choice>),
    Effort,
    Folders(Vec<Folder>),
    Confirm {
        model: String,
        message: String,
    },
}

#[derive(Debug, Clone)]
pub enum ControlMsg {
    Models,
    Effort,
    Folder,
    ChooseModel(String),
    ConfirmModel(String),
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
            ControlMsg::ChooseModel(model) => self.set_model(model, false),
            ControlMsg::ConfirmModel(model) => self.set_model(model, true),
            ControlMsg::ChooseEffort(level) => self.set_effort(level),
            ControlMsg::ChooseFolder(index) => self.set_folder(index),
            ControlMsg::Close => {
                self.chat.picker = Picker::Closed;
                self.chat.pending_folders.clear();
            }
            ControlMsg::ToggleTodos => self.chat.todos_open = !self.chat.todos_open,
        }
        Task::none()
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
        let Some(session) = self.chat.live.as_ref().map(|l| l.session_id.clone()) else {
            return;
        };
        self.chat.control_busy = Some(Busy::Models);
        self.chat.picker = Picker::Closed;
        if !self.call(
            "model.options",
            json!({"session_id": session}),
            Decode::Value,
            Call::ModelOptions { session },
        ) {
            self.chat.control_busy = None;
            self.chat.notice = Some("モデル一覧を取得できませんでした".into());
        }
    }

    pub(super) fn on_model_options(&mut self, session: &str, reply: Reply) {
        if self.chat.control_busy == Some(Busy::Models) {
            self.chat.control_busy = None;
        }
        if self.selected.as_deref() != Some(session) {
            return;
        }
        let Reply::Value(result) = reply else {
            self.chat.notice = Some("モデル一覧を取得できませんでした".into());
            return;
        };
        let Some((active, choices)) = controls::model_choices(&result) else {
            self.chat.notice = Some("モデル一覧を取得できませんでした".into());
            return;
        };
        if !active.is_empty() {
            if let Some(live) = &mut self.chat.live {
                live.model = active;
            }
        }
        if choices.is_empty() {
            self.chat.notice = Some("利用可能なモデルを取得できませんでした。".into());
            return;
        }
        self.chat.notice = None;
        self.chat.picker = Picker::Models(choices);
    }

    fn set_model(&mut self, model: String, confirmed: bool) {
        let Some(session) = self.selected.clone().filter(|_| self.gateway.is_some()) else {
            return;
        };
        let mut params = json!({"key": "model", "value": model, "session_id": session});
        if confirmed {
            params["confirm_expensive_model"] = json!(true);
        }
        self.chat.picker = Picker::Closed;
        self.chat.control_busy = Some(Busy::Model);
        if !self.call(
            "config.set",
            params,
            Decode::Value,
            Call::SetModel { session, model },
        ) {
            self.chat.control_busy = None;
            self.chat.notice = Some("モデルを変更できませんでした".into());
        }
    }

    pub(super) fn on_model_set(&mut self, session: &str, model: String, reply: Reply) {
        if self.chat.control_busy == Some(Busy::Model) {
            self.chat.control_busy = None;
        }
        if self.selected.as_deref() != Some(session) {
            return;
        }
        let Reply::Value(result) = &reply else {
            let reason = match reply {
                Reply::Failed(reason) => format!("（{reason}）"),
                _ => String::new(),
            };
            self.chat.notice = Some(format!("モデルを変更できませんでした{reason}"));
            return;
        };
        let Some(applied) = controls::config_applied(result) else {
            self.chat.notice = Some("モデルを変更できませんでした".into());
            return;
        };
        if applied.confirm_required {
            let message = if applied.confirm_message.is_empty() {
                model.clone()
            } else {
                applied.confirm_message
            };
            self.chat.picker = Picker::Confirm { model, message };
            return;
        }
        let value = if applied.value.is_empty() {
            model
        } else {
            applied.value
        };
        if let Some(live) = &mut self.chat.live {
            live.model = value.clone();
        }
        self.chat.notice = Some(format!(
            "モデルを変更しました：{}",
            controls::short_model(&value)
        ));
    }

    fn set_effort(&mut self, level: String) {
        let Some(session) = self.selected.clone().filter(|_| self.gateway.is_some()) else {
            return;
        };
        self.chat.picker = Picker::Closed;
        self.chat.control_busy = Some(Busy::Effort);
        let params =
            json!({"key": "reasoning", "value": level, "session_id": session, "scope": "session"});
        if !self.call(
            "config.set",
            params,
            Decode::Value,
            Call::SetEffort { session, level },
        ) {
            self.chat.control_busy = None;
            self.chat.notice = Some("モデルを変更できませんでした".into());
        }
    }

    pub(super) fn on_effort_set(&mut self, session: &str, level: &str, reply: Reply) {
        if self.chat.control_busy == Some(Busy::Effort) {
            self.chat.control_busy = None;
        }
        if self.selected.as_deref() != Some(session) {
            return;
        }
        let Reply::Value(result) = reply else {
            self.chat.notice = Some("モデルを変更できませんでした".into());
            return;
        };
        let Some(Applied { value, .. }) = controls::config_applied(&result) else {
            self.chat.notice = Some("モデルを変更できませんでした".into());
            return;
        };
        let effort = if level == "default" {
            String::new()
        } else if value.is_empty() {
            level.to_string()
        } else {
            value
        };
        if let Some(live) = &mut self.chat.live {
            live.effort = effort.clone();
        }
        self.chat.notice = Some(format!("推論強度：{}", controls::effort_name(&effort)));
    }

    fn ask_folders(&mut self) {
        if !self.controls_free(true) {
            return;
        }
        let Some(session) = self.chat.live.as_ref().map(|l| l.session_id.clone()) else {
            return;
        };
        self.chat.control_busy = Some(Busy::Folders);
        self.chat.picker = Picker::Closed;
        if !self.call(
            "projects.list",
            json!({}),
            Decode::Value,
            Call::ListFolders { session },
        ) {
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
        self.chat.pending_folders = folders.clone();
        self.chat.picker = Picker::Folders(folders);
    }

    fn set_folder(&mut self, index: usize) {
        let Some(folder) = self.chat.pending_folders.get(index).cloned() else {
            return;
        };
        let Some(session) = self.selected.clone().filter(|_| self.gateway.is_some()) else {
            return;
        };
        if self.chat.live.as_ref().is_some_and(|l| l.running) {
            return;
        }
        self.chat.picker = Picker::Closed;
        self.chat.control_busy = Some(Busy::Folder);
        let params = json!({"session_id": session, "cwd": folder.path});
        if !self.call(
            "session.cwd.set",
            params,
            Decode::Value,
            Call::SetCwd {
                session,
                path: folder.path,
                name: folder.name,
            },
        ) {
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
        if !matches!(reply, Reply::Value(_)) {
            self.chat.notice = Some("作業フォルダーを変更できませんでした。".into());
            return;
        }
        if let Some(live) = &mut self.chat.live {
            live.cwd = path.clone();
            live.project = name;
            live.branch.clear();
        }
        self.chat.notice = Some(format!("作業フォルダー：{}", controls::short_path(&path)));
    }

    pub(super) fn control_bar(&self) -> Element<'_, Msg> {
        let Some(live) = &self.chat.live else {
            return column![].into();
        };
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
        let effort_msg = (free && self.chat.control_busy != Some(Busy::Effort))
            .then_some(Msg::Control(ControlMsg::Effort));
        // controls_free(false) ignores running; the folder is refused while a turn runs.
        let folder_msg = (free
            && !running
            && !matches!(self.chat.control_busy, Some(Busy::Folders | Busy::Folder)))
        .then_some(Msg::Control(ControlMsg::Folder));
        let model = self.command(model, model_msg, false);
        let effort = self.command(effort, effort_msg, false);
        let folder = self.command(folder, folder_msg, false);
        if self.narrow() {
            column![model, effort, folder].spacing(4).width(Fill).into()
        } else {
            row![model, effort, folder].spacing(8).into()
        }
    }

    pub(super) fn picker_view(&self) -> Element<'_, Msg> {
        let body: Element<'_, Msg> = match &self.chat.picker {
            Picker::Closed => return column![].into(),
            Picker::Models(choices) => self.choice_list(
                "モデルを選択",
                choices
                    .iter()
                    .map(|c| {
                        (
                            c.label.clone(),
                            Msg::Control(ControlMsg::ChooseModel(c.value.clone())),
                        )
                    })
                    .collect(),
            ),
            Picker::Effort => {
                let effort = self
                    .chat
                    .live
                    .as_ref()
                    .map(|l| l.effort.as_str())
                    .unwrap_or("");
                let rows = controls::EFFORTS
                    .iter()
                    .map(|level| {
                        let mark = if *level == effort || (*level == "default" && effort.is_empty())
                        {
                            "● "
                        } else {
                            "   "
                        };
                        (
                            format!("{mark}{}", controls::effort_name(level)),
                            Msg::Control(ControlMsg::ChooseEffort((*level).to_string())),
                        )
                    })
                    .collect();
                self.choice_list("推論強度", rows)
            }
            Picker::Folders(folders) => {
                let cwd = self
                    .chat
                    .live
                    .as_ref()
                    .map(|l| l.cwd.as_str())
                    .unwrap_or("");
                let rows = folders
                    .iter()
                    .enumerate()
                    .map(|(i, folder)| {
                        (
                            controls::folder_label(folder, cwd),
                            Msg::Control(ControlMsg::ChooseFolder(i)),
                        )
                    })
                    .collect();
                self.choice_list("作業フォルダーを変更", rows)
            }
            Picker::Confirm { model, message } => {
                let ok = self.command(
                    "変更する",
                    Some(Msg::Control(ControlMsg::ConfirmModel(model.clone()))),
                    true,
                );
                let cancel =
                    self.command("キャンセル", Some(Msg::Control(ControlMsg::Close)), false);
                column![
                    text("モデル切替の確認").size(14),
                    text(message.as_str()).size(13),
                    row![ok, cancel].spacing(8)
                ]
                .spacing(8)
                .into()
            }
        };
        let close = self.command("閉じる", Some(Msg::Control(ControlMsg::Close)), false);
        let list = column![body, close].spacing(6);
        let height =
            ((self.height - self.insets.top - self.insets.bottom) * 0.45).clamp(160.0, 360.0);
        container(scrollable(list).height(Length::Fixed(height)))
            .padding([4, 0])
            .width(Fill)
            .into()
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
        let Some(items) = self
            .chat
            .live
            .as_ref()
            .map(|l| l.todos.as_slice())
            .filter(|items| !items.is_empty())
        else {
            return column![].into();
        };
        let open = self.chat.todos_open;
        let head = self.command(
            transcript::todo_title(items, open),
            Some(Msg::Control(ControlMsg::ToggleTodos)),
            false,
        );
        if !open {
            return container(head).padding([0, 10]).width(Fill).into();
        }
        let mut lines = column![].spacing(2);
        for item in items {
            let line = text(transcript::todo_line(item)).size(13);
            let line = if item.done {
                line.style(text::secondary)
            } else if item.in_progress {
                line.style(text::success)
            } else {
                line
            };
            lines = lines.push(line);
        }
        container(column![head, lines].spacing(4))
            .padding(iced::Padding {
                top: 0.0,
                right: 10.0,
                bottom: 4.0,
                left: 10.0,
            })
            .width(Fill)
            .into()
    }
}

use super::*;
use protocol::files::{Browse, FileItem, Folder, FolderAction, Plan, Problem, Side, child};
use std::{collections::BTreeSet, path::Path, rc::Rc};

use FolderAction::*;
use gpui_component::{
    Disableable,
    menu::{ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem},
};

pub const DIVIDER: f32 = 7.;
#[derive(Clone, Copy)]
enum FileOp {
    Open,
    Agent,
    Pack,
    Extract,
    Relay(SessionId),
    Transfer,
    Copy,
    Cut,
    Paste,
    CopyName,
    CopyPath,
    UploadFolder,
    CreateFile,
    CreateFolder,
    Rename,
    Delete,
    Permissions,
}

enum LocalPick {
    Files,
    Folders,
    DownloadTo(Rc<[String]>),
}

#[derive(Clone)]
struct ResizeFiles;
impl Render for ResizeFiles {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

#[derive(Clone)]
struct DragFiles {
    session: SessionId,
    from: Side,
    directory: String,
    names: Rc<[String]>,
}

impl Render for DragFiles {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let p = theme::p();
        div()
            .px_3()
            .py_2()
            .rounded_md()
            .shadow_md()
            .bg(rgb(p.surface))
            .border_1()
            .border_color(rgb(p.accent))
            .flex()
            .items_center()
            .gap_2()
            .text_sm()
            .text_color(rgb(p.accent_text))
            .child(if self.from == Side::Local {
                "上传"
            } else {
                "下载"
            })
            .child(
                div()
                    .max_w(px(240.))
                    .truncate()
                    .text_color(rgb(p.text))
                    .child(if self.names.len() == 1 {
                        self.names[0].clone()
                    } else {
                        format!("{} 项", self.names.len())
                    }),
            )
    }
}

#[derive(Clone, Copy, PartialEq)]
enum FileOrder {
    Name,
    NameDesc,
    Smallest,
    Largest,
    Recent,
}

impl FileOrder {
    fn apply(self, folder: &mut Folder) {
        folder.entries.sort_by(|a, b| {
            b.dir
                .cmp(&a.dir)
                .then_with(|| match self {
                    Self::Name => a.name.cmp(&b.name),
                    Self::NameDesc => b.name.cmp(&a.name),
                    Self::Smallest => a.size.cmp(&b.size),
                    Self::Largest => b.size.cmp(&a.size),
                    Self::Recent => b.modified.cmp(&a.modified),
                })
                .then_with(|| a.name.cmp(&b.name))
        });
    }
}

pub struct Pane {
    path: Entity<InputState>,
    new_name: Entity<InputState>,
    filter: Entity<InputState>,
    action: Option<FolderAction>,
    clipboard: Option<FolderAction>,
    order: FileOrder,
    show_dotfiles: bool,
    details: bool,
    needs_refresh: bool,
    editing: bool,
    filtering: bool,
    history: Vec<String>,
    position: usize,
    navigating: Option<usize>,
    visible: bool,
    prompt: Option<String>,
    folder: Option<Folder>,
    pending: Option<u64>,
    selected: BTreeSet<usize>,
    anchor: Option<usize>,
    list_focus: FocusHandle,
    scroll: UniformListScrollHandle,
    error: Option<&'static str>,
}

impl Pane {
    fn clear_selection(&mut self) {
        self.selected.clear();
        self.anchor = None;
    }

    fn matches_filter(&self, name: &str, filter: &str) -> bool {
        (self.show_dotfiles || !name.starts_with('.'))
            && (filter.is_empty() || name.to_lowercase().contains(filter))
    }

    fn change_view(&mut self, order: Option<FileOrder>) {
        self.clear_selection();
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        if let Some(order) = order {
            self.order = order;
            if let Some(folder) = &mut self.folder {
                order.apply(folder);
            }
        } else {
            self.show_dotfiles = !self.show_dotfiles;
        }
    }

    fn select_range(&mut self, first: usize, last: usize, cx: &App) {
        let Some(folder) = &self.folder else { return };
        let filter = self.filter.read(cx).value().trim().to_lowercase();
        for (i, file) in folder.entries.iter().enumerate() {
            if (first..=last).contains(&i) && self.matches_filter(&file.name, &filter) {
                self.selected.insert(i);
            }
        }
    }

    fn select_file(&mut self, i: usize, mods: Modifiers, cx: &App) {
        if !mods.control {
            self.selected.clear();
        }
        if mods.shift
            && let Some(anchor) = self.anchor
        {
            self.select_range(anchor.min(i), anchor.max(i), cx);
        } else {
            if !self.selected.insert(i) {
                self.selected.remove(&i);
            }
            self.anchor = Some(i);
        }
    }

    fn ready_path(&self, cx: &App) -> Option<&str> {
        let folder = self.folder.as_ref()?;
        (self.pending.is_none() && self.path.read(cx).value().as_ref() == folder.path)
            .then_some(folder.path.as_str())
    }

    fn new(session: SessionId, side: Side, w: &mut Window, cx: &mut Context<EasyCatty>) -> Self {
        let hint = match side {
            Side::Local => "输入本机绝对路径",
            Side::Remote => "输入终端目录",
        };
        let field = |hint: &'static str, w: &mut Window, cx: &mut Context<EasyCatty>| {
            cx.new(|cx| {
                InputState::new(w, cx)
                    .placeholder(hint)
                    .validate(|s, _| s.len() <= 4096 && !s.chars().any(char::is_control))
            })
        };
        let path = field(hint, w, cx);
        cx.subscribe(
            &path,
            move |ui, _, e: &gpui_component::input::InputEvent, cx| {
                if matches!(e, gpui_component::input::InputEvent::Change) {
                    cx.notify();
                }
                if ui.active == Some(session)
                    && ui.files_visible()
                    && matches!(e, gpui_component::input::InputEvent::PressEnter { .. })
                {
                    ui.browse(side, None, false, cx);
                }
            },
        )
        .detach();
        let filter = field("筛选当前目录", w, cx);
        cx.subscribe(
            &filter,
            move |ui, _, event: &gpui_component::input::InputEvent, cx| {
                if matches!(event, gpui_component::input::InputEvent::Change)
                    && let Some(panes) = ui.files.get_mut(&session)
                {
                    let pane = &mut panes[side as usize];
                    pane.clear_selection();
                    pane.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    cx.notify();
                }
            },
        )
        .detach();
        let new_name = field("输入名称", w, cx);
        cx.subscribe(
            &new_name,
            move |ui, _, event: &gpui_component::input::InputEvent, cx| {
                if matches!(event, gpui_component::input::InputEvent::Change) {
                    if let Some(panes) = ui.files.get_mut(&session)
                        && panes[side as usize].action.is_some()
                    {
                        panes[side as usize].error = None;
                    }
                    cx.notify();
                }
                if ui.active == Some(session)
                    && ui.files_visible()
                    && matches!(event, gpui_component::input::InputEvent::PressEnter { .. })
                {
                    if let Some(panes) = ui.files.get(&session)
                        && !matches!(panes[side as usize].action, Some(Delete(_) | Paste { .. }))
                    {
                        ui.browse(side, None, true, cx);
                    }
                }
            },
        )
        .detach();
        Self {
            path,
            new_name,
            filter,
            action: None,
            clipboard: None,
            order: FileOrder::Name,
            show_dotfiles: true,
            details: false,
            needs_refresh: false,
            editing: false,
            filtering: false,
            history: Vec::new(),
            position: 0,
            navigating: None,
            visible: true,
            prompt: None,
            folder: None,
            pending: None,
            selected: BTreeSet::new(),
            anchor: None,
            list_focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            error: None,
        }
    }
}

fn modified_time(e: &protocol::files::Entry) -> String {
    e.modified
        .and_then(|m| chrono::DateTime::from_timestamp(m, 0))
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|| "时间未知".into())
}
fn details(e: &protocol::files::Entry) -> String {
    let timestamp = modified_time(e);
    let id = |v: Option<u32>| v.map(|s| s.to_string()).unwrap_or_else(|| "—".into());
    if let Some(mode) = e.mode {
        format!("{timestamp}   {mode:03o}   {}:{}", id(e.uid), id(e.gid))
    } else {
        timestamp
    }
}

fn archive_base(name: &str) -> Option<&str> {
    let lower = name.to_ascii_lowercase();
    [".tar.gz", ".tgz", ".tar", ".zip"]
        .into_iter()
        .find(|ext| lower.ends_with(ext))
        .map(|ext| &name[..name.len() - ext.len()])
}

fn parent(side: Side, path: &str) -> String {
    match side {
        Side::Remote => path
            .trim_end_matches('/')
            .rsplit_once('/')
            .map(|p| p.0)
            .filter(|p| !p.is_empty())
            .unwrap_or("/")
            .to_owned(),
        Side::Local => Path::new(path)
            .parent()
            .and_then(Path::to_str)
            .unwrap_or(path)
            .to_owned(),
    }
}

// Only use an idle login prompt on the live screen. Never type pwd/cd into the user's PTY.
fn prompt_directory<'a>(screen: &'a Screen, user: &str) -> Option<&'a str> {
    if screen.offset != 0 {
        return None;
    }
    let (_, row) = screen.cursor?;
    let line = screen.lines.get(row as usize)?.trim_end();
    let line = line.strip_suffix('#').or_else(|| line.strip_suffix('$'))?;
    let (host, path) = line
        .strip_prefix(user)?
        .strip_prefix('@')?
        .split_once(':')?;
    if host.is_empty()
        || host.contains(char::is_whitespace)
        || path.contains("# ")
        || path.contains("$ ")
    {
        return None;
    }
    match path {
        "~" => Some("."),
        _ if path.starts_with('/') || path.starts_with("~/") => Some(path),
        _ => None,
    }
}

impl EasyCatty {
    pub fn files_visible(&self) -> bool {
        self.active
            .and_then(|id| self.files.get(&id))
            .is_some_and(|[_, remote]| remote.visible)
    }

    fn init_files(&mut self, id: SessionId, w: &mut Window, cx: &mut Context<Self>) -> &mut Pane {
        let [_, remote] = self.files.entry(id).or_insert_with(|| {
            [
                Pane::new(id, Side::Local, w, cx),
                Pane::new(id, Side::Remote, w, cx),
            ]
        });
        remote
    }

    pub fn sync_remote_directory(&mut self, id: SessionId, w: &mut Window, cx: &mut Context<Self>) {
        if self.auto_files && !self.files.contains_key(&id) {
            self.init_files(id, w, cx);
        }
        self.follow_current_prompt(id, cx);
    }

    fn follow_current_prompt(&mut self, id: SessionId, cx: &mut Context<Self>) {
        if self.live_id() != Some(id)
            || self.transfer_view
            || self.editor.is_some()
            || self.proposed.is_some()
        {
            return;
        }
        let Page::Terminal(frame) = &self.page else {
            return;
        };
        let Some(c) = self.current().and_then(|t| t.connection.as_ref()) else {
            return;
        };
        let path = prompt_directory(frame, &c.target.user);
        let Some([_, pane]) = self.files.get_mut(&id) else {
            return;
        };
        if !pane.visible || pane.pending.is_some() || pane.action.is_some() || pane.editing {
            return;
        }
        if pane.needs_refresh && pane.ready_path(cx).is_some() {
            pane.needs_refresh = false;
            self.browse(Side::Remote, None, false, cx);
            return;
        }
        let first = pane.folder.is_none() && pane.error.is_none();
        if !first
            && (path.is_none() || path == pane.prompt.as_deref() || pane.ready_path(cx).is_none())
        {
            return;
        }
        pane.prompt = path.map(str::to_owned);
        if first || (self.follow_directory && pane.ready_path(cx) != path) {
            let dest = if self.follow_directory {
                path.unwrap_or(".")
            } else {
                "."
            };
            self.browse(Side::Remote, Some(dest.to_owned()), false, cx);
        }
    }

    pub fn toggle_files(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self
            .current()
            .filter(|t| t.connection.is_some() && t.online)
            .map(|t| t.id)
        else {
            return;
        };
        if !self.composition.is_empty() {
            return;
        }
        let visible = !self.files_visible();
        self.init_files(id, w, cx).visible = visible;
        self.transfer_view = false;
        self.error = None;
        if visible {
            self.follow_current_prompt(id, cx);
        }
        self.focus.focus(w);
        cx.notify();
    }

    pub fn toggle_transfer_view(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.composition.is_empty() {
            return;
        }
        let Some(id) = self.live_id() else { return };
        if !self.files_visible() {
            return;
        }
        let Some([local, _]) = self.files.get(&id) else {
            return;
        };
        self.transfer_view = !self.transfer_view;
        self.error = None;
        if self.transfer_view
            && local.needs_refresh
            && local.ready_path(cx).is_some()
            && !local.editing
        {
            self.browse(Side::Local, None, false, cx);
        } else if self.transfer_view && local.folder.is_none() && local.pending.is_none() {
            if let Ok(home) = std::env::var(if cfg!(windows) { "USERPROFILE" } else { "HOME" }) {
                self.browse(Side::Local, Some(home), false, cx);
            }
        }
        if !self.transfer_view {
            self.follow_current_prompt(id, cx);
            self.focus.focus(w);
        }
        cx.notify();
    }

    fn begin_file_action(
        &mut self,
        side: Side,
        action: FolderAction,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.live_id() else {
            return;
        };
        let Some(panes) = self.files.get_mut(&id) else {
            return;
        };
        let pane = &mut panes[side as usize];
        if pane.ready_path(cx).is_none() || pane.editing || pane.action.is_some() {
            return;
        }
        pane.error = None;
        if matches!(action, Delete(_)) {
            pane.list_focus.focus(w);
        } else {
            let initial = match &action {
                Rename { name, .. } => name.clone(),
                Pack { items, .. } => format!(
                    "{}.zip",
                    if items.len() == 1 {
                        items[0].name.as_str()
                    } else {
                        "归档"
                    }
                ),
                Extract { archive, .. } => archive_base(archive).unwrap_or("解压").into(),
                BatchRename { .. } => "{name}-{n}{ext}".into(),
                Permissions { mode, .. } => format!("{mode:03o}"),
                _ => String::new(),
            };
            pane.new_name.update(cx, |s, cx| {
                s.set_value(initial, w, cx);
                s.focus(w, cx);
            });
        }
        pane.action = Some(action);
        cx.notify();
    }

    pub(super) fn receiver_path(&self, id: SessionId, cx: &App) -> Option<&str> {
        if self.active == Some(id)
            || !self
                .tabs
                .iter()
                .any(|t| t.id == id && t.online && t.connection.is_some())
        {
            return None;
        }
        let [_, pane] = self.files.get(&id)?;
        if pane.editing || pane.action.is_some() {
            return None;
        }
        pane.ready_path(cx)
    }

    pub(super) fn selected_agent_files(&self, cx: &App) -> usize {
        if self.ready_directory(Side::Remote, cx).is_none() {
            return 0;
        }
        self.live_id()
            .and_then(|id| self.files.get(&id))
            .map_or(0, |panes| panes[Side::Remote as usize].selected.len())
    }

    pub(super) fn reference_selected_files(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.file_op(Side::Remote, FileOp::Agent, w, cx);
    }

    fn file_op(&mut self, side: Side, op: FileOp, w: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.live_id() else {
            return;
        };
        if self.proposed.is_some() || self.ready_directory(side, cx).is_none() {
            return;
        }
        let relay = if let FileOp::Relay(other) = op {
            let Some(dest) = self.receiver_path(other, cx) else {
                self.error = Some("请先在目标会话打开要接收文件的终端目录。");
                cx.notify();
                return;
            };
            Some((other, dest.to_owned()))
        } else {
            None
        };
        let Some(panes) = self.files.get_mut(&session) else {
            return;
        };
        let pane = &mut panes[side as usize];
        let Some(folder) = &pane.folder else { return };
        let selected: Vec<_> = pane
            .selected
            .iter()
            .filter_map(|i| folder.entries.get(*i))
            .collect();
        let path = |name: &str| child(side, &folder.path, name);
        let items = || {
            selected
                .iter()
                .map(|e| FileItem {
                    name: e.name.clone(),
                    dir: e.dir,
                })
                .collect()
        };
        let action = match op {
            FileOp::Agent => {
                if side != Side::Remote || selected.is_empty() || !self.composition.is_empty() {
                    return;
                }
                let paths = selected
                    .iter()
                    .map(|entry| {
                        let mut full = path(&entry.name);
                        if entry.dir {
                            full.push('/');
                        }
                        serde_json::Value::String(full).to_string()
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                if paths.len() > 16 * 1024 {
                    self.error = Some("引用的路径过多，请减少选择。");
                    cx.notify();
                    return;
                }
                if self.transfer_view {
                    self.toggle_transfer_view(w, cx);
                }
                if !self.ai_visible {
                    self.toggle_ai(w, cx);
                }
                self.ai.prompt.update(cx, |input, cx| {
                    let existing = input.value();
                    let sep = if existing.is_empty() { "" } else { "\n" };
                    input.set_value(format!("{existing}{sep}终端路径：\n{paths}\n"), w, cx);
                    input.focus(w, cx);
                });
                cx.notify();
                return;
            }
            FileOp::Relay(_) => {
                let Some((other, dest)) = relay else {
                    return;
                };
                let plans = selected
                    .iter()
                    .map(|e| Plan {
                        options: protocol::files::TransferOptions {
                            peer: Some(other),
                            ..Default::default()
                        },
                        from: Side::Remote,
                        remote: folder.path.clone(),
                        local: dest.clone(),
                        dir: e.dir,
                        name: e.name.clone(),
                    })
                    .collect();
                self.confirm_files(session, plans, cx);
                return;
            }
            FileOp::Pack if !selected.is_empty() => Pack {
                items: items(),
                name: String::new(),
            },
            FileOp::Rename if side == Side::Remote && selected.len() > 1 => BatchRename {
                items: items(),
                pattern: String::new(),
            },
            FileOp::Permissions if side == Side::Remote && !selected.is_empty() => {
                let Some(mode) = selected[0].mode else {
                    return;
                };
                Permissions {
                    items: items(),
                    mode,
                    recursive: false,
                }
            }
            FileOp::Copy | FileOp::Cut if side == Side::Remote && !selected.is_empty() => {
                pane.clipboard = Some(Paste {
                    source: folder.path.clone(),
                    items: items(),
                    cut: matches!(op, FileOp::Cut),
                });
                pane.error = None;
                pane.list_focus.focus(w);
                cx.notify();
                return;
            }
            FileOp::Paste if side == Side::Remote => {
                let Some(Paste { source, .. }) = &pane.clipboard else {
                    return;
                };
                if source == &folder.path {
                    pane.error = Some(Problem::IntoSelf.message());
                    cx.notify();
                    return;
                }
                pane.action = pane.clipboard.clone();
                self.browse(side, None, true, cx);
                return;
            }
            FileOp::Delete if side == Side::Remote && !selected.is_empty() => Delete(items()),
            FileOp::CopyName | FileOp::CopyPath => {
                if !selected.is_empty() {
                    let text = selected
                        .iter()
                        .map(|e| {
                            if matches!(op, FileOp::CopyPath) {
                                path(&e.name)
                            } else {
                                e.name.clone()
                            }
                        })
                        .collect::<Vec<_>>()
                        .join("\r\n");
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
                return;
            }
            FileOp::Transfer => {
                if selected.is_empty() {
                    return;
                }
                let names: Rc<[String]> = selected.iter().map(|e| e.name.clone()).collect();
                if self.transfer_view {
                    self.propose(side, names, cx);
                } else if side == Side::Remote {
                    self.choose_local(LocalPick::DownloadTo(names), cx);
                }
                return;
            }
            FileOp::UploadFolder => {
                self.choose_local(LocalPick::Folders, cx);
                return;
            }
            FileOp::CreateFolder => NewFolder(String::new()),
            FileOp::CreateFile if side == Side::Remote => NewFile(String::new()),
            _ => {
                let [one] = selected.as_slice() else {
                    return;
                };
                let name = one.name.clone();
                let dir = one.dir;
                if matches!(op, FileOp::Open) {
                    let full_path = path(&name);
                    if dir {
                        self.browse(side, Some(full_path), false, cx);
                    } else if side == Side::Remote {
                        if one.size <= editor::MAX_EDIT_BYTES {
                            self.open_remote_editor(full_path, w, cx);
                        } else {
                            self.error = Some("文件超过 512 KiB，请下载后编辑。");
                            cx.notify();
                        }
                    }
                    return;
                }
                if side != Side::Remote {
                    return;
                }
                match op {
                    FileOp::Rename => Rename {
                        name,
                        dir,
                        new_name: String::new(),
                    },
                    FileOp::Extract if !dir => Extract {
                        archive: name,
                        name: String::new(),
                    },
                    _ => return,
                }
            }
        };
        self.begin_file_action(side, action, w, cx);
    }

    fn file_menu(
        mut menu: PopupMenu,
        view: &WeakEntity<Self>,
        session: SessionId,
        side: Side,
        w: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let Some(entity) = view.upgrade() else {
            return menu;
        };
        let ui = entity.read(cx);
        let Some(path) = ui.ready_directory(side, cx) else {
            return menu;
        };
        if ui.live_id() != Some(session) || ui.proposed.is_some() {
            return menu;
        }
        let pane = &ui.files[&session][side as usize];
        let Some(folder) = &pane.folder else {
            return menu;
        };
        let selected = Rc::new(pane.selected.clone());
        let item = |label: &'static str, op: FileOp| {
            let view = view.clone();
            let path = path.to_owned();
            let selected = selected.clone();
            let key = match op {
                FileOp::Copy => "Ctrl+C",
                FileOp::Cut => "Ctrl+X",
                FileOp::Paste => "Ctrl+V",
                FileOp::CopyPath if side == Side::Remote => "Ctrl+Shift+C",
                FileOp::CopyPath => "Ctrl+C",
                FileOp::Delete => "Del",
                FileOp::Rename => "F2",
                FileOp::Open => "Enter",
                _ => "",
            };
            PopupMenuItem::element(move |_, _| {
                let p = theme::p();
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .when(matches!(op, FileOp::Agent), |d| {
                                d.debug_selector(|| "reference-agent".into())
                            })
                            .when(matches!(op, FileOp::Delete), |d| {
                                d.text_color(rgb(p.danger))
                            })
                            .child(label),
                    )
                    .child(div().text_xs().text_color(rgb(p.text_dim)).child(key))
            })
            .on_click(move |_, w, cx| {
                let _ = view.update(cx, |ui, cx| {
                    if ui.live_id() == Some(session)
                        && ui.ready_directory(side, cx) == Some(path.as_str())
                        && ui.files[&session][side as usize].selected == *selected
                    {
                        ui.file_op(side, op, w, cx);
                    }
                });
            })
        };
        menu = menu.min_w(px(218.));
        let one = if pane.selected.len() == 1 {
            pane.selected.first().and_then(|i| folder.entries.get(*i))
        } else {
            None
        };
        if let Some(entry) = one {
            if entry.dir {
                menu = menu.item(item("打开文件夹", FileOp::Open));
            } else if side == Side::Remote {
                menu = menu.item(
                    item("编辑文本", FileOp::Open).disabled(entry.size > editor::MAX_EDIT_BYTES),
                );
            }
        }
        if !pane.selected.is_empty() {
            menu = menu
                .item(item(
                    if side == Side::Remote {
                        "下载"
                    } else {
                        "上传"
                    },
                    FileOp::Transfer,
                ))
                .separator();
            if side == Side::Remote {
                menu = menu
                    .item(item("引用到 Agent", FileOp::Agent))
                    .item(item("剪切", FileOp::Cut))
                    .item(item("复制", FileOp::Copy));
            }
            menu = menu
                .item(item("复制名称", FileOp::CopyName))
                .item(item("复制完整路径", FileOp::CopyPath));
        }
        if side == Side::Remote {
            if !pane.selected.is_empty() {
                menu = menu.separator();
            }
            if let Some(Paste { source, .. }) = &pane.clipboard {
                menu = menu.item(item("粘贴到当前目录", FileOp::Paste).disabled(source == path));
            }
            if !ui.transfer_view {
                menu = menu.item(item("上传文件夹…", FileOp::UploadFolder));
            }
            menu = menu
                .item(item("新建文件", FileOp::CreateFile))
                .item(item("新建文件夹", FileOp::CreateFolder));
            if !pane.selected.is_empty() {
                menu = menu.separator().item(item("压缩…", FileOp::Pack));
                if one.is_some_and(|e| !e.dir && archive_base(&e.name).is_some()) {
                    menu = menu.item(item("解压到…", FileOp::Extract));
                }
                menu = menu
                    .item(item(
                        if one.is_some() {
                            "重命名"
                        } else {
                            "批量重命名…"
                        },
                        FileOp::Rename,
                    ))
                    .item(
                        item(
                            if one.is_some() {
                                "属性与权限"
                            } else {
                                "批量权限…"
                            },
                            FileOp::Permissions,
                        )
                        .disabled(
                            pane.selected
                                .iter()
                                .any(|i| folder.entries[*i].mode.is_none()),
                        ),
                    )
                    .item(item("删除…", FileOp::Delete));
                let targets: Vec<_> = ui
                    .tabs
                    .iter()
                    .filter(|t| t.id != session && t.online && t.connection.is_some())
                    .map(|t| {
                        let path = ui.receiver_path(t.id, cx);
                        (
                            t.id,
                            format!("#{} · {}", t.id, ui.tab_name(t)),
                            path.unwrap_or("请先打开接收目录").to_owned(),
                            path.is_some(),
                        )
                    })
                    .collect();
                if !targets.is_empty() {
                    let view = view.clone();
                    let src = path.to_owned();
                    let selection = pane.selected.clone();
                    menu = menu.separator().submenu(
                        "发送到其他会话",
                        w,
                        cx,
                        move |mut m, _, _| {
                            m = m.min_w(px(248.)).max_h(px(320.)).scrollable(true);
                            for (other, label, dest, available) in targets.clone() {
                                let view = view.clone();
                                let src = src.clone();
                                let selection = selection.clone();
                                m = m.item(
                                    PopupMenuItem::element(move |_, _| {
                                        div()
                                            .flex()
                                            .flex_col()
                                            .w(px(212.))
                                            .py_1()
                                            .child(div().truncate().child(label.clone()))
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_xs()
                                                    .text_color(rgb(theme::p().text_dim))
                                                    .child(dest.clone()),
                                            )
                                    })
                                    .disabled(!available)
                                    .on_click(
                                        move |_, w, cx| {
                                            let _ = view.update(cx, |ui, cx| {
                                                if ui.live_id() == Some(session)
                                                    && ui.ready_directory(side, cx) == Some(&src)
                                                    && ui.files[&session][side as usize].selected
                                                        == selection
                                                {
                                                    ui.file_op(side, FileOp::Relay(other), w, cx);
                                                }
                                            });
                                        },
                                    ),
                                );
                            }
                            m
                        },
                    );
                }
            }
        }
        menu
    }

    pub fn browse(
        &mut self,
        side: Side,
        path: Option<String>,
        create: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.live_id() else { return };
        let Some(panes) = self.files.get_mut(&id) else {
            return;
        };
        let pane = &mut panes[side as usize];
        if pane.pending.is_some() || (!create && pane.action.is_some()) {
            return;
        }
        let mut path = path.unwrap_or_else(|| pane.path.read(cx).value().to_string());
        if side == Side::Remote && matches!(path.as_str(), "" | "~" | "~/") {
            path = ".".into();
        }
        let action = if create {
            let Some(mut action) = pane.action.clone() else {
                return;
            };
            if pane.ready_path(cx) != Some(path.as_str()) {
                pane.error = Some("目录已变化，请重新选择。");
                cx.notify();
                return;
            }
            let name = pane.new_name.read(cx).value();
            match &mut action {
                Delete(_) | Paste { .. } => {}
                Permissions { mode, .. } => {
                    let Some(bits) = u32::from_str_radix(name.trim(), 8).ok().filter(|n| {
                        *n <= 0o777
                            && name.trim().len() == 3
                            && name.trim().bytes().all(|b| b.is_ascii_digit())
                    }) else {
                        pane.error = Some("请输入三位八进制权限，例如 644 或 755。");
                        cx.notify();
                        return;
                    };
                    *mode = bits;
                }
                _ if name.trim().is_empty() => {
                    pane.error = Some("请输入名称。");
                    cx.notify();
                    return;
                }
                BatchRename { items, pattern } => {
                    let mut seen = BTreeSet::new();
                    for (i, item) in items.iter().enumerate() {
                        let new = protocol::files::renamed(item, &name, i);
                        if new.is_empty() || new.len() > 1024 || !seen.insert(new) {
                            pane.error = Some("生成的名称重复、过长或为空，未提交。");
                            cx.notify();
                            return;
                        }
                    }
                    *pattern = name.to_string();
                }
                NewFolder(n)
                | NewFile(n)
                | Rename { new_name: n, .. }
                | Pack { name: n, .. }
                | Extract { name: n, .. } => *n = name.to_string(),
            }
            Some(action)
        } else {
            None
        };
        self.browse_ticket += 1;
        let ticket = self.browse_ticket;
        let req = Browse {
            side,
            path,
            ticket,
            action,
        };
        if self.requests.try_send(Request::Browse(id, req)).is_ok() {
            self.error = None;
            pane.pending = Some(ticket);
            pane.needs_refresh = false;
            pane.error = None;
        } else {
            if matches!(pane.action, Some(Paste { .. })) {
                pane.action = None;
            }
            pane.error = Some("请求未发出，请重试。")
        }
        cx.notify();
    }

    pub fn folder_result(
        &mut self,
        id: SessionId,
        ticket: u64,
        side: Side,
        result: Result<Folder, Problem>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(panes) = self.files.get_mut(&id) else {
            return;
        };
        let pane = &mut panes[side as usize];
        if pane.pending != Some(ticket) {
            return;
        }
        pane.pending = None;
        let deleting = matches!(pane.action, Some(Delete(_)));
        pane.clear_selection();
        if !deleting {
            pane.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        let navigating = pane.navigating.take();
        match result {
            Ok(mut folder) => {
                // The session host already returns directories first, then names ascending.
                if pane.order != FileOrder::Name {
                    pane.order.apply(&mut folder);
                }
                if let Some(pos) = navigating {
                    pane.position = pos;
                    pane.history[pos] = folder.path.clone();
                } else if pane.history.get(pane.position) != Some(&folder.path) {
                    pane.history.truncate(pane.position + 1);
                    if pane.history.len() == 100 {
                        pane.history.remove(0);
                    }
                    pane.position = pane.history.len();
                    pane.history.push(folder.path.clone());
                }
                if pane.editing
                    && pane.path.read(cx).focus_handle(cx).is_focused(w)
                    && !self.transfer_view
                {
                    self.focus.focus(w);
                }
                pane.editing = false;
                pane.path
                    .update(cx, |f, cx| f.set_value(folder.path.clone(), w, cx));
                if (pane.action.is_some() && !deleting)
                    || pane
                        .folder
                        .as_ref()
                        .is_none_or(|old| old.path != folder.path)
                {
                    pane.filtering = false;
                    pane.filter.update(cx, |f, cx| f.set_value("", w, cx));
                }
                if matches!(pane.action, Some(Paste { cut: true, .. })) {
                    pane.clipboard = None;
                }
                if pane.action.take().is_some()
                    && pane.new_name.read(cx).focus_handle(cx).is_focused(w)
                {
                    pane.list_focus.focus(w);
                }
                pane.new_name.update(cx, |f, cx| f.set_value("", w, cx));
                if pane
                    .folder
                    .as_ref()
                    .is_none_or(|old| old.path != folder.path)
                {
                    pane.needs_refresh = false;
                }
                pane.folder = Some(folder);
                if pane.needs_refresh && self.live_id() == Some(id) && self.files_visible() {
                    self.browse(side, None, false, cx);
                    return;
                }
                // A prompt may arrive while the initial SFTP lookup is in flight.
                if side == Side::Remote {
                    self.follow_current_prompt(id, cx);
                }
            }
            Err(problem) => {
                if matches!(pane.action, Some(Paste { .. } | Delete(_))) {
                    pane.action = None;
                }
                pane.error = Some(problem.message());
                // Keep the last listing on failed navigation so users can correct the path.
            }
        }
        cx.notify();
    }

    pub fn refresh_transfers(
        &mut self,
        jobs: &[protocol::files::Transfer],
        cx: &mut Context<Self>,
    ) {
        use protocol::files::State;
        for job in jobs {
            if job.state != State::Done
                || self
                    .jobs
                    .iter()
                    .any(|old| old.id == job.id && old.state == State::Done)
            {
                continue;
            }
            let id = job.plan.options.peer.unwrap_or(job.session);
            let (side, dest) = match job.plan.from {
                Side::Local => (Side::Remote, &job.plan.remote),
                Side::Remote if job.plan.options.peer.is_some() => (Side::Remote, &job.plan.local),
                Side::Remote => (Side::Local, &job.plan.local),
            };
            if let Some(panes) = self.files.get_mut(&id) {
                let pane = &mut panes[side as usize];
                if pane.folder.as_ref().is_some_and(|f| &f.path == dest) {
                    pane.needs_refresh = true;
                }
            }
        }
        // Coalesce completions in one snapshot. If another completion lands during a read,
        // folder_result performs one more read rather than leaving a stale listing.
        let Some(id) = self.live_id().filter(|_| self.files_visible()) else {
            return;
        };
        for side in [Side::Remote, Side::Local] {
            let pane = &self.files[&id][side as usize];
            if pane.needs_refresh && !pane.editing && self.ready_directory(side, cx).is_some() {
                self.browse(side, None, false, cx);
            }
        }
    }

    pub(super) fn ready_directory(&self, side: Side, cx: &App) -> Option<&str> {
        let pane = &self.files.get(&self.live_id()?)?[side as usize];
        if pane.action.is_some() {
            return None;
        }
        pane.ready_path(cx)
    }

    pub fn propose(&mut self, from: Side, names: Rc<[String]>, cx: &mut Context<Self>) {
        let Some(session) = self.live_id() else {
            return;
        };
        let Some(directory) = self.ready_directory(from, cx) else {
            return;
        };
        let file = DragFiles {
            session,
            from,
            names,
            directory: directory.to_owned(),
        };
        self.propose_drop(&file, None, cx);
    }

    fn confirm_files(&mut self, session: SessionId, plans: Vec<Plan>, cx: &mut Context<Self>) {
        let mut targets = BTreeSet::new();
        self.error = if plans.is_empty() {
            Some("请先选择文件或文件夹。")
        } else if plans.len() > 64 {
            Some("一次最多传输 64 项，请分批选择。")
        } else if plans.iter().any(|plan| {
            !targets.insert(match plan.from {
                Side::Remote if plan.options.peer.is_some() => {
                    child(Side::Remote, &plan.local, &plan.name)
                }
                Side::Remote => plan.path(Side::Local).to_lowercase(),
                Side::Local => plan.path(Side::Remote),
            })
        }) {
            Some("所选文件中有同名目标，请分开传输。")
        } else {
            // A snapshot only informs the confirmation dialog. Never send from a drop.
            let mut plans = plans;
            let mut conflict = protocol::files::Conflict::Stop;
            for item in &plans {
                if let Some(dir) = self.existing_destination(session, item, cx) {
                    if dir != item.dir {
                        conflict = protocol::files::Conflict::KeepBoth;
                        break;
                    }
                    conflict = protocol::files::Conflict::Replace;
                }
            }
            transfers::choose_policy(&mut plans, conflict);
            self.proposed = Some((session, plans, false));
            None
        };
        cx.notify();
    }

    fn propose_drop(&mut self, file: &DragFiles, subdir: Option<&str>, cx: &mut Context<Self>) {
        if self.live_id() != Some(file.session) || self.proposed.is_some() {
            return;
        }
        let from = file.from;
        let to = if from == Side::Local {
            Side::Remote
        } else {
            Side::Local
        };
        let source = self
            .files
            .get(&file.session)
            .and_then(|panes| panes[from as usize].folder.as_ref());
        if self.ready_directory(from, cx) != Some(file.directory.as_str())
            || !source.is_some_and(|dir| {
                file.names
                    .iter()
                    .all(|name| dir.entries.iter().any(|e| e.name == *name))
            })
        {
            self.error = Some("源目录已变化，请重新选择文件。");
        } else if let Some(target) = self.ready_directory(to, cx) {
            let dest = subdir.map_or_else(|| target.to_owned(), |name| child(to, target, name));
            let (local, remote) = if from == Side::Local {
                (file.directory.clone(), dest)
            } else {
                (dest, file.directory.clone())
            };
            let plans = file
                .names
                .iter()
                .map(|name| Plan {
                    options: Default::default(),
                    dir: source.is_some_and(|f| f.entries.iter().any(|e| e.name == *name && e.dir)),
                    from,
                    local: local.clone(),
                    remote: remote.clone(),
                    name: name.clone(),
                })
                .collect();
            self.confirm_files(file.session, plans, cx);
            return;
        } else {
            self.error = Some("请先打开目标目录。");
        }
        cx.notify();
    }

    pub(super) fn local_choice(
        &mut self,
        session: SessionId,
        remote: String,
        download: Option<Rc<[String]>>,
        paths: &[std::path::PathBuf],
        cx: &mut Context<Self>,
    ) {
        if self.live_id() != Some(session) || self.proposed.is_some() || !self.files_visible() {
            return;
        }
        let result: Result<Vec<Plan>, &'static str> = match (download, paths) {
            (_, []) => return,
            (Some(names), [dir]) => names
                .iter()
                .map(|name| {
                    let item = self.files[&session][Side::Remote as usize]
                        .folder
                        .as_ref()
                        .and_then(|f| f.entries.iter().find(|e| e.name == *name))
                        .ok_or("目录内容已变化，请重新选择。")?;
                    Ok(Plan {
                        options: Default::default(),
                        from: Side::Remote,
                        dir: item.dir,
                        local: dir.to_str().ok_or("无法识别保存路径。")?.to_owned(),
                        remote: remote.clone(),
                        name: name.clone(),
                    })
                })
                .collect(),
            (None, files) => files
                .iter()
                .map(|path| {
                    let meta = path
                        .symlink_metadata()
                        .map_err(|_| "无法读取拖入的项目，请确认本机路径存在且可访问。")?;
                    #[cfg(windows)]
                    let linked = {
                        use std::os::windows::fs::MetadataExt;
                        meta.file_attributes() & 0x400 != 0
                    };
                    #[cfg(unix)]
                    let linked = meta.file_type().is_symlink();
                    if linked || !(meta.is_dir() || meta.is_file()) {
                        return Err("不能上传链接或特殊文件，请选择实际文件或文件夹。");
                    }
                    Ok(Plan {
                        options: Default::default(),
                        from: Side::Local,
                        dir: meta.is_dir(),
                        local: path
                            .parent()
                            .and_then(Path::to_str)
                            .ok_or("请选择盘符下的文件或文件夹。")?
                            .to_owned(),
                        remote: remote.clone(),
                        name: path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .ok_or("无法识别本机名称。")?
                            .to_owned(),
                    })
                })
                .collect(),
            _ => Err("请选择一个下载位置。"),
        };
        match result {
            Ok(plans) => self.confirm_files(session, plans, cx),
            Err(msg) => {
                self.error = Some(msg);
                cx.notify();
            }
        }
    }

    fn choose_local(&mut self, pick: LocalPick, cx: &mut Context<Self>) {
        let Some(session) = self.live_id() else {
            return;
        };
        let Some(remote) = self.ready_directory(Side::Remote, cx).map(str::to_owned) else {
            return;
        };
        let (prompt, directories, download) = match pick {
            LocalPick::Files => ("选择上传文件", false, None),
            LocalPick::Folders => ("选择上传文件夹", true, None),
            LocalPick::DownloadTo(names) => ("选择下载目录", true, Some(names)),
        };
        let pick = cx.prompt_for_paths(PathPromptOptions {
            files: !directories,
            directories,
            multiple: download.is_none(),
            prompt: Some(prompt.into()),
        });
        cx.spawn(async move |this, cx| {
            let result = pick.await;
            let _ = this.update(cx, |ui, cx| {
                if ui.live_id() != Some(session)
                    || ui.ready_directory(Side::Remote, cx) != Some(remote.as_str())
                {
                    return;
                }
                match result {
                    Ok(Ok(Some(paths))) => ui.local_choice(session, remote, download, &paths, cx),
                    Ok(Ok(None)) => {}
                    _ => {
                        ui.error = Some("无法打开文件选择器。");
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn file_drop_target(
        &self,
        element: Stateful<Div>,
        session: SessionId,
        side: Side,
        subdir: Option<String>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let Some(dir) = self.ready_directory(side, cx) else {
            return element;
        };
        let dest = subdir
            .as_ref()
            .map_or_else(|| dir.to_owned(), |name| child(side, dir, name));
        let color = rgb(if subdir.is_some() {
            theme::p().selected
        } else {
            theme::p().sidebar
        });
        element
            .drag_over::<DragFiles>(move |style, file, _, _| {
                if file.from != side && file.session == session {
                    style.bg(color)
                } else {
                    style
                }
            })
            .on_drop(cx.listener(move |ui, file: &DragFiles, _, cx| {
                if ui.transfer_view && file.from != side && file.session == session {
                    ui.propose_drop(file, subdir.as_deref(), cx);
                }
            }))
            .when(side == Side::Remote, |d| {
                d.drag_over::<ExternalPaths>(move |s, _, _, _| s.bg(color))
                    .on_drop(cx.listener(move |ui, files: &ExternalPaths, _, cx| {
                        ui.local_choice(session, dest.clone(), None, files.paths(), cx);
                    }))
            })
    }

    pub fn file_divider(&self, width: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let dual = self.transfer_view;
        let p = theme::p();
        div()
            .id("file-divider")
            .debug_selector(|| "file-divider".into())
            .w(px(DIVIDER))
            .h_full()
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(p.sidebar))
            .cursor(CursorStyle::ResizeLeftRight)
            .hover(|d| d.bg(rgb(p.selected)))
            .child(div().w(px(3.)).h(px(40.)).rounded_full().bg(rgb(p.border)))
            .on_drag(ResizeFiles, |_, _, _, cx| {
                cx.stop_propagation();
                cx.new(|_| ResizeFiles)
            })
            .on_drag_move(
                cx.listener(move |ui, e: &DragMoveEvent<ResizeFiles>, _, cx| {
                    let x = f32::from(e.event.position.x);
                    if dual {
                        ui.transfer_split = (x / width).clamp(0., 1.);
                    } else {
                        ui.sidebar_width = Some(x.clamp(284., (width - 370.).max(284.)));
                    }
                    cx.notify();
                }),
            )
            .on_click(cx.listener(move |ui, event: &ClickEvent, _, cx| {
                if event.click_count() == 2 {
                    if dual {
                        ui.transfer_split = 0.5;
                    } else {
                        ui.sidebar_width = None;
                    }
                    cx.notify();
                }
            }))
    }

    fn path_bar(
        &self,
        session: SessionId,
        side: Side,
        pane: &Pane,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = theme::p();
        let index = side as usize;
        let busy = pane.pending.is_some();
        let mut bar = div()
            .flex()
            .items_center()
            .gap_1()
            .h(px(34.))
            .flex_shrink_0()
            .border_b_1()
            .border_color(rgb(p.border_subtle));
        for (icon, hint, pos) in [
            ("back", "后退", pane.position.checked_sub(1)),
            ("forward", "前进", Some(pane.position + 1)),
        ] {
            let target = pos.and_then(|i| pane.history.get(i).map(|path| (i, path.clone())));
            bar = bar.child(
                Button::new((icon, index))
                    .debug_selector(|| format!("{icon}-{index}"))
                    .xsmall()
                    .ghost()
                    .icon(icons::glyph(icon))
                    .tooltip(hint)
                    .disabled(busy || target.is_none())
                    .on_click(cx.listener(move |ui, _, _, cx| {
                        if let Some((pos, path)) = &target {
                            ui.browse(side, Some(path.clone()), false, cx);
                            if let Some(panes) = ui.files.get_mut(&session)
                                && panes[index].pending.is_some()
                            {
                                panes[index].navigating = Some(*pos);
                            }
                        }
                    })),
            );
        }
        bar = bar.child(
            Button::new(("home", index))
                .xsmall()
                .ghost()
                .icon(icons::glyph("home"))
                .tooltip("主目录")
                .disabled(busy)
                .on_click(cx.listener(move |ui, _, _, cx| {
                    let home = if side == Side::Remote {
                        Some(".".to_owned())
                    } else {
                        std::env::var(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).ok()
                    };
                    if let Some(path) = home {
                        ui.browse(side, Some(path), false, cx);
                    } else {
                        ui.error = Some("无法读取本机用户目录。");
                        cx.notify();
                    }
                })),
        );
        if pane.editing || pane.folder.is_none() {
            return bar
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .debug_selector(|| format!("path-{index}"))
                        .child(Input::new(&pane.path).small()),
                )
                .child(
                    Button::new(("go", index))
                        .small()
                        .ghost()
                        .label("打开")
                        .disabled(busy)
                        .on_click(
                            cx.listener(move |ui, _, _, cx| ui.browse(side, None, false, cx)),
                        ),
                );
        }
        let path = &pane.folder.as_ref().unwrap().path;
        let mut segments = Vec::new();
        let mut current = path.clone();
        loop {
            let up = parent(side, &current);
            if up == current {
                segments.push((current.clone(), current));
                break;
            }
            let name = current
                .trim_end_matches(['/', '\\'])
                .rsplit(if side == Side::Remote {
                    '/'
                } else {
                    std::path::MAIN_SEPARATOR
                })
                .next()
                .unwrap_or_default()
                .to_owned();
            segments.push((name, current));
            current = up;
        }
        let mut crumbs = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .overflow_hidden();
        let limit = ((width - 130.) / 75.).clamp(2., 8.) as usize;
        for (i, (name, path)) in segments.iter().enumerate().rev() {
            let root = i == segments.len() - 1;
            if !root && i >= limit - 1 {
                if i == limit - 1 {
                    crumbs = crumbs.child(div().text_color(rgb(p.text_dim)).child("…"));
                }
                continue;
            }
            if !root {
                crumbs = crumbs.child(icons::icon("chevron-right", 12., p.text_dim));
            }
            let dest = path.clone();
            crumbs = crumbs.child(
                div()
                    .id(("crumb", index * 8192 + i))
                    .debug_selector(|| {
                        if root && side == Side::Remote {
                            "remote-root".into()
                        } else {
                            format!("crumb-{index}-{i}")
                        }
                    })
                    .cursor_pointer()
                    .px_1p5()
                    .py_1()
                    .min_w(px(18.))
                    .rounded_md()
                    .truncate()
                    .hover(|d| d.bg(rgb(p.selected)))
                    .text_color(rgb(if i == 0 { p.text } else { p.text_muted }))
                    .child(name.clone())
                    .on_click(cx.listener(move |ui, _, _, cx| {
                        ui.browse(side, Some(dest.clone()), false, cx)
                    })),
            );
        }
        bar.child(crumbs).child(
            Button::new(("edit-path", index))
                .debug_selector(|| format!("path-{index}"))
                .xsmall()
                .ghost()
                .icon(icons::glyph("edit"))
                .tooltip("输入完整路径")
                .disabled(busy || pane.action.is_some())
                .on_click(cx.listener(move |ui, _, w, cx| {
                    if let Some(panes) = ui.files.get_mut(&session) {
                        let pane = &mut panes[index];
                        pane.editing = true;
                        pane.path.update(cx, |s, cx| s.focus(w, cx));
                        cx.notify();
                    }
                })),
        )
    }

    fn action_details(
        action: &FolderAction,
        pane: &Pane,
        session: SessionId,
        cx: &mut Context<Self>,
    ) -> Div {
        let value = pane.new_name.read(cx).value();
        let p = theme::p();
        let mut d = div()
            .flex()
            .flex_col()
            .gap_1()
            .text_xs()
            .text_color(rgb(p.text_muted));
        match action {
            Pack { items, .. } => {
                let mut row = div().flex().items_center().gap_1();
                for (i, ext) in [".zip", ".tar", ".tar.gz"].into_iter().enumerate() {
                    row = row.child(
                        Button::new(("archive-format", i))
                            .debug_selector(|| format!("archive-format-{i}"))
                            .xsmall()
                            .label(ext[1..].to_uppercase())
                            .when(value.to_lowercase().ends_with(ext), |b| b.primary())
                            .on_click(cx.listener(move |ui, _, w, cx| {
                                if let Some([_, pane]) = ui.files.get(&session) {
                                    pane.new_name.update(cx, |s, cx| {
                                        let old = s.value();
                                        let base = archive_base(&old).unwrap_or(&old);
                                        s.set_value(format!("{base}{ext}"), w, cx)
                                    });
                                }
                            })),
                    );
                }
                d.child(format!("压缩 {} 项 · 使用本机临时目录处理", items.len()))
                    .child(row)
            }
            Extract { archive, .. } => {
                d.child(format!("解压 {archive} 到新文件夹（本机临时处理）"))
            }
            BatchRename { items, .. } => {
                let mut list = div()
                    .id("rename-preview")
                    .debug_selector(|| "rename-preview".into())
                    .max_h(px(118.))
                    .overflow_y_scroll();
                let mut used = BTreeSet::new();
                let mut conflict = false;
                for (i, item) in items.iter().enumerate() {
                    let new = protocol::files::renamed(item, &value, i);
                    let duplicate = !used.insert(new.clone()) || new.is_empty() || new.len() > 1024;
                    conflict |= duplicate;
                    list = list.child(
                        div()
                            .truncate()
                            .when(duplicate, |d| d.text_color(rgb(p.danger)))
                            .child(format!("{} → {new}", item.name)),
                    );
                }
                d.child("预览 · {name} 原名  {n} 序号  {ext} 含点扩展名")
                    .child(list)
                    .when(conflict, |d| {
                        d.child(
                            div()
                                .text_color(rgb(p.danger))
                                .child("名称重复、过长或为空，请更换规则。"),
                        )
                    })
            }
            Permissions {
                items, recursive, ..
            } => {
                if let Some(folder) = &pane.folder
                    && let [single] = items.as_slice()
                    && let Some(e) = folder.entries.iter().find(|e| e.name == single.name)
                {
                    let size = if e.dir {
                        "文件夹".into()
                    } else {
                        theme::format_bytes(e.size)
                    };
                    d = d
                        .child(div().truncate().text_color(rgb(p.text)).child(child(
                            Side::Remote,
                            &folder.path,
                            &e.name,
                        )))
                        .child(format!(
                            "{size} · 当前权限 {:03o}",
                            e.mode.unwrap_or_default()
                        ))
                        .child(format!("修改时间 · {}", modified_time(e)))
                        .child(format!(
                            "所有者 UID {}   用户组 GID {}",
                            e.uid.map_or("—".into(), |v| v.to_string()),
                            e.gid.map_or("—".into(), |v| v.to_string())
                        ));
                } else {
                    d = d.child(format!("选中 {} 项 · 统一设置以下权限", items.len()));
                }
                let bits = u32::from_str_radix(value.trim(), 8)
                    .ok()
                    .filter(|m| *m <= 0o777)
                    .unwrap_or(0);
                for (r, who) in ["所有者", "用户组", "其他人"].into_iter().enumerate() {
                    let mut row = div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().w(px(50.)).child(who));
                    for (c, what) in ["读", "写", "执行"].into_iter().enumerate() {
                        let mask = 1u32 << (8 - r * 3 - c);
                        row = row.child(
                            gpui_component::checkbox::Checkbox::new(("mode", r * 3 + c))
                                .debug_selector(|| format!("permission-{r}-{c}"))
                                .checked(bits & mask != 0)
                                .label(what)
                                .on_click(cx.listener(move |ui, _, w, cx| {
                                    if let Some([_, pane]) = ui.files.get(&session) {
                                        pane.new_name.update(cx, |s, cx| {
                                            s.set_value(format!("{:03o}", bits ^ mask), w, cx)
                                        });
                                        cx.notify();
                                    }
                                })),
                        );
                    }
                    d = d.child(row);
                }
                if items.iter().any(|e| e.dir) {
                    d = d.child(
                        gpui_component::checkbox::Checkbox::new("recursive-mode")
                            .debug_selector(|| "recursive-mode".into())
                            .checked(*recursive)
                            .label("同时修改所有子目录和文件")
                            .on_click(cx.listener(move |ui, checked, _, cx| {
                                if let Some([_, pane]) = ui.files.get_mut(&session)
                                    && let Some(Permissions { recursive, .. }) = &mut pane.action
                                {
                                    *recursive = *checked;
                                    cx.notify();
                                }
                            })),
                    );
                    if *recursive {
                        d = d.child(
                            div()
                                .text_color(rgb(p.warn))
                                .child("将对所有层级应用相同权限，目录需执行权限才能进入。"),
                        );
                    }
                }
                d
            }
            _ => d,
        }
    }

    pub(super) fn existing_destination(
        &self,
        id: SessionId,
        plan: &Plan,
        cx: &App,
    ) -> Option<bool> {
        let side = if plan.options.peer.is_some() || plan.from == Side::Local {
            Side::Remote
        } else {
            Side::Local
        };
        let pane = &self.files.get(&plan.options.peer.unwrap_or(id))?[side as usize];
        let path = if plan.from == Side::Local {
            &plan.remote
        } else {
            &plan.local
        };
        if pane.ready_path(cx)? != path.as_str() {
            return None;
        }
        pane.folder
            .as_ref()?
            .entries
            .iter()
            .find(|e| {
                e.name == plan.name
                    || (side == Side::Local && e.name.eq_ignore_ascii_case(&plan.name))
            })
            .map(|e| e.dir)
    }

    pub(super) fn delete_dialog(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.files_visible() {
            return None;
        }
        let session = self.live_id()?;
        let panes = self.files.get(&session)?;
        let side = [Side::Remote, Side::Local].into_iter().find(|s| {
            let pane = &panes[*s as usize];
            (*s == Side::Remote || self.transfer_view)
                && pane.pending.is_none()
                && matches!(pane.action, Some(Delete(_)))
        })?;
        let index = side as usize;
        let pane = &panes[index];
        let Some(Delete(items)) = &pane.action else {
            return None;
        };
        let p = theme::p();
        let folders = items.iter().filter(|item| item.dir).count();
        let count = items.len();
        let title = if folders == 0 {
            format!("永久删除 {count} 个文件？")
        } else if folders == count {
            format!("永久删除 {folders} 个文件夹？")
        } else {
            format!("永久删除 {} 个文件和 {folders} 个文件夹？", count - folders)
        };
        let source = if side == Side::Local {
            "本机"
        } else {
            "终端"
        };
        let path = pane.folder.as_ref()?.path.clone();
        let card = theme::card_chrome(448.)
            .max_w_full()
            .debug_selector(|| "delete-confirmation".into())
            .child(
                div()
                    .flex()
                    .gap_3()
                    .items_center()
                    .child(
                        div()
                            .size(px(36.))
                            .rounded_full()
                            .bg(rgba(p.danger_bg))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icons::icon("trash", 18., p.danger)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(rgb(p.text_muted))
                                    .truncate()
                                    .child(format!("{source} · {path}")),
                            ),
                    ),
            )
            .child(
                div()
                    .id("delete-preview")
                    .max_h(px(144.))
                    .overflow_y_scroll()
                    .px_3()
                    .py_1()
                    .rounded_lg()
                    .bg(rgb(p.canvas))
                    .border_1()
                    .border_color(rgb(p.border_subtle))
                    .children(items.iter().map(|item| {
                        div()
                            .flex()
                            .h(px(29.))
                            .gap_2()
                            .items_center()
                            .text_sm()
                            .child(icons::icon(
                                if item.dir { "folder" } else { "file" },
                                15.,
                                if item.dir { p.info } else { p.text_dim },
                            ))
                            .child(div().flex_1().min_w_0().truncate().child(item.name.clone()))
                    })),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(p.text_muted))
                    .child(if folders > 0 {
                        "文件夹中的所有内容（包括隐藏文件）都会被删除，无法撤销。"
                    } else {
                        "文件不会移入回收站，删除后无法恢复。"
                    }),
            )
            .when_some(pane.error, |d, e| d.child(theme::alert(e)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .pt_2()
                    .child(
                        Button::new(("cancel-action", index))
                            .debug_selector(|| "cancel-delete".into())
                            .label("取消")
                            .on_click(cx.listener(move |ui, _, w, cx| {
                                if let Some(panes) = ui.files.get_mut(&session) {
                                    let pane = &mut panes[index];
                                    if pane.pending.is_none()
                                        && matches!(pane.action, Some(Delete(_)))
                                    {
                                        pane.action = None;
                                        pane.error = None;
                                        pane.list_focus.focus(w);
                                        cx.notify();
                                    }
                                }
                            })),
                    )
                    .child(
                        Button::new(("create", index))
                            .debug_selector(|| format!("apply-action-{index}"))
                            .danger()
                            .label("永久删除")
                            .disabled(pane.ready_path(cx).is_none())
                            .on_click(cx.listener(move |ui, _, _, cx| {
                                if ui.live_id() == Some(session)
                                    && ui.files.get(&session).is_some_and(|panes| {
                                        matches!(panes[index].action, Some(Delete(_)))
                                    })
                                {
                                    ui.browse(side, None, true, cx)
                                }
                            })),
                    ),
            );
        Some(theme::scrim().p_4().child(card))
    }

    pub fn file_panel(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let Some(session) = self.active else {
            return div();
        };
        let Some(panes) = self.files.get(&session) else {
            return div();
        };
        let ready = panes
            .iter()
            .all(|pane| pane.ready_path(cx).is_some() && pane.action.is_none());
        let dual = self.transfer_view;
        let p = theme::p();
        let available = width - DIVIDER;
        let minimum = 350f32.min(available / 2.);
        let left = (available * self.transfer_split).clamp(minimum, available - minimum);
        let mut root = div()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .bg(rgb(p.surface))
            .capture_key_down(cx.listener(move |ui, e: &KeyDownEvent, w, cx| {
                if e.keystroke.key != "escape" {
                    return;
                }
                cx.stop_propagation();
                if ui.proposed.take().is_some() {
                    cx.notify();
                    return;
                }
                if let Some(panes) = ui.files.get_mut(&session) {
                    for pane in panes {
                        let list_focused = pane.list_focus.is_focused(w);
                        if !list_focused
                            && ![&pane.path, &pane.new_name, &pane.filter]
                                .iter()
                                .any(|f| f.read(cx).focus_handle(cx).is_focused(w))
                        {
                            continue;
                        }
                        if pane.action.is_some() {
                            if pane.pending.is_none() {
                                pane.action = None;
                                pane.error = None;
                                pane.list_focus.focus(w);
                                cx.notify();
                            }
                            return;
                        }
                        if list_focused {
                            pane.clipboard = None;
                            pane.error = None;
                            pane.clear_selection();
                            break;
                        }
                        if pane.editing {
                            if let Some(dir) = &pane.folder {
                                pane.path
                                    .update(cx, |s, cx| s.set_value(dir.path.clone(), w, cx));
                            }
                            pane.editing = false;
                        } else if pane.filtering {
                            pane.filtering = false;
                            pane.filter.update(cx, |s, cx| s.set_value("", w, cx));
                        }
                        pane.error = None;
                    }
                }
                ui.focus.focus(w);
                cx.notify();
            }));
        let order = if dual && self.local_first {
            [Side::Local, Side::Remote]
        } else {
            [Side::Remote, Side::Local]
        };
        for (position, side) in order.into_iter().take(if dual { 2 } else { 1 }).enumerate() {
            if position == 1 {
                root = root.child(self.file_divider(width, cx));
            }
            let index = side as usize;
            let pane = &panes[index];
            let filter = pane.filter.read(cx).value().trim().to_lowercase();
            let visible: Vec<usize> = pane
                .folder
                .iter()
                .flat_map(|folder| folder.entries.iter())
                .enumerate()
                .filter_map(|(i, entry)| pane.matches_filter(&entry.name, &filter).then_some(i))
                .collect();
            let count = visible.len();
            let opened = pane.ready_path(cx).is_some();
            let up = pane.folder.as_ref().and_then(|f| {
                let dest = parent(side, &f.path);
                (dest != f.path).then_some(dest)
            });
            let (title, badge_fg, badge_bg) = if side == Side::Local {
                ("本机", theme::p().info, theme::p().info_bg)
            } else {
                ("终端", theme::p().accent_text, theme::p().accent_bg)
            };
            let selected: Vec<_> = pane
                .selected
                .iter()
                .filter_map(|&i| pane.folder.as_ref()?.entries.get(i))
                .filter(|_| opened && pane.action.is_none())
                .collect();
            let names: Rc<[String]> = selected.iter().map(|e| e.name.clone()).collect();
            let pane_width = if !dual {
                available
            } else if position == 0 {
                left
            } else {
                available - left
            };

            let tool = |id: &'static str, icon, hint: &'static str| {
                Button::new((id, index))
                    .ghost()
                    .small()
                    .icon(icons::glyph(icon))
                    .tooltip(hint)
            };
            let view = cx.weak_entity();
            let order = pane.order;
            let show_dotfiles = pane.show_dotfiles;
            let detailed = pane.details;
            let row_height = if detailed { 44. } else { 28. };
            let view_menu = tool("file-view", "list", "排序与显示")
                .debug_selector(|| format!("file-view-{index}"))
                .disabled(!opened || pane.editing || pane.action.is_some())
                .dropdown_menu_with_anchor(Corner::TopLeft, move |mut menu, _, _| {
                    let item = |label: &'static str, choice: Option<FileOrder>| {
                        let view = view.clone();
                        PopupMenuItem::new(label)
                            .checked(choice.map_or(show_dotfiles, |sort| sort == order))
                            .on_click(move |_, w, cx| {
                                let _ = view.update(cx, |ui, cx| {
                                    if ui.live_id() == Some(session)
                                        && ui.ready_directory(side, cx).is_some()
                                        && let Some(panes) = ui.files.get_mut(&session)
                                    {
                                        panes[index].change_view(choice);
                                        panes[index].list_focus.focus(w);
                                        cx.notify();
                                    }
                                });
                            })
                    };
                    for (label, sort) in [
                        ("名称升序", FileOrder::Name),
                        ("名称降序", FileOrder::NameDesc),
                        ("从小到大", FileOrder::Smallest),
                        ("从大到小", FileOrder::Largest),
                        ("最近修改", FileOrder::Recent),
                    ] {
                        menu = menu.item(item(label, Some(sort)));
                    }
                    let handle = view.clone();
                    menu = menu.separator().item(
                        PopupMenuItem::new("详细信息").checked(detailed).on_click(
                            move |_, _, cx| {
                                let _ = handle.update(cx, |ui, cx| {
                                    if let Some(panes) = ui.files.get_mut(&session) {
                                        panes[index].details = !detailed;
                                        cx.notify();
                                    }
                                });
                            },
                        ),
                    );
                    if side == Side::Remote {
                        menu = menu.item(item("显示隐藏文件    Ctrl+H", None));
                    }
                    menu
                });
            let mut panel = div()
                .when(!dual || position != 0, |d| d.flex_1())
                .min_w_0()
                .min_h_0()
                .flex()
                .flex_col()
                .px_2()
                .when(dual && position == 0, |d| d.flex_shrink_0().w(px(left)))
                .text_size(px(13.))
                .when(dual, |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .h(px(38.))
                            .when(position == 0, |d| d.pr_3())
                            .when(position == 1, |d| d.pl_3())
                            .flex_shrink_0()
                            .child(theme::pill(title, badge_fg, badge_bg))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(if side == Side::Local {
                                        "此电脑".into()
                                    } else {
                                        self.current().map(|t| self.tab_name(t)).unwrap_or_default()
                                    }),
                            )
                            .child(
                                Button::new(("send", index))
                                    .debug_selector(|| format!("send-{index}"))
                                    .small()
                                    .primary()
                                    .disabled(names.is_empty() || !ready)
                                    .tooltip("传输选中的文件到另一栏，也可直接拖动")
                                    .label(match (side, position) {
                                        (Side::Local, 0) => "上传 →",
                                        (Side::Local, _) => "← 上传",
                                        (Side::Remote, 0) => "下载 →",
                                        (Side::Remote, _) => "← 下载",
                                    })
                                    .on_click(cx.listener({
                                        let names = names.clone();
                                        move |ui, _, _, cx| ui.propose(side, names.clone(), cx)
                                    })),
                            ),
                    )
                })
                .child(self.path_bar(session, side, pane, pane_width, cx))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .h(px(34.))
                        .flex_shrink_0()
                        .border_b_1()
                        .border_color(rgb(p.border_subtle))
                        .when(side == Side::Remote, |d| {
                            d.child(
                                tool("pwd", "terminal", "定位到终端最近识别的目录")
                                    .disabled(pane.prompt.is_none() || pane.pending.is_some())
                                    .on_click(cx.listener({
                                        let path = pane.prompt.clone();
                                        move |ui, _, _, cx| ui.browse(side, path.clone(), false, cx)
                                    })),
                            )
                        })
                        .child(
                            tool("search-files", "search", "筛选文件")
                                .debug_selector(|| format!("search-files-{index}"))
                                .disabled(pane.folder.is_none() || pane.action.is_some())
                                .when(pane.filtering, |b| b.bg(rgb(p.selected)))
                                .on_click(cx.listener(move |ui, _, w, cx| {
                                    if let Some(panes) = ui.files.get_mut(&session) {
                                        let pane = &mut panes[index];
                                        pane.filtering = !pane.filtering;
                                        pane.filter.update(cx, |s, cx| {
                                            if pane.filtering {
                                                s.focus(w, cx);
                                            } else {
                                                s.set_value("", w, cx);
                                            }
                                        });
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(view_menu)
                        .child(
                            tool("mkdir", "folder-add", "新建文件夹")
                                .disabled(!opened || pane.editing || pane.action.is_some())
                                .on_click(cx.listener(move |ui, _, w, cx| {
                                    ui.begin_file_action(side, NewFolder(String::new()), w, cx)
                                })),
                        )
                        .child(
                            tool("reload", "reload", "刷新目录")
                                .disabled(!opened)
                                .on_click(cx.listener(move |ui, _, _, cx| {
                                    ui.browse(side, None, false, cx)
                                })),
                        )
                        .when(side == Side::Remote, |d| {
                            let view = cx.weak_entity();
                            d.child(
                                tool("file-actions", "more", "文件操作")
                                    .debug_selector(|| "file-actions".into())
                                    .disabled(!opened || pane.editing || pane.action.is_some())
                                    .dropdown_menu_with_anchor(
                                        Corner::TopLeft,
                                        move |menu, w, cx| {
                                            Self::file_menu(menu, &view, session, side, w, cx)
                                        },
                                    ),
                            )
                        })
                        .child(div().flex_1())
                        .when(!dual, |d| {
                            d.child(
                                tool(
                                    "upload-file",
                                    "upload",
                                    "上传本机文件；文件夹可从「…」选择或直接拖入",
                                )
                                .debug_selector(|| "upload-file".into())
                                .disabled(!opened || pane.action.is_some())
                                .when(pane_width >= 374., |b| b.label("上传"))
                                .on_click(
                                    cx.listener(|ui, _, _, cx| {
                                        ui.choose_local(LocalPick::Files, cx)
                                    }),
                                ),
                            )
                            .child(
                                tool("download-file", "download", "选择文件或文件夹后下载到本机")
                                    .disabled(names.is_empty())
                                    .when(pane_width >= 374., |b| b.label("下载"))
                                    .on_click(cx.listener({
                                        let names = names.clone();
                                        move |ui, _, _, cx| {
                                            ui.choose_local(
                                                LocalPick::DownloadTo(names.clone()),
                                                cx,
                                            )
                                        }
                                    })),
                            )
                        }),
                )
                .when(pane.filtering && pane.action.is_none(), |d| {
                    d.child(
                        div()
                            .py_1()
                            .child(Input::new(&pane.filter).small().cleanable(true)),
                    )
                })
                .when_some(
                    pane.action.as_ref().filter(|a| {
                        pane.pending.is_none() && !matches!(a, Paste { .. } | Delete(_))
                    }),
                    |d, action| {
                        let label = match action {
                            NewFolder(_) => "新建文件夹",
                            NewFile(_) => "新建文件",
                            Rename { .. } => "重命名",
                            BatchRename { .. } => "批量改名",
                            Pack { .. } => "压缩",
                            Extract { .. } => "解压",
                            Delete(_) => unreachable!(),
                            Paste { .. } => unreachable!(),
                            Permissions { .. } => "应用权限",
                        };
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .py_2()
                                .child(Self::action_details(action, pane, session, cx))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .child(Input::new(&pane.new_name).small()),
                                        )
                                        .child(
                                            Button::new(("cancel-action", index))
                                                .small()
                                                .ghost()
                                                .label("取消")
                                                .disabled(pane.pending.is_some())
                                                .on_click(cx.listener(move |ui, _, w, cx| {
                                                    if let Some(panes) = ui.files.get_mut(&session)
                                                    {
                                                        panes[index].action = None;
                                                        panes[index].error = None;
                                                        panes[index].list_focus.focus(w);
                                                        cx.notify();
                                                    }
                                                })),
                                        )
                                        .child(
                                            Button::new(("create", index))
                                                .debug_selector(|| format!("apply-action-{index}"))
                                                .small()
                                                .primary()
                                                .label(label)
                                                .disabled(!opened)
                                                .on_click(cx.listener(move |ui, _, _, cx| {
                                                    ui.browse(side, None, true, cx)
                                                })),
                                        ),
                                ),
                        )
                    },
                )
                .when_some(pane.error, |d, e| d.child(theme::alert(e)))
                .when(!opened && pane.pending.is_none(), |d| {
                    if let Some(folder) = &pane.folder {
                        let previous = folder.path.clone();
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_xs()
                                        .text_color(rgb(theme::p().text_muted))
                                        .child(format!("仍在显示：{previous}")),
                                )
                                .child(
                                    Button::new(("restore-path", index))
                                        .xsmall()
                                        .ghost()
                                        .label("还原路径")
                                        .on_click(cx.listener(move |ui, _, w, cx| {
                                            if let Some(panes) = ui.files.get_mut(&session) {
                                                panes[index].path.update(cx, |s, cx| {
                                                    s.set_value(previous.clone(), w, cx)
                                                });
                                                panes[index].error = None;
                                                panes[index].editing = false;
                                                cx.notify();
                                            }
                                        })),
                                ),
                        )
                    } else {
                        d
                    }
                });
            if let Some(up) = up {
                panel = panel.child(
                    div()
                        .id(("up", index))
                        .debug_selector(|| format!("up-{index}"))
                        .flex()
                        .items_center()
                        .h(px(28.))
                        .flex_shrink_0()
                        .px_2()
                        .gap_2()
                        .rounded_md()
                        .cursor_pointer()
                        .hover(|d| d.bg(rgb(p.elevated)))
                        .child(icons::icon("arrow-up", 14., p.text_muted))
                        .child("..")
                        .on_click(cx.listener(move |ui, _, _, cx| {
                            ui.browse(side, Some(up.clone()), false, cx)
                        })),
                );
            }
            let pending_label = match pane.action.as_ref() {
                Some(Paste { cut: true, .. }) => "正在移动所选项目…",
                Some(Paste { .. }) => "正在复制所选项目…",
                Some(Delete(_)) => "正在删除",
                Some(NewFolder(_) | NewFile(_)) => "正在创建…",
                Some(Rename { .. }) => "正在重命名…",
                Some(Pack { .. }) => "正在读取并压缩文件…",
                Some(Extract { .. }) => "正在校验压缩包并解压…",
                Some(Permissions { .. }) => "正在应用权限…",
                Some(BatchRename { .. }) => "正在批量重命名…",
                _ => "正在读取目录…",
            };
            panel = if pane.folder.is_some() {
                if count == 0 {
                    let view = cx.weak_entity();
                    let empty = div()
                        .id(("empty-files", index))
                        .flex_1()
                        .py_4()
                        .on_click(cx.listener(move |ui, _, w, cx| {
                            if let Some(panes) = ui.files.get(&session) {
                                panes[index].list_focus.focus(w);
                                cx.notify();
                            }
                        }))
                        .text_color(rgb(theme::p().text_dim))
                        .child(
                            if filter.is_empty()
                                && !pane.show_dotfiles
                                && pane.folder.as_ref().is_some_and(|f| !f.entries.is_empty())
                            {
                                "仅有隐藏项目。在「排序与显示」中开启显示。"
                            } else if filter.is_empty() {
                                "没有可显示的普通文件或文件夹。"
                            } else {
                                "当前目录没有匹配项，请清除筛选或换个关键词。"
                            },
                        );
                    panel.debug_selector(|| format!("empty-{index}")).child(
                        div()
                            .id(("empty-menu", index))
                            .flex()
                            .flex_1()
                            .child(empty.context_menu(move |menu, w, cx| {
                                Self::file_menu(menu, &view, session, side, w, cx)
                            })),
                    )
                } else {
                    let drag_names = names.clone();
                    panel.child(
                        uniform_list(
                            ("directory", index),
                            count,
                            cx.processor(move |ui, range: std::ops::Range<usize>, _, cx| {
                                range
                                    .filter_map(|row| {
                                        let i = *visible.get(row)?;
                                        let folder =
                                            ui.files.get(&session)?[index].folder.as_ref()?;
                                        let entry = folder.entries.get(i)?;
                                        let row = div()
                                            .id(("entry", i + index * 2000))
                                            .debug_selector(|| format!("file-{index}-{i}"))
                                            .w_full()
                                            .flex()
                                            .items_center()
                                            .px_2()
                                            .gap_2()
                                            .h(px(row_height))
                                            .rounded_md()
                                            .hover(|s| s.bg(rgb(theme::p().elevated)))
                                            .child(icons::icon(
                                                if entry.dir { "folder" } else { "file" },
                                                15.,
                                                if entry.dir {
                                                    p.info
                                                } else {
                                                    match entry
                                                        .name
                                                        .rsplit('.')
                                                        .next()
                                                        .unwrap_or_default()
                                                    {
                                                        "js" | "json" | "ts" | "toml" | "yaml" => {
                                                            p.warn
                                                        }
                                                        "gz" | "zip" | "tar" | "html" => p.danger,
                                                        "png" | "jpg" | "svg" | "ico" => p.success,
                                                        "rs" | "css" | "py" | "sh" => p.accent_text,
                                                        _ => p.text_dim,
                                                    }
                                                },
                                            ))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_color(rgb(if entry.dir {
                                                        theme::p().text
                                                    } else {
                                                        theme::p().text_muted
                                                    }))
                                                    .child(
                                                        div().truncate().child(entry.name.clone()),
                                                    )
                                                    .when(detailed, |d| {
                                                        d.child(
                                                            div()
                                                                .text_xs()
                                                                .text_color(rgb(p.text_dim))
                                                                .truncate()
                                                                .child(details(entry)),
                                                        )
                                                    }),
                                            );
                                        let active =
                                            ui.files.get(&session)?[index].selected.contains(&i);
                                        let row = if entry.dir {
                                            ui.file_drop_target(
                                                row,
                                                session,
                                                side,
                                                Some(entry.name.clone()),
                                                cx,
                                            )
                                        } else {
                                            row
                                        };
                                        let view = cx.weak_entity();
                                        let row = row
                                            .cursor_pointer()
                                            .when(dual && ready, |r| {
                                                r.on_drag(
                                                    DragFiles {
                                                        session,
                                                        from: side,
                                                        directory: folder.path.clone(),
                                                        names: if active {
                                                            drag_names.clone()
                                                        } else {
                                                            Rc::from([entry.name.clone()])
                                                        },
                                                    },
                                                    |drag, _, _, cx| {
                                                        cx.stop_propagation();
                                                        cx.new(|_| drag.clone())
                                                    },
                                                )
                                            })
                                            .when(active, |r| {
                                                r.bg(rgb(p.selected)).child(icons::icon(
                                                    "check",
                                                    14.,
                                                    p.accent_text,
                                                ))
                                            })
                                            .child(
                                                div().text_xs().text_color(rgb(p.text_dim)).child(
                                                    if entry.dir {
                                                        "--".to_owned()
                                                    } else {
                                                        theme::format_bytes(entry.size)
                                                    },
                                                ),
                                            )
                                            .on_mouse_down(
                                                MouseButton::Right,
                                                cx.listener(move |ui, _, w, cx| {
                                                    if let Some(panes) = ui.files.get_mut(&session)
                                                    {
                                                        let pane = &mut panes[index];
                                                        if pane.action.is_some() {
                                                            return;
                                                        }
                                                        pane.list_focus.focus(w);
                                                        if !pane.selected.contains(&i) {
                                                            pane.select_file(
                                                                i,
                                                                Modifiers::default(),
                                                                cx,
                                                            );
                                                        }
                                                        cx.notify();
                                                    }
                                                }),
                                            )
                                            .on_click(cx.listener(
                                                move |ui, event: &ClickEvent, w, cx| {
                                                    let Some(panes) = ui.files.get_mut(&session)
                                                    else {
                                                        return;
                                                    };
                                                    let pane = &mut panes[index];
                                                    if pane.action.is_some() {
                                                        return;
                                                    }
                                                    pane.list_focus.focus(w);
                                                    let mods = event.modifiers();
                                                    pane.select_file(i, mods, cx);
                                                    ui.error = None;
                                                    if event.click_count() == 2
                                                        && !mods.shift
                                                        && !mods.control
                                                        && ui.live_id() == Some(session)
                                                    {
                                                        ui.file_op(side, FileOp::Open, w, cx);
                                                    }
                                                    cx.notify();
                                                },
                                            ));
                                        Some(
                                            div()
                                                .id(("file-menu", i + index * 2000))
                                                .w_full()
                                                .h(px(row_height))
                                                .child(row.context_menu(move |menu, w, cx| {
                                                    Self::file_menu(
                                                        menu, &view, session, side, w, cx,
                                                    )
                                                })),
                                        )
                                    })
                                    .collect()
                            }),
                        )
                        .track_scroll(pane.scroll.clone())
                        .w_full()
                        .flex_1()
                        .min_h_0(),
                    )
                }
            } else if pane.pending.is_some() {
                panel.child(div().flex_1())
            } else {
                panel.child(
                    div()
                        .py_4()
                        .text_color(rgb(theme::p().text_dim))
                        .child("输入目录路径后点“打开”。"),
                )
            };
            if let Some(Paste { source, items, cut }) = &pane.clipboard
                && pane.action.is_none()
            {
                let verb = if *cut { "剪切" } else { "复制" };
                panel = panel.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .py_1()
                        .border_t_1()
                        .border_color(rgb(p.border_subtle))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .truncate()
                                .child(format!("已{verb} {} 项 · {source}", items.len())),
                        )
                        .child(
                            Button::new("paste-here")
                                .debug_selector(|| "paste-here".into())
                                .xsmall()
                                .label("粘贴到此处")
                                .disabled(
                                    !opened
                                        || pane.editing
                                        || pane.ready_path(cx) == Some(source.as_str()),
                                )
                                .on_click(cx.listener(move |ui, _, w, cx| {
                                    ui.file_op(side, FileOp::Paste, w, cx)
                                })),
                        )
                        .child(
                            Button::new("cancel-clipboard")
                                .xsmall()
                                .ghost()
                                .label("取消")
                                .on_click(cx.listener(move |ui, _, _, cx| {
                                    if let Some(panes) = ui.files.get_mut(&session) {
                                        panes[index].clipboard = None;
                                        panes[index].error = None;
                                        cx.notify();
                                    }
                                })),
                        ),
                );
            }
            // Keep the last listing visible and block input until its matching ticket returns.
            let panel = if pane.pending.is_some() {
                let status = match &pane.action {
                    Some(Delete(items)) => format!("正在删除 {} 项…", items.len()),
                    _ => pending_label.to_owned(),
                };
                panel.relative().child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .occlude()
                        .debug_selector(|| format!("folder-busy-{index}"))
                        .bg(rgba(if theme::is_light() {
                            0xffffff55
                        } else {
                            0x00000033
                        }))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .px_4()
                                .py_2()
                                .rounded_lg()
                                .shadow_md()
                                .border_1()
                                .border_color(rgb(p.border))
                                .bg(rgb(p.surface))
                                .text_sm()
                                .child(
                                    gpui_component::spinner::Spinner::new()
                                        .icon(icons::glyph("reload"))
                                        .color(rgb(p.accent).into())
                                        .small(),
                                )
                                .child(status),
                        ),
                )
            } else {
                panel
            };
            let panel = panel.child(
                div()
                    .debug_selector(|| format!("selected-{index}-{}", names.len()))
                    .mt_auto()
                    .py_1p5()
                    .border_t_1()
                    .border_color(rgb(theme::p().border_subtle))
                    .text_xs()
                    .text_color(rgb(theme::p().text_muted))
                    .truncate()
                    .child(if names.len() > 1 {
                        let folders = selected.iter().filter(|e| e.dir).count();
                        if folders > 0 {
                            format!(
                                "已选 {} 个文件、{folders} 个文件夹 · 右键操作",
                                names.len() - folders
                            )
                        } else {
                            format!(
                                "已选 {} 项 · {} · Esc 取消",
                                names.len(),
                                theme::format_bytes(
                                    selected
                                        .iter()
                                        .fold(0u64, |sum, e| sum.saturating_add(e.size))
                                )
                            )
                        }
                    } else if let Some(name) = names.first() {
                        format!("已选 · {name} · 双击打开 / 右键操作")
                    } else if !filter.is_empty() {
                        format!(
                            "匹配 {count} / {} 项",
                            pane.folder.as_ref().map_or(0, |f| f.entries.len())
                        )
                    } else if !pane.show_dotfiles {
                        format!("{count} 项 · 已隐藏点文件 · Ctrl+H 显示")
                    } else if dual {
                        format!("{count} 项 · Ctrl / Shift 多选后拖到另一栏")
                    } else {
                        format!("{count} 项 · 右键操作 · 可拖入文件和文件夹")
                    }),
            );
            let panel = panel
                .id(("file-pane", index))
                .track_focus(&pane.list_focus)
                .capture_key_down(cx.listener(move |ui, e: &KeyDownEvent, w, cx| {
                    let Some(panes) = ui.files.get_mut(&session) else {
                        return;
                    };
                    let pane = &mut panes[index];
                    if ui.proposed.is_some()
                        || pane.action.is_some()
                        || !pane.list_focus.is_focused(w)
                    {
                        return;
                    }
                    let mods = e.keystroke.modifiers;
                    if mods.alt || (mods.shift && !(mods.control && e.keystroke.key == "c")) {
                        return;
                    }
                    match (mods.control, e.keystroke.key.as_str()) {
                        (true, "h") if side == Side::Remote => pane.change_view(None),
                        (true, "a") => {
                            pane.clear_selection();
                            pane.select_range(0, usize::MAX, cx);
                            pane.anchor = pane.selected.first().copied();
                        }
                        (true, "c") if mods.shift || side == Side::Local => {
                            ui.file_op(side, FileOp::CopyPath, w, cx)
                        }
                        (true, "c") => ui.file_op(side, FileOp::Copy, w, cx),
                        (true, "x") if side == Side::Remote => ui.file_op(side, FileOp::Cut, w, cx),
                        (true, "v") if side == Side::Remote => {
                            ui.file_op(side, FileOp::Paste, w, cx)
                        }
                        (false, "enter") => ui.file_op(side, FileOp::Open, w, cx),
                        (false, "f2") => ui.file_op(side, FileOp::Rename, w, cx),
                        (false, "delete") => ui.file_op(side, FileOp::Delete, w, cx),
                        _ => return,
                    }
                    cx.stop_propagation();
                    w.prevent_default();
                    cx.notify();
                }))
                .debug_selector(|| format!("file-pane-{index}"));
            root = root.child(self.file_drop_target(panel, session, side, None, cx));
        }
        root.when(dual, |d| {
            d.child(
                div()
                    .id("swap-files")
                    .debug_selector(|| "swap-files".into())
                    .absolute()
                    .left(px(left + DIVIDER / 2. - 15.))
                    .top_0()
                    .w(px(30.))
                    .h(px(38.))
                    .occlude()
                    .bg(rgb(p.surface))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_color(rgb(p.text_muted))
                    .hover(|d| d.text_color(rgb(p.accent_text)))
                    .child(svg().path("swap-horizontal").size(px(18.)))
                    .tooltip(|w, cx| gpui_component::tooltip::Tooltip::new("左右互换").build(w, cx))
                    .on_click(cx.listener(|ui, _, _, cx| {
                        ui.local_first = !ui.local_first;
                        cx.notify();
                    })),
            )
        })
    }
}

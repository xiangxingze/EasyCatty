//! Recent conversations live only as long as their exact terminal session.
use super::*;

pub(super) struct Chat {
    session: SessionId,
    pub(super) model: AiConfig,
    id: u64,
    items: Vec<AgentItem>,
    messages: Vec<serde_json::Value>,
    undo: Option<Undo>,
    picture: Option<Picture>,
    draft: Option<Entity<InputState>>,
    preview: Option<Entity<InputState>>,
    retry: Option<Retry>,
}

pub(crate) fn same_session(old: &Tab, new: &Tab) -> bool {
    old.id == new.id
        && old.online == new.online
        && old.local == new.local
        && old
            .connection
            .as_ref()
            .map(|c| (&c.target, c.identity, &c.jump))
            == new
                .connection
                .as_ref()
                .map(|c| (&c.target, c.identity, &c.jump))
}

// Extract the most recent displaced Q/A locally. No extra requests, tool output or reasoning.
pub(super) fn excerpt(history: &[serde_json::Value]) -> Option<[serde_json::Value; 2]> {
    let q = history.iter().rposition(|v| v["role"] == "user")?;
    let question = history[q]["content"]
        .as_str()?
        .split("\n\n[用户确认的终端选区")
        .next()?;
    if question.starts_with("[早前提问摘录]") {
        return None;
    }
    let answer = history.last()?;
    if answer["role"] != "assistant" || !answer["tool_calls"].is_null() {
        return None;
    }
    let text = answer["content"]
        .as_str()
        .or_else(|| answer["content"][0]["text"].as_str())?;
    let excerpt = |s: &str, n| {
        let prose = s.split("```").next().unwrap_or_default().trim();
        let cleaned = redact_sensitive(prose);
        cleaned.trim().chars().take(n).collect::<String>()
    };
    let (q, a) = (excerpt(question, 160), excerpt(text, 400));
    if q.is_empty() || a.is_empty() {
        return None;
    }
    Some([
        serde_json::json!({"role":"user","content":format!("[早前提问摘录] {q}")}),
        serde_json::json!({"role":"assistant","content":format!("[早前回复摘录，仅供参考] {a}")}),
    ])
}

impl EasyCatty {
    pub(crate) fn retain_agent_chats(&mut self, tabs: &[Tab]) {
        self.ai.recent.retain(|chat| {
            self.tabs.iter().any(|old| {
                old.id == chat.session
                    && tabs.iter().any(|new| new.online && same_session(old, new))
            })
        });
    }

    pub(crate) fn forget_agent_chats(&mut self, id: SessionId) {
        self.ai.recent.retain(|chat| chat.session != id);
    }

    pub(crate) fn archive_agent_chat(&mut self, cx: &mut Context<Self>) {
        let draft =
            (!self.ai.prompt.read(cx).value().trim().is_empty()).then(|| self.ai.prompt.clone());
        let preview = self.ai.preview.take();
        self.archive_chat(draft, preview, cx);
    }

    pub(super) fn archive_chat(
        &mut self,
        draft: Option<Entity<InputState>>,
        preview: Option<Entity<InputState>>,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.ai.session.or_else(|| self.live_id()) else {
            return;
        };
        if self.ai.items.is_empty()
            && draft.is_none()
            && preview.is_none()
            && self.ai.picture.is_none()
        {
            return;
        }
        // Only a failed response is resumable; stop_ai_run cancels all unfinished approvals.
        let retry = self.ai.retry.take();
        self.stop_ai_run(cx);
        self.ai.recent.insert(
            0,
            Chat {
                session,
                model: self.ai.config.clone(),
                id: self.ai.run_id,
                items: std::mem::take(&mut self.ai.items),
                messages: std::mem::take(&mut self.ai.llm_history),
                undo: self.ai.undo.take(),
                picture: self.ai.picture.take(),
                draft,
                preview,
                retry,
            },
        );
        self.ai.recent.truncate(12);
    }

    pub(super) fn switch_agent_chat(
        &mut self,
        id: Option<u64>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.ai.pending() {
            return;
        }
        let Some(sid) = self.live_id() else { return };
        let selected = if let Some(id) = id {
            let Some(i) = self.ai.recent.iter().position(|c| {
                c.id == id && c.session == sid && c.model.same_model(&self.ai.config)
            }) else {
                return;
            };
            Some(self.ai.recent.remove(i))
        } else {
            None
        };
        self.archive_agent_chat(cx);
        self.clear_ai_chat(cx);
        let mut draft = None;
        if let Some(chat) = selected {
            draft = chat.draft;
            self.ai.picture = chat.picture;
            self.ai.preview = chat.preview;
            if chat.model.mode == self.ai.config.mode {
                self.ai.retry = chat.retry;
            }
            self.ai.session = Some(sid);
            self.ai.items = chat.items;
            self.ai.llm_history = chat.messages;
            self.ai.undo = chat.undo;
            self.ai.scroll.scroll_to_bottom();
        }
        self.ai.prompt = draft.unwrap_or_else(|| AiState::new_prompt(w, cx));
        cx.notify();
    }

    pub(crate) fn has_agent_history(&self) -> bool {
        self.ai
            .recent
            .iter()
            .any(|c| Some(c.session) == self.active && c.model.same_model(&self.ai.config))
    }

    pub(super) fn agent_history_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.weak_entity();
        let sid = self.active;
        let titles = self
            .ai
            .recent
            .iter()
            .filter(|c| Some(c.session) == sid && c.model.same_model(&self.ai.config))
            .map(|c| {
                let draft = c.draft.as_ref().map(|input| input.read(cx).value());
                let title = c
                    .items
                    .iter()
                    .find_map(|item| match item {
                        AgentItem::User(s) => s.lines().next(),
                        _ => None,
                    })
                    .or_else(|| draft.as_deref()?.lines().next())
                    .or_else(|| c.picture.as_ref().map(|p| p.name.as_str()))
                    .unwrap_or("终端选区")
                    .chars()
                    .take(26)
                    .collect::<String>();
                let title = if draft.is_some() || c.preview.is_some() || c.picture.is_some() {
                    format!("草稿 · {title}")
                } else if c.retry.is_some() && c.model.mode == self.ai.config.mode {
                    format!("可重试 · {title}")
                } else {
                    title
                };
                (c.id, title)
            })
            .collect::<Vec<_>>();
        Button::new("agent-history")
            .small()
            .ghost()
            .icon(icons::glyph("clock"))
            .debug_selector(|| "agent-history".into())
            .tooltip("当前连接与模型的最近对话 · 断开后清除")
            .disabled(self.ai.pending() || !self.has_agent_history())
            .dropdown_menu_with_anchor(Corner::TopRight, move |mut menu, _, _| {
                menu = menu
                    .max_h(px(320.))
                    .scrollable(true)
                    .label("当前连接与模型 · 最近对话");
                for (index, (id, title)) in titles.iter().enumerate() {
                    let id = *id;
                    let view = view.clone();
                    let title = title.clone();
                    menu = menu.item(
                        PopupMenuItem::element(move |_, _| {
                            div()
                                .max_w(px(235.))
                                .truncate()
                                .debug_selector(|| format!("agent-recent-{index}"))
                                .child(title.clone())
                        })
                        .on_click(move |_, w, cx| {
                            let _ = view.update(cx, |ui, cx| {
                                ui.switch_agent_chat(Some(id), w, cx);
                                ui.restore_focus(w, cx);
                            });
                        }),
                    );
                }
                let view = view.clone();
                menu.separator()
                    .item(
                        PopupMenuItem::new("清除本连接历史").on_click(move |_, _, cx| {
                            let _ = view.update(cx, |ui, cx| {
                                if let Some(id) = sid
                                    && ui.active == sid
                                {
                                    ui.forget_agent_chats(id);
                                    cx.notify();
                                }
                            });
                        }),
                    )
            })
    }
}

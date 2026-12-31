//! The active model is first. Credentials belong to an exact base URL, not a menu index.
use super::*;
use std::{collections::BTreeMap, fs};

#[derive(Clone, Default, Serialize, Deserialize)]
pub(crate) struct Profiles {
    #[serde(skip)]
    path: Option<PathBuf>,
    #[serde(skip)]
    pub(super) legacy_key: bool,
    pub(super) entries: Vec<AiConfig>,
    // Preserve imported Windows blobs, but never treat them as usable keys on Unix.
    keys: BTreeMap<String, Vec<u8>>,
    #[cfg(unix)]
    #[serde(skip)]
    session_keys: BTreeMap<String, zeroize::Zeroizing<String>>,
    pub(crate) mode: ExecMode,
}

impl AiConfig {
    pub(super) fn same_model(&self, other: &Self) -> bool {
        self.base_url == other.base_url && self.format == other.format && self.model == other.model
    }
}

impl Profiles {
    pub(crate) fn load(dir: PathBuf) -> Result<Self, String> {
        let path = dir.join("ai_profiles.json");
        let read_error = "无法读取模型配置，未覆盖原文件。";
        let mut store = if path.try_exists().map_err(|_| read_error)? {
            let data = fs::read(&path).map_err(|_| read_error)?;
            let mut book = serde_json::from_slice::<Self>(&data).map_err(|_| read_error)?;
            book.legacy_key = cfg!(windows)
                && dir.join("ai_key.dpapi").exists()
                && dir.join("ai_config.json").exists();
            book
        } else {
            let mut book = Self::default();
            let old = dir.join("ai_config.json");
            if old.try_exists().map_err(|_| read_error)? {
                let cfg: AiConfig = serde_json::from_slice(&fs::read(old).map_err(|_| read_error)?)
                    .map_err(|_| read_error)?;
                let key = dir.join("ai_key.dpapi");
                if cfg!(windows) && key.try_exists().map_err(|_| read_error)? {
                    let bytes = fs::read(key).map_err(|_| read_error)?;
                    let secret = zeroize::Zeroizing::new(vault::open_named("ai-api-key", &bytes)?);
                    book.set_key(&cfg.base_url, &secret)?;
                    book.legacy_key = true;
                }
                book.mode = cfg.mode;
                book.entries.push(cfg);
            }
            book
        };
        store.path = Some(path);
        Ok(store)
    }

    pub(super) fn current(&self) -> AiConfig {
        let mut cfg = self.entries.first().cloned().unwrap_or_default();
        cfg.mode = self.mode;
        cfg
    }

    pub(super) fn has_key(&self, url: &str) -> bool {
        #[cfg(windows)]
        let keys = &self.keys;
        #[cfg(unix)]
        let keys = &self.session_keys;
        keys.contains_key(url)
    }

    #[cfg(unix)]
    pub(super) fn key(&self, url: &str) -> Result<Option<String>, String> {
        Ok(self
            .session_keys
            .get(url)
            .map(|key| key.as_str().to_owned()))
    }

    #[cfg(windows)]
    pub(super) fn key(&self, url: &str) -> Result<Option<String>, String> {
        self.keys
            .get(url)
            .map(|bytes| {
                vault::open_named(&format!("ai-api-key/{url}"), bytes)
                    .map_err(|_| "无法读取该地址的密钥，请重新输入。".to_owned())
            })
            .transpose()
    }
    fn set_key(&mut self, url: &str, key: &str) -> Result<(), String> {
        if key.chars().any(char::is_control) {
            return Err("密钥包含无效字符。".into());
        }
        #[cfg(windows)]
        self.keys.insert(
            url.to_owned(),
            vault::seal_named(&format!("ai-api-key/{url}"), key)?,
        );
        #[cfg(unix)]
        self.session_keys
            .insert(url.to_owned(), zeroize::Zeroizing::new(key.to_owned()));
        Ok(())
    }

    // Only Windows DPAPI blobs may be persisted alongside the model settings.
    pub(super) fn commit(&mut self, mut next: Self) -> Result<(), String> {
        let path = self.path.as_ref().ok_or("无法定位模型配置，未保存。")?;
        let dir = path.parent().ok_or("无效的模型配置目录。")?;
        let err = "保存模型配置失败，请检查文件权限。";
        let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|_| err)?;
        serde_json::to_writer(&mut tmp, &next).map_err(|_| err)?;
        tmp.as_file().sync_all().map_err(|_| err)?;
        tmp.persist(path).map_err(|_| err)?;
        // Retire the legacy key only after a durable commit. Surface cleanup failures in settings.
        if self.legacy_key {
            next.legacy_key = match fs::remove_file(dir.join("ai_key.dpapi")) {
                Ok(()) => false,
                Err(e) => e.kind() != std::io::ErrorKind::NotFound,
            };
        }
        *self = next;
        Ok(())
    }

    pub(super) fn save(&mut self, cfg: AiConfig, key: &str) -> Result<(), String> {
        let mut next = self.clone();
        if !key.is_empty() {
            next.set_key(&cfg.base_url, key)?;
        }
        if !is_local_endpoint(&cfg.base_url) && !next.has_key(&cfg.base_url) {
            return Err("请为这个地址输入 API Key，其他地址的密钥不会复用。".into());
        }
        next.entries.retain(|c| !c.same_model(&cfg));
        next.mode = cfg.mode;
        next.entries.insert(0, cfg);
        self.commit(next)
    }

    fn remove_current(&mut self, forget_key_only: bool) -> Result<(), String> {
        let mut next = self.clone();
        let url = next.current().base_url;
        if !forget_key_only && !next.entries.is_empty() {
            next.entries.remove(0);
        }
        if forget_key_only || !next.entries.iter().any(|c| c.base_url == url) {
            #[cfg(windows)]
            next.keys.remove(&url);
            #[cfg(unix)]
            next.session_keys.remove(&url);
        }
        self.commit(next)
    }
}

impl EasyCatty {
    fn profile_locked(&self, cx: &App) -> bool {
        self.ai.pending() || self.ai.probing.is_some() || self.ai.model_dirty(cx)
    }

    pub(super) fn finish_profile_change(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
        reset_address: bool,
    ) {
        let picture = self.ai.picture.take();
        let config = self.ai.profiles.current();
        if !(reset_address && self.ai.config.base_url == config.base_url)
            && self
                .ai
                .profiles
                .entries
                .iter()
                .any(|c| c.same_model(&self.ai.config))
        {
            // The draft stays in the composer on a model switch, not in two chats.
            self.archive_chat(None, None, cx);
        }
        let profiles = &self.ai.profiles;
        self.ai.recent.retain(|chat| {
            (!reset_address || chat.model.base_url != config.base_url)
                && profiles
                    .entries
                    .iter()
                    .any(|cfg| cfg.same_model(&chat.model))
        });
        let preview = self.ai.preview.take();
        self.clear_ai_chat(cx);
        self.ai.preview = preview;
        self.ai.picture = picture;
        self.ai.config = config;
        self.ai.has_key = self.ai.profiles.has_key(&self.ai.config.base_url);
        self.reset_model_draft(w, cx);
    }

    fn select_profile(&mut self, cfg: &AiConfig, w: &mut Window, cx: &mut Context<Self>) {
        if self.profile_locked(cx) || self.ai.config.same_model(cfg) {
            return;
        }
        let mut next = self.ai.profiles.clone();
        let Some(i) = next.entries.iter().position(|c| c.same_model(cfg)) else {
            return;
        };
        next.entries[..=i].rotate_right(1);
        if let Err(e) = self.ai.profiles.commit(next) {
            self.ai.error = Some(e);
            cx.notify();
            return;
        }
        self.finish_profile_change(w, cx, false);
        if self.settings.is_none() {
            self.restore_focus(w, cx);
        }
    }

    fn remove_profile(&mut self, forget_key_only: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.profile_locked(cx) {
            return;
        }
        if let Err(e) = self.ai.profiles.remove_current(forget_key_only) {
            self.ai.error = Some(e);
            cx.notify();
            return;
        }
        self.finish_profile_change(w, cx, forget_key_only);
    }

    pub(super) fn profile_actions(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.weak_entity();
        let has_key = self.ai.has_key;
        let shared = self
            .ai
            .profiles
            .entries
            .iter()
            .skip(1)
            .any(|c| c.base_url == self.ai.config.base_url);
        Button::new("profile-actions")
            .small()
            .ghost()
            .icon(icons::glyph("more"))
            .disabled(self.profile_locked(cx))
            .tooltip("管理当前模型与密钥")
            .dropdown_menu_with_anchor(Corner::TopRight, move |mut menu, w, cx| {
                if has_key {
                    let view = view.clone();
                    menu = menu.submenu("清除该地址的密钥", w, cx, move |menu, _, _| {
                        let view = view.clone();
                        menu.label("清除同地址所有模型的密钥与对话").item(
                            PopupMenuItem::new("确认清除密钥").on_click(move |_, w, cx| {
                                let _ = view.update(cx, |ui, cx| ui.remove_profile(true, w, cx));
                            }),
                        )
                    });
                }
                let view = view.clone();
                menu.submenu("移除当前模型", w, cx, move |menu, _, _| {
                    let view = view.clone();
                    menu.label(if has_key && !shared {
                        "同时清除该地址的密钥和对话"
                    } else {
                        "同时清除此模型的对话"
                    })
                    .item(
                        PopupMenuItem::new("确认移除模型").on_click(move |_, w, cx| {
                            let _ = view.update(cx, |ui, cx| ui.remove_profile(false, w, cx));
                        }),
                    )
                })
            })
    }

    pub(super) fn profile_menu(&self, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let p = theme::p();
        let entries = self.ai.profiles.entries.clone();
        let view = cx.weak_entity();
        let label = if !compact {
            format!("已保存 · {}", entries.len())
        } else if self.ai.online_ready() || !entries.is_empty() {
            self.ai.config.model.clone()
        } else {
            "选择模型".to_owned()
        };
        let id = if compact {
            "ai-model"
        } else {
            "saved-profiles"
        };
        let button = Button::new(id)
            .debug_selector(|| id.into())
            .small()
            .ghost()
            .compact()
            .min_w_0()
            .flex_shrink()
            .overflow_hidden()
            .text_color(rgb(p.text_muted))
            .when(compact, |b| {
                b.child(icons::icon("model", 16., p.text_muted))
            })
            .child(div().min_w_0().truncate().text_size(px(12.)).child(label))
            .child(icons::icon("chevron-down", 11., p.text_dim));
        if entries.is_empty() {
            return button
                .tooltip("选择模型 · 设置接口并获取模型列表")
                .on_click(
                    cx.listener(|ui, _, w, cx| ui.open_settings(settings::Section::Model, w, cx)),
                )
                .into_any_element();
        }
        button
            .disabled(self.profile_locked(cx))
            .tooltip(format!(
                "{} · {}",
                self.ai.config.base_url,
                self.ai.config.format.route()
            ))
            .dropdown_menu_with_anchor(
                if compact {
                    Corner::BottomLeft
                } else {
                    Corner::TopRight
                },
                move |mut menu, _, _| {
                    menu = menu
                        .min_w(px(288.))
                        .max_h(px(320.))
                        .scrollable(true)
                        .label("切换模型将新建对话");
                    for (index, cfg) in entries.iter().enumerate() {
                        let model = cfg.model.clone();
                        let protocol = if cfg.format == ApiFormat::Responses {
                            "Responses"
                        } else {
                            "Chat Completions"
                        };
                        let detail = cfg.base_url.clone();
                        let view = view.clone();
                        let cfg = cfg.clone();
                        menu = menu.item(
                            PopupMenuItem::element(move |_, _| {
                                div()
                                    .w(px(240.))
                                    .flex()
                                    .flex_col()
                                    .debug_selector(|| format!("saved-model-{index}"))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .flex_1()
                                                    .truncate()
                                                    .child(model.clone()),
                                            )
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .text_xs()
                                                    .text_color(rgb(theme::p().text_muted))
                                                    .child(protocol),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(theme::p().text_muted))
                                            .truncate()
                                            .child(detail.clone()),
                                    )
                            })
                            .checked(index == 0)
                            .on_click(move |_, w, cx| {
                                let _ = view.update(cx, |ui, cx| ui.select_profile(&cfg, w, cx));
                            }),
                        );
                    }
                    if compact {
                        let fetch = view.clone();
                        let view = view.clone();
                        menu = menu
                            .separator()
                            .item(PopupMenuItem::new("获取模型…").on_click(move |_, w, cx| {
                                let _ = fetch.update(cx, |ui, cx| {
                                    ui.open_settings(settings::Section::Model, w, cx);
                                    if ui.settings.is_some() && ui.ai.online_ready() {
                                        ui.probe_model(true, cx);
                                    }
                                });
                            }))
                            .item(PopupMenuItem::new("管理模型…").on_click(move |_, w, cx| {
                                let _ = view.update(cx, |ui, cx| {
                                    ui.open_settings(settings::Section::Model, w, cx)
                                });
                            }));
                    }
                    menu
                },
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{AiConfig, ApiFormat, Profiles, fs};

    #[cfg(windows)]
    #[test]
    fn profiles_migrate_the_legacy_key_and_scope_credentials_by_exact_address() {
        use super::{ExecMode, vault};
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let cfg = AiConfig {
            base_url: "https://example.invalid/v1".into(),
            mode: ExecMode::Manual,
            ..Default::default()
        };
        let old_key = dir.join("ai_key.dpapi");
        fs::write(
            dir.join("ai_config.json"),
            serde_json::to_vec(&cfg).unwrap(),
        )
        .unwrap();
        fs::write(
            &old_key,
            vault::seal_named("ai-api-key", "first-fixture").unwrap(),
        )
        .unwrap();
        let mut profiles = Profiles::load(dir.to_owned()).unwrap();
        assert_eq!(profiles.current(), cfg);
        assert_eq!(
            profiles.key(&cfg.base_url).unwrap().as_deref(),
            Some("first-fixture")
        );
        let other = AiConfig {
            base_url: "https://example.invalid/other".into(),
            ..cfg.clone()
        };
        assert_eq!(profiles.key(&other.base_url).unwrap(), None);
        assert!(profiles.save(other.clone(), "").is_err());
        assert!(old_key.exists());
        let same_url = AiConfig {
            format: ApiFormat::Responses,
            ..cfg.clone()
        };
        profiles.save(same_url.clone(), "").unwrap();
        assert!(!old_key.exists());
        profiles.save(same_url.clone(), "").unwrap();
        profiles.save(other.clone(), "second-fixture").unwrap();
        assert!(
            !fs::read_to_string(dir.join("ai_profiles.json"))
                .unwrap()
                .contains("-fixture")
        );
        let mut profiles = Profiles::load(dir.to_owned()).unwrap();
        assert_eq!(profiles.current(), other);
        assert_eq!(profiles.entries.len(), 3);
        assert_eq!(
            profiles.key(&other.base_url).unwrap().as_deref(),
            Some("second-fixture")
        );
        profiles.remove_current(true).unwrap();
        assert_eq!(profiles.key(&other.base_url).unwrap(), None);
        assert_eq!(profiles.current(), other);
        profiles.remove_current(false).unwrap();
        assert_eq!(profiles.current(), same_url);
        profiles.remove_current(false).unwrap();
        assert_eq!(profiles.current(), cfg);
        assert_eq!(
            profiles.key(&cfg.base_url).unwrap().as_deref(),
            Some("first-fixture")
        );
        profiles.remove_current(false).unwrap();
        let empty = Profiles::load(dir.to_owned()).unwrap();
        assert!(empty.keys.is_empty() && empty.entries.is_empty());
        assert_eq!(empty.current().mode, ExecMode::Manual);
    }

    #[cfg(unix)]
    #[test]
    fn unix_keys_follow_the_exact_address_and_never_reach_disk() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = AiConfig::default();
        let other = AiConfig {
            base_url: format!("{}/other", cfg.base_url),
            ..cfg.clone()
        };
        let same = AiConfig {
            format: ApiFormat::Responses,
            ..cfg.clone()
        };
        let legacy_key = dir.path().join("ai_key.dpapi");
        fs::write(&legacy_key, b"windows-blob").unwrap();
        fs::write(
            dir.path().join("ai_config.json"),
            serde_json::to_vec(&cfg).unwrap(),
        )
        .unwrap();
        let mut profiles = Profiles::load(dir.path().to_owned()).unwrap();
        assert!(!profiles.has_key(&cfg.base_url));
        profiles.save(cfg.clone(), "fixture-secret").unwrap();
        profiles.save(same.clone(), "").unwrap();
        assert!(profiles.save(other.clone(), "").is_err());
        assert_eq!(profiles.key(&other.base_url).unwrap(), None);
        assert_eq!(
            profiles.key(&same.base_url).unwrap().as_deref(),
            Some("fixture-secret")
        );
        let json = fs::read_to_string(dir.path().join("ai_profiles.json")).unwrap();
        assert!(!json.contains("fixture-secret") && !json.contains("session_keys"));
        assert_eq!(fs::read(legacy_key).unwrap(), b"windows-blob");
        let reopened = Profiles::load(dir.path().to_owned()).unwrap();
        assert_eq!(reopened.current(), same);
        assert!(!reopened.has_key(&cfg.base_url));
        profiles.remove_current(false).unwrap();
        assert!(profiles.has_key(&cfg.base_url));
        profiles.remove_current(true).unwrap();
        assert_eq!(profiles.key(&cfg.base_url).unwrap(), None);
        profiles.save(cfg.clone(), "replacement").unwrap();
        profiles.remove_current(false).unwrap();
        assert!(!profiles.has_key(&cfg.base_url));
    }

    #[test]
    fn unreadable_profiles_never_fall_back_to_a_stale_configuration() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ai_profiles.json");
        fs::write(&path, b"{").unwrap();
        fs::write(
            dir.path().join("ai_config.json"),
            serde_json::to_vec(&AiConfig::default()).unwrap(),
        )
        .unwrap();
        assert!(Profiles::load(dir.path().to_owned()).is_err());
        assert!(
            Profiles::default()
                .save(AiConfig::default(), "test-fixture")
                .is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), b"{");
    }
}

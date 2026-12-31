//! GPUI uses an in-memory test window. No OS input, external services, shell or saved profiles.
use super::library::{Host, Library};
use super::{EasyCatty, Page, Request, Root, Screen, Update, mpsc};
use gpui::{AppContext, EntityInputHandler, TestAppContext, VisualTestContext};
use protocol::{Credential, Direction, Input as Key, Size};

fn form(
    cx: &mut TestAppContext,
    db: Library,
) -> (
    gpui::Entity<EasyCatty>,
    mpsc::Receiver<Request>,
    &mut VisualTestContext,
) {
    cx.update(super::init);
    let (tx, rx) = mpsc::channel(32);
    let mut view = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let ui = cx.new(|cx| EasyCatty::with_requests(tx, Ok(db), window, cx));
        view = Some(ui.clone());
        Root::new(ui, window, cx)
    });
    (view.unwrap(), rx, cx)
}

#[gpui::test]
fn host_editor_is_modal_and_keeps_submit_visible(cx: &mut TestAppContext) {
    use gpui::{px, size};
    let (view, mut rx, cx) = form(cx, Library::memory());
    cx.update(|w, cx| view.update(cx, |ui, cx| ui.apply(Update::Form(None), w, cx)));
    for (width, height) in [(1200., 760.), (900., 580.)] {
        cx.simulate_resize(size(px(width), px(height)));
        cx.run_until_parked();
        let new = cx.debug_bounds("add-host").unwrap();
        let search = cx.debug_bounds("host-search").unwrap();
        assert!(search.right() < new.left() && search.size.width > px(180.));
        cx.simulate_click(new.center(), Default::default());
        cx.run_until_parked();
        let dialog = cx.debug_bounds("host-dialog").unwrap();
        assert_eq!(cx.debug_bounds("host-search"), Some(search));
        assert!((f32::from(dialog.center().x) - width / 2.).abs() < 2.);
        assert!(dialog.size.width > px(550.));
        let host = cx.debug_bounds("主机地址").unwrap();
        let port = cx.debug_bounds("端口").unwrap();
        assert!(
            host.left() >= dialog.left()
                && host.right() < port.left()
                && port.right() <= dialog.right()
        );
        if width == 1200. {
            assert!(cx.debug_bounds("分组").is_none());
        }
        let advanced = cx.debug_bounds("advanced").unwrap();
        cx.simulate_click(advanced.center(), Default::default());
        cx.run_until_parked();
        assert!(cx.debug_bounds("分组").is_some());
        assert!(cx.debug_bounds("connect-0").unwrap().bottom() < px(height));
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        cx.update(|_, cx| assert!(view.read(cx).drawer.is_none()));
        // Bounds can survive a frame swap. Click through to verify that the modal is gone.
        let quick = cx.debug_bounds("new-tab").unwrap();
        cx.simulate_click(quick.center(), Default::default());
        cx.run_until_parked();
        cx.update(|_, cx| assert!(view.read(cx).drawer == Some(super::Drawer::QuickConnect)));
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        cx.update(|_, cx| assert!(view.read(cx).drawer.is_none()));
        assert!(rx.try_recv().is_err());
    }
}

#[gpui::test]
fn terminal_focus_composition_and_key_routing(cx: &mut TestAppContext) {
    let (view, mut rx, cx) = form(cx, Library::memory());
    let apply = |update, cx: &mut VisualTestContext| {
        cx.update(|w, cx| view.update(cx, |ui, cx| ui.apply(update, w, cx)));
        cx.run_until_parked();
    };
    apply(Update::Form(None), cx);
    cx.update(|w, cx| view.update(cx, |ui, cx| ui.open_quick_connect(w, cx)));
    cx.run_until_parked();
    cx.simulate_keystrokes("a b");
    cx.update(|_, cx| {
        let ui = view.read(cx);
        assert_eq!(ui.host.read(cx).value().as_ref(), "ab");
        assert_eq!(ui.port.read(cx).value().as_ref(), "22");
    });
    cx.simulate_keystrokes("tab");
    cx.update(|w, cx| {
        use gpui::Focusable;
        let ui = view.read(cx);
        assert!(ui.port.read(cx).focus_handle(cx).is_focused(w));
    });
    apply(Update::Password, cx);
    cx.simulate_keystrokes("x");
    cx.update(|_, cx| {
        let Page::Password(field) = &view.read(cx).page else {
            panic!()
        };
        assert_eq!(field.read(cx).value().as_ref(), "x");
    });
    apply(
        Update::Layout(
            vec![protocol::Tab {
                id: 1,
                connection: None,
                online: true,
                local: false,
                log_file: None,
            }],
            Some(1),
        ),
        cx,
    );
    apply(
        Update::Frame(
            1,
            Screen {
                size: Size::INITIAL,
                lines: vec![],
                spans: vec![],
                cursor: Some((0, 0)),
                demo: false,
                offset: 0,
                history: 0,
                found: None,
            },
        ),
        cx,
    );
    assert!(matches!(rx.try_recv(), Ok(Request::Key(1, Key::Resize(_)))));
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            assert!(ui.focus.is_focused(w));
            ui.replace_and_mark_text_in_range(None, "zhong", None, w, cx);
            assert!(rx.try_recv().is_err());
            ui.replace_text_in_range(None, "中", w, cx);
            assert!(ui.composition.is_empty());
        });
    });
    cx.simulate_keystrokes("a enter backspace left ctrl-c tab");
    let mut got = Vec::new();
    while let Ok(Request::Key(1, key)) = rx.try_recv() {
        got.push(key)
    }
    assert_eq!(
        got,
        vec![
            Key::Text("中".into()),
            Key::Text("a".into()),
            Key::Text("\r".into()),
            Key::Text("\x7f".into()),
            Key::Arrow(Direction::Left),
            Key::Text("\x03".into()),
            Key::Text("\t".into())
        ]
    );
    cx.update(|_,cx|{
        view.update(cx,|ui,cx|{
            ui.disconnected(cx);
            assert!(matches!(ui.page,Page::Closed(reason) if reason.contains("SSH") && reason.contains("未自动重连")));
        });
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    assert!(rx.try_recv().is_err());
}

#[gpui::test]
fn host_key_prompt_precedes_password_and_only_persists_after_confirmation(cx: &mut TestAppContext) {
    let (view, mut rx, cx) = form(cx, Library::memory());
    let apply = |update, cx: &mut VisualTestContext| {
        cx.update(|w, cx| view.update(cx, |ui, cx| ui.apply(update, w, cx)));
        cx.run_until_parked();
    };
    apply(Update::Form(None), cx);
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.open_new_host(w, cx);
            ui.host
                .update(cx, |v, cx| v.set_value("first.invalid", w, cx));
            ui.user.update(cx, |v, cx| v.set_value("fixture", w, cx));
            ui.book
                .secret_input(w, cx)
                .update(cx, |s, cx| s.set_value("discard on cancel", w, cx));
        })
    });
    cx.run_until_parked();
    let click = |name: &'static str, cx: &mut VisualTestContext| {
        let pos = cx.debug_bounds(name).unwrap().center();
        cx.simulate_click(pos, Default::default());
        cx.run_until_parked();
    };
    click("connect-0", cx);
    let Ok(Request::Connect(conn)) = rx.try_recv() else {
        panic!("missing connect")
    };
    let id = conn.profile.unwrap();
    assert!(conn.target.pin.is_empty());
    let mut observed = conn.target;
    observed.pin = format!("SHA256:{}", "A".repeat(43));
    apply(
        Update::HostKey {
            target: observed.clone(),
            jump: false,
        },
        cx,
    );
    cx.simulate_keystrokes("enter");
    assert!(rx.try_recv().is_err());
    click("cancel-key", cx);
    assert!(matches!(rx.try_recv(), Ok(Request::Cancel)));
    apply(Update::Form(None), cx);
    cx.update(|_, cx| {
        assert!(
            view.read(cx).book.library().unwrap().hosts().unwrap()[0]
                .target
                .pin
                .is_empty()
        )
    });
    click("connect-0", cx);
    assert!(matches!(rx.try_recv(),Ok(Request::Connect(c)) if c.target.pin.is_empty()));
    apply(
        Update::HostKey {
            target: observed.clone(),
            jump: false,
        },
        cx,
    );
    click("trust-key", cx);
    assert!(matches!(rx.try_recv(),Ok(Request::TrustHost{target,jump:false}) if target==observed));
    apply(Update::Password, cx);
    assert!(rx.try_recv().is_err());
    cx.simulate_keystrokes("a b");
    cx.run_until_parked();
    cx.update(|w, cx| {
        use gpui::Focusable;
        let Page::Password(input) = &view.read(cx).page else {
            panic!("missing prompt")
        };
        assert!(input.read(cx).focus_handle(cx).is_focused(w), "lost focus");
        assert_eq!(input.read(cx).value().as_ref(), "ab");
    });
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let ui = view.read(cx);
        assert_eq!(ui.error, None);
        assert!(matches!(ui.page, Page::Waiting(_)), "Enter not submitted");
    });
    assert!(matches!(rx.try_recv(),Ok(Request::Authenticate(Credential::Password(s))) if s=="ab"));
    assert!(rx.try_recv().is_err());
    apply(Update::Form(None), cx);
    cx.update(|w, cx| view.update(cx, |ui, cx| ui.connect_saved_host(id, w, cx)));
    assert!(matches!(rx.try_recv(),Ok(Request::Connect(c)) if c.target==observed));
}

#[gpui::test]
fn form_password_is_sent_once_only_after_trust(cx: &mut TestAppContext) {
    let (view, mut rx, cx) = form(cx, Library::memory());
    let apply = |update, cx: &mut VisualTestContext| {
        cx.update(|w, cx| view.update(cx, |ui, cx| ui.apply(update, w, cx)));
        cx.run_until_parked();
    };
    apply(Update::Form(None), cx);
    cx.update(|w, cx| view.update(cx, |ui, cx| ui.open_new_host(w, cx)));
    cx.run_until_parked();
    cx.simulate_keystrokes("a tab tab b tab c d");
    cx.run_until_parked();
    let remember = cx.debug_bounds("remember").unwrap();
    cx.simulate_click(remember.center(), Default::default());
    cx.run_until_parked();
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            assert!(ui.book.remember);
            let input = ui.book.secret.as_ref().unwrap();
            assert_eq!(input.read(cx).value().as_ref(), "cd");
            input.update(cx, |s, cx| s.focus(w, cx));
        })
    });
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let Ok(Request::Connect(c)) = rx.try_recv() else {
        panic!("Enter did not connect")
    };
    assert_eq!((&*c.target.host, &*c.target.user), ("a", "b"));
    let mut target = c.target;
    target.pin = format!("SHA256:{}", "A".repeat(43));
    apply(
        Update::HostKey {
            target,
            jump: false,
        },
        cx,
    );
    assert!(rx.try_recv().is_err());
    let trust = cx.debug_bounds("trust-key").unwrap();
    cx.simulate_click(trust.center(), Default::default());
    cx.run_until_parked();
    assert!(matches!(
        rx.try_recv(),
        Ok(Request::TrustHost { jump: false, .. })
    ));
    assert!(rx.try_recv().is_err());
    apply(Update::Password, cx);
    assert!(matches!(rx.try_recv(),Ok(Request::Authenticate(Credential::Password(s))) if s=="cd"));
    assert!(rx.try_recv().is_err());
    cx.update(|_, cx| {
        let ui = view.read(cx);
        assert!(matches!(ui.page, Page::Waiting(_)));
        assert!(ui.book.secret.is_none() && ui.book.pending.is_some());
        assert!(!ui.book.library().unwrap().hosts().unwrap()[0].remembered);
    });
    apply(Update::Form(Some(protocol::Failure::Pty)), cx);
    cx.update(|_, cx| {
        let ui = view.read(cx);
        assert!(ui.error.unwrap().contains("PTY"));
        assert!(ui.book.secret.as_ref().unwrap().read(cx).value().is_empty());
        assert!(!ui.book.remember && ui.book.pending.is_none());
    });
}

#[gpui::test]
fn auth_menu_keeps_dialog_in_place_and_separates_key_from_password(cx: &mut TestAppContext) {
    let db = Library::memory();
    let id = db
        .create_identity("test", "fixture", r"C:\test.key")
        .unwrap();
    let (view, mut rx, cx) = form(cx, db);
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.open_quick_prefill(
                super::ssh_config::parse_quick_ssh("u@temp.invalid").unwrap(),
                w,
                cx,
            );
            ui.pin.update(cx, |s, cx| {
                s.set_value(format!("SHA256:{}", "A".repeat(43)), w, cx)
            });
        })
    });
    cx.run_until_parked();
    let dialog = cx.debug_bounds("host-dialog").unwrap();
    let menu = cx.debug_bounds("auth-method").unwrap().center();
    cx.simulate_keystrokes("tab a");
    cx.run_until_parked();
    cx.simulate_click(menu, Default::default());
    cx.run_until_parked();
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let ui = view.read(cx);
        assert!(ui.drawer.is_some() && matches!(ui.page, Page::Form));
        assert_eq!(
            ui.book.secret.as_ref().unwrap().read(cx).value().as_ref(),
            "a"
        );
    });
    cx.simulate_click(menu, Default::default());
    cx.run_until_parked();
    cx.simulate_keystrokes("down down enter");
    cx.run_until_parked();
    assert_eq!(cx.debug_bounds("host-dialog"), Some(dialog));
    cx.update(|w,cx| view.update(cx, |ui,cx| {
        assert_eq!(ui.connection(ui.target(cx)).identity,Some(id));
        assert_eq!(ui.book.secret_label(),"私钥口令");
        let field = ui.book.secret.as_ref().unwrap();
        assert!(field.read(cx).value().is_empty());
        field.update(cx, |s,cx| s.set_value("test phrase",w,cx));
        ui.connect(cx);
        assert!(matches!(rx.try_recv(),Ok(Request::Connect(c)) if c.target.user=="fixture"));
        ui.apply(Update::Password,w,cx);
        assert!(matches!(rx.try_recv(),Ok(Request::Authenticate(Credential::EncryptedKey{passphrase,..})) if passphrase=="test phrase"));
        assert!(rx.try_recv().is_err());
    }));
}

#[gpui::test]
fn jump_challenge_never_uses_the_target_password(cx: &mut TestAppContext) {
    let (view, mut rx, cx) = form(cx, Library::memory());
    cx.update(|w, cx| view.update(cx, |ui, cx| {
        let pin = format!("SHA256:{}", "A".repeat(43));
        ui.open_new_host(w, cx);
        ui.host.update(cx, |f,cx| f.set_value("jump.invalid",w,cx));
        ui.user.update(cx, |f,cx| f.set_value("relay",w,cx));
        ui.pin.update(cx, |f,cx| f.set_value(pin.clone(),w,cx));
        ui.save_host(false,cx).unwrap();
        let jump = ui.book.hosts_slice()[0].clone();
        ui.open_quick_prefill(super::ssh_config::parse_quick_ssh("fixture@target.invalid").unwrap(),w,cx);
        ui.pin.update(cx, |f,cx| f.set_value(pin,w,cx));
        ui.book.jump_host = Some(jump.id);
        ui.book.secret_input(w,cx).update(cx, |s,cx| s.set_value("destination",w,cx));
        ui.connect(cx);
        assert!(matches!(rx.try_recv(), Ok(Request::Connect(c)) if c.jump.as_ref()==Some(&jump.target)));
        ui.apply(Update::JumpPassword(jump.target),w,cx);
        assert!(rx.try_recv().is_err());
        let Page::JumpPassword(_, field) = &ui.page else { panic!("no jump prompt") };
        assert!(field.read(cx).value().is_empty());
        field.update(cx, |s,cx| s.set_value("relay",w,cx));
        ui.authenticate_jump(false,cx).unwrap();
        assert!(matches!(rx.try_recv(),Ok(Request::Authenticate(Credential::Password(v))) if v=="relay"));
        ui.apply(Update::Password,w,cx);
        assert!(matches!(rx.try_recv(),Ok(Request::Authenticate(Credential::Password(v))) if v=="destination"));
        assert!(rx.try_recv().is_err());
        ui.apply(Update::Form(None), w, cx);
        let jump = ui.book.hosts_slice()[0].clone();
        let sealed = super::vault::seal(&jump, "saved-relay").unwrap();
        ui.book.library().unwrap().store_secret(&jump, Some(&sealed)).unwrap();
        ui.book.refresh().unwrap();
        ui.open_quick_prefill(super::ssh_config::parse_quick_ssh("fixture@target.invalid").unwrap(),w,cx);
        ui.book.jump_host = Some(jump.id);
        ui.connect(cx);
        assert!(matches!(rx.try_recv(), Ok(Request::Connect(c)) if c.jump.as_ref()==Some(&jump.target)));
        ui.apply(Update::JumpPassword(jump.target.clone()),w,cx);
        assert!(matches!(rx.try_recv(),Ok(Request::Authenticate(Credential::Password(v))) if v=="saved-relay"));
        ui.apply(Update::JumpPassword(jump.target),w,cx);
        assert!(rx.try_recv().is_err());
    }));
}

#[gpui::test]
fn quick_trust_expires_on_return_without_saving_a_profile(cx: &mut TestAppContext) {
    let (view, mut rx, cx) = form(cx, Library::memory());
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.open_quick_prefill(
                super::ssh_config::parse_quick_ssh("fixture@temp.invalid").unwrap(),
                w,
                cx,
            );
            ui.start_connect(cx);
            let Ok(Request::Connect(connection)) = rx.try_recv() else {
                panic!("expected quick connection")
            };
            let mut target = connection.target;
            target.pin = format!("SHA256:{}", "C".repeat(43));
            ui.apply(
                Update::HostKey {
                    target,
                    jump: false,
                },
                w,
                cx,
            );
        })
    });
    cx.run_until_parked();
    let button = cx.debug_bounds("trust-key").unwrap();
    cx.simulate_click(button.center(), Default::default());
    cx.run_until_parked();
    assert!(matches!(
        rx.try_recv(),
        Ok(Request::TrustHost { jump: false, .. })
    ));
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            assert!(ui.target(cx).validate().is_ok());
            ui.apply(Update::Form(None), w, cx);
            assert!(ui.target(cx).pin.is_empty());
            assert!(ui.book.library().unwrap().hosts().unwrap().is_empty());
        })
    });
}

#[gpui::test]
fn quick_connect_needs_explicit_save_and_selection_restores_target(cx: &mut TestAppContext) {
    let (view, mut rx, cx) = form(cx, Library::memory());
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.apply(Update::Form(None), w, cx);
            ui.host
                .update(cx, |s, cx| s.set_value("demo.invalid", w, cx));
            ui.user.update(cx, |s, cx| s.set_value("fixture", w, cx));
            ui.pin.update(cx, |s, cx| {
                s.set_value(format!("SHA256:{}", "A".repeat(43)), w, cx)
            });
            ui.logged_in(cx);
            assert!(ui.book.quick);
            assert!(ui.book.library().unwrap().hosts().unwrap().is_empty());
            ui.save_host(true, cx).unwrap();
            let list = ui.book.library().unwrap().hosts().unwrap();
            assert_eq!(list.len(), 1);
            assert!(list[0].favorite && list[0].recent > 0);
            ui.select_host(0, w, cx);
            assert!(ui.target(cx).host.is_empty());
            ui.select_host(list[0].id, w, cx);
            assert!(ui.target(cx) == list[0].target);
        })
    });
    cx.run_until_parked();
    assert!(rx.try_recv().is_err());
}

#[gpui::test]
fn reopened_library_reuses_only_the_requested_profile_after_verification(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("profiles.sqlite3");
    let db = Library::open(&path).unwrap();
    let key_path = dir
        .path()
        .join("fixture.key")
        .to_string_lossy()
        .into_owned();
    for i in 1..=2 {
        let id = db
            .create_identity(
                &format!("测试{i}"),
                "fixture",
                if i == 1 { "" } else { &key_path },
            )
            .unwrap();
        let mut h = Host {
            id: 0,
            name: format!("测试{i}"),
            target: protocol::Target {
                host: format!("node-{i}.invalid"),
                port: 22,
                user: "fixture".into(),
                pin: format!("SHA256:{}", "A".repeat(43)),
            },
            identity: Some(id),
            remembered: false,
            recent: 0,
            favorite: false,
            group: String::new(),
            tags: String::new(),
            jump_host: None,
        };
        h.id = db.save(&h, false).unwrap();
        db.store_secret(&h, Some(&super::vault::seal(&h, "test-value").unwrap()))
            .unwrap();
    }
    drop(db);
    let (view, mut rx, cx) = form(cx, Library::open(&path).unwrap());
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            for id in 1..=2 {
                ui.apply(Update::Form(None), w, cx);
                ui.select_host(id, w, cx);
                assert!(ui.authenticate(true, cx).is_err());
                assert!(rx.try_recv().is_err());
                ui.apply(Update::Password, w, cx);
                assert!(rx.try_recv().is_err());
                ui.apply(Update::Form(None),w,cx);
                ui.connect_saved_host(id,w,cx);
                assert!(matches!(rx.try_recv(),Ok(Request::Connect(c)) if c.profile==Some(id)));
                assert!(rx.try_recv().is_err());
                ui.apply(Update::Password,w,cx);
                assert!(matches!(ui.page,Page::Waiting(_)));
                match rx.try_recv().unwrap() {
                    Request::Authenticate(Credential::Password(value)) => {
                        assert!(id == 1 && value == "test-value")
                    }
                    Request::Authenticate(Credential::EncryptedKey { path, passphrase }) => {
                        assert!(id == 2 && path == key_path && passphrase == "test-value")
                    }
                    _ => panic!("wrong request"),
                }
                ui.apply(Update::Password,w,cx);
                assert!(rx.try_recv().is_err());
            }
            ui.apply(Update::Form(None), w, cx);
            ui.open_edit_host(1,w,cx);
            ui.book.secret_input(w,cx).update(cx,|s,cx|s.set_value("override",w,cx));
            ui.connect(cx);
            assert!(matches!(rx.try_recv(),Ok(Request::Connect(_))));
            ui.apply(Update::Password,w,cx);
            assert!(matches!(rx.try_recv(),Ok(Request::Authenticate(Credential::Password(p))) if p=="override"));
            ui.apply(Update::Form(Some(protocol::Failure::Rejected)),w,cx);
            assert!(rx.try_recv().is_err());
            ui.apply(Update::Form(None),w,cx);
            let h = ui.book.library().unwrap().hosts().unwrap().remove(0);
            ui.book
                .library()
                .unwrap()
                .store_secret(&h, Some(b"damaged"))
                .unwrap();
            ui.connect_saved_host(h.id,w,cx);
            assert!(matches!(rx.try_recv(),Ok(Request::Connect(_))));
            ui.apply(Update::Password, w, cx);
            assert!(matches!(ui.page,Page::Password(_)) && ui.error.is_some());
            assert!(ui.authenticate(true, cx).is_err());
            assert!(rx.try_recv().is_err());
            assert_eq!(ui.book.library().unwrap().hosts().unwrap().len(), 2);
        })
    });
    cx.run_until_parked();
}

#[gpui::test]
fn only_successful_explicit_remember_writes_credentials(cx: &mut TestAppContext) {
    let (view, mut rx, cx) = form(cx, Library::memory());
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.apply(Update::Form(None), w, cx);
            ui.host
                .update(cx, |f, cx| f.set_value("example.invalid", w, cx));
            ui.user.update(cx, |f, cx| f.set_value("fixture", w, cx));
            ui.pin.update(cx, |f, cx| {
                f.set_value(format!("SHA256:{}", "A".repeat(43)), w, cx)
            });
            ui.save_host(false, cx).unwrap();
            for success in [false, true] {
                ui.apply(Update::Password, w, cx);
                assert!(!ui.book.remember);
                ui.book.remember = true;
                let Page::Password(f) = &ui.page else {
                    panic!()
                };
                f.update(cx, |s, cx| s.set_value("transient", w, cx));
                ui.authenticate(false, cx).unwrap();
                assert!(matches!(rx.try_recv(), Ok(Request::Authenticate(_))));
                assert!(!ui.book.library().unwrap().hosts().unwrap()[0].remembered);
                if success {
                    ui.logged_in(cx);
                } else {
                    ui.apply(Update::Form(Some(protocol::Failure::Rejected)), w, cx);
                }
                assert_eq!(
                    ui.book.library().unwrap().hosts().unwrap()[0].remembered,
                    success
                );
            }
        })
    });
}

fn demo_frame(id: u64) -> Update {
    Update::Frame(
        id,
        Screen {
            size: Size::INITIAL,
            lines: vec![format!("tab-{id}")],
            spans: vec![],
            cursor: Some((0, 0)),
            demo: true,
            offset: 0,
            history: 0,
            found: None,
        },
    )
}

#[gpui::test]
fn close_dialog_keeps_terminal_visible_and_blocks_input_until_escape(cx: &mut TestAppContext) {
    let (view, mut rx, cx) = form(cx, Library::memory());
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.apply(
                Update::Layout(
                    vec![protocol::Tab {
                        id: 7,
                        connection: None,
                        online: true,
                        local: true,
                        log_file: None,
                    }],
                    Some(7),
                ),
                w,
                cx,
            );
            ui.apply(demo_frame(7), w, cx);
        })
    });
    cx.run_until_parked();
    assert!(matches!(rx.try_recv(), Ok(Request::Key(7, Key::Resize(_)))));
    let viewport = cx.debug_bounds("terminal-viewport").unwrap();
    cx.update(|_, cx| {
        view.update(cx, |ui, cx| {
            ui.closing = Some(super::tabs::Close::Tab(7));
            cx.notify();
        })
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("end-session").is_some());
    assert_eq!(cx.debug_bounds("terminal-viewport"), Some(viewport));
    cx.simulate_keystrokes("a enter escape");
    cx.run_until_parked();
    assert!(rx.try_recv().is_err());
    cx.update(|_, cx| assert!(view.read(cx).closing.is_none()));
    cx.simulate_keystrokes("b");
    assert!(matches!(rx.try_recv(), Ok(Request::Key(7, Key::Text(s))) if s=="b"));
}

#[gpui::test]
fn tab_switch_requires_fresh_frame_and_disconnect_is_local(cx: &mut TestAppContext) {
    let (view, mut rx, cx) = form(cx, Library::memory());
    let layout = |active| {
        Update::Layout(
            (1..=30)
                .map(|id| protocol::Tab {
                    id,
                    connection: None,
                    online: true,
                    local: false,
                    log_file: None,
                })
                .collect(),
            Some(active),
        )
    };
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.apply(layout(1), w, cx);
            ui.apply(demo_frame(1), w, cx);
            ui.replace_and_mark_text_in_range(None, "abc", None, w, cx);
            ui.switch(30, cx);
            assert!(rx.try_recv().is_err());
            ui.unmark_text(w, cx);
            ui.switch(30, cx);
            assert!(matches!(rx.try_recv(), Ok(Request::Select(30))));
            ui.apply(demo_frame(1), w, cx);
            ui.replace_text_in_range(None, "stale", w, cx);
            ui.apply(layout(30), w, cx);
            ui.replace_text_in_range(None, "not-ready", w, cx);
            assert!(rx.try_recv().is_err());
            ui.apply(demo_frame(30), w, cx);
            ui.apply(demo_frame(1), w, cx);
            assert!(matches!(&ui.page, Page::Terminal(f) if f.lines[0]=="tab-30"));
            assert!(ui.tab_offset > 0);
            ui.apply(Update::Disconnected(1), w, cx);
            ui.replace_text_in_range(None, "target", w, cx);
            assert!(matches!(rx.try_recv(),Ok(Request::Key(30,Key::Text(s))) if s=="target"));
            assert!(!ui.request_exit(cx));
            ui.replace_text_in_range(None, "blocked", w, cx);
            assert!(rx.try_recv().is_err());
            ui.closing = None;
            ui.replace_text_in_range(None, "resume", w, cx);
            assert!(matches!(rx.try_recv(),Ok(Request::Key(30,Key::Text(s))) if s=="resume"));
            ui.apply(Update::Disconnected(30), w, cx);
            ui.replace_text_in_range(None, "offline", w, cx);
            assert!(rx.try_recv().is_err());
            assert!(matches!(&ui.page,Page::Terminal(f) if f.lines[0]=="tab-30"));
        })
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("a enter ctrl-c");
    assert!(rx.try_recv().is_err());
}

#[gpui::test]
fn clipboard_never_sends_unconfirmed_or_retargeted_input(cx: &mut TestAppContext) {
    use gpui::{ClipboardItem, MouseButton, point, px};
    use protocol::{Span, Style};
    let (view, mut rx, cx) = form(cx, Library::memory());
    let layout = |id| {
        Update::Layout(
            (1..=2)
                .map(|id| protocol::Tab {
                    id,
                    connection: None,
                    online: true,
                    local: false,
                    log_file: None,
                })
                .collect(),
            Some(id),
        )
    };
    let span = |col, cells, start, end| Span {
        col,
        cells,
        start,
        end,
        style: Style {
            fg: 0xffffff,
            bg: protocol::BACKGROUND,
            bold: false,
            underline: false,
        },
    };
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.apply(layout(1), w, cx);
            ui.apply(
                Update::Frame(
                    1,
                    Screen {
                        size: Size::INITIAL,
                        cursor: None,
                        demo: true,
                        offset: 0,
                        history: 0,
                        found: None,
                        lines: vec!["ab中e\u{301}Z".into(), "next".into()],
                        spans: vec![
                            vec![
                                span(0, 2, 0, 2),
                                span(2, 2, 2, 5),
                                span(4, 1, 5, 8),
                                span(5, 1, 8, 9),
                            ],
                            vec![span(0, 4, 0, 4)],
                        ],
                    },
                ),
                w,
                cx,
            );
        })
    });
    cx.run_until_parked();
    assert!(matches!(rx.try_recv(), Ok(Request::Key(1, Key::Resize(_)))));
    let origin = cx.update(|_, cx| view.read(cx).grid_origin);
    let from = origin + point(px(11.), px(24.));
    let to = origin + point(px(29.), px(3.));
    cx.simulate_mouse_down(from, MouseButton::Left, Default::default());
    cx.simulate_mouse_move(to, MouseButton::Left, Default::default());
    cx.simulate_mouse_up(to, MouseButton::Left, Default::default());
    cx.run_until_parked();
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            assert!(ui.selection.is_some());
            ui.apply(demo_frame(1), w, cx);
        })
    });
    cx.simulate_keystrokes("ctrl-shift-c");
    assert_eq!(
        cx.read_from_clipboard().unwrap().text().unwrap(),
        "中e\u{301}Z\r\nne"
    );
    assert!(rx.try_recv().is_err());
    cx.simulate_keystrokes("ctrl-v");
    cx.update(|_, cx| assert!(view.read(cx).paste.is_some()));
    cx.simulate_keystrokes("enter escape");
    cx.update(|_, cx| assert!(view.read(cx).paste.is_none()));
    assert!(rx.try_recv().is_err());
    cx.write_to_clipboard(ClipboardItem::new_string("plain 中文".into()));
    cx.simulate_keystrokes("ctrl-shift-v");
    assert!(matches!(rx.try_recv(),Ok(Request::Key(1,Key::Text(s))) if s=="plain 中文"));
    for bad in ["bad\x1b[1m".to_owned(), "x".repeat(16_385)] {
        cx.write_to_clipboard(ClipboardItem::new_string(bad));
        cx.simulate_keystrokes("ctrl-v");
        assert!(rx.try_recv().is_err());
    }
    cx.write_to_clipboard(ClipboardItem::new_string("x\r\ny\n".into()));
    cx.simulate_keystrokes("ctrl-v");
    cx.write_to_clipboard(ClipboardItem::new_string("changed".into()));
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.finish_paste(true, w, cx);
            assert!(matches!(rx.try_recv(),Ok(Request::Key(1,Key::Text(s))) if s=="x\ry\r"));
            ui.paste_text("never\n".into(), cx);
            ui.apply(layout(2), w, cx);
            ui.apply(demo_frame(2), w, cx);
            ui.finish_paste(true, w, cx);
            ui.paste_text("also-never\r".into(), cx);
            ui.apply(Update::Disconnected(2), w, cx);
            ui.finish_paste(true, w, cx);
            assert!(rx.try_recv().is_err());
        })
    });
}

#[gpui::test]
fn history_scroll_search_and_zoom_never_type_the_query(cx: &mut TestAppContext) {
    use gpui::{ScrollDelta, ScrollWheelEvent, point, px};
    use protocol::View;
    let (view, mut rx, cx) = form(cx, Library::memory());
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.apply(
                Update::Layout(
                    vec![protocol::Tab {
                        id: 1,
                        connection: None,
                        online: true,
                        local: false,
                        log_file: None,
                    }],
                    Some(1),
                ),
                w,
                cx,
            );
            ui.apply(demo_frame(1), w, cx);
        })
    });
    cx.run_until_parked();
    let Request::Key(1, Key::Resize(initial)) = rx.try_recv().unwrap() else {
        panic!()
    };
    let origin = cx.update(|_, cx| view.read(cx).grid_origin);
    cx.simulate_event(ScrollWheelEvent {
        position: origin + point(px(5.), px(5.)),
        delta: ScrollDelta::Lines(point(0., 3.)),
        ..Default::default()
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Request::View(1, View::Scroll(3)))
    ));
    cx.simulate_keystrokes("ctrl-shift-f t a b enter");
    assert!(
        matches!(rx.try_recv(),Ok(Request::View(1,View::Find{text,older:true})) if text=="tab")
    );
    assert!(rx.try_recv().is_err());
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.zoom(4., w, cx);
            assert_eq!(ui.font_size, 20.);
            ui.viewport(View::Clear, cx);
        })
    });
    cx.run_until_parked();
    assert!(matches!(rx.try_recv(), Ok(Request::View(1, View::Clear))));
    assert!(
        matches!(rx.try_recv(),Ok(Request::Key(1,Key::Resize(after))) if after.rows<initial.rows && after.cols<initial.cols)
    );
    assert!(rx.try_recv().is_err());
}

#[gpui::test]
fn sftp_rejects_stale_folders_and_paths_do_not_enter_the_shell(cx: &mut TestAppContext) {
    use protocol::{
        Connection, Tab, Target,
        files::{Folder, Side},
    };
    let (view, mut rx, cx) = form(cx, Library::memory());
    let target = Target {
        host: format!("node-{}.invalid", 1),
        port: 22,
        user: "fixture".into(),
        pin: format!("SHA256:{}", "A".repeat(43)),
    };
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            let tab = Tab {
                id: 1,
                online: true,
                local: false,
                log_file: None,
                connection: Some(Connection {
                    target,
                    identity: None,
                    profile: None,
                    jump: None,
                }),
            };
            ui.apply(Update::Layout(vec![tab], Some(1)), w, cx);
            let mut frame = demo_frame(1);
            if let Update::Frame(_, f) = &mut frame {
                f.demo = false
            }
            ui.apply(frame, w, cx);
            assert!(ui.files_visible());
            let Request::Browse(1, req) = rx.try_recv().unwrap() else {
                panic!()
            };
            assert!(req.side == Side::Remote && req.path == ".");
            for (id, ticket) in [(2, req.ticket), (1, req.ticket + 1)] {
                ui.apply(
                    Update::Folder(
                        id,
                        ticket,
                        Side::Remote,
                        Ok(Folder {
                            path: "/wrong".into(),
                            entries: vec![],
                        }),
                    ),
                    w,
                    cx,
                );
                ui.browse(Side::Remote, None, false, cx);
                assert!(rx.try_recv().is_err());
            }
            ui.apply(
                Update::Folder(
                    1,
                    req.ticket,
                    Side::Remote,
                    Ok(Folder {
                        path: "/right".into(),
                        entries: vec![],
                    }),
                ),
                w,
                cx,
            );
            ui.browse(Side::Remote, None, false, cx);
            assert!(matches!(rx.try_recv(),Ok(Request::Browse(1,req)) if req.path=="/right"));
            assert!(rx.try_recv().is_err());
        })
    });
    cx.run_until_parked();
    assert!(matches!(rx.try_recv(), Ok(Request::Key(1, Key::Resize(_)))));
    assert!(rx.try_recv().is_err());
}

fn ssh_fixture() -> protocol::Tab {
    protocol::Tab {
        id: 1,
        local: false,
        online: true,
        log_file: None,
        connection: Some(protocol::Connection {
            target: protocol::Target {
                host: "node.invalid".into(),
                user: "root".into(),
                port: 22,
                pin: format!("SHA256:{}", "A".repeat(43)),
            },
            profile: None,
            identity: None,
            jump: None,
        }),
    }
}

#[gpui::test]
fn ssh_workspace_keeps_shell_and_remote_files_together(cx: &mut TestAppContext) {
    use gpui::{px, size};
    use protocol::files::{Folder, Side};
    let (view, mut rx, cx) = form(cx, Library::memory());
    let apply = |event, cx: &mut VisualTestContext| {
        cx.update(|w, cx| view.update(cx, |ui, cx| ui.apply(event, w, cx)));
        cx.run_until_parked();
    };
    let click = |name: &'static str, cx: &mut VisualTestContext| {
        let pos = cx.debug_bounds(name).unwrap().center();
        cx.simulate_click(pos, Default::default());
        cx.run_until_parked();
    };
    let frame = |path: &str| {
        let mut update = demo_frame(1);
        if let Update::Frame(_, screen) = &mut update {
            screen.demo = false;
            screen.lines[0] = format!("root@pve2:{path}# ");
            screen.cursor = Some((screen.lines[0].len() as u16, 0));
        }
        update
    };
    let tab = ssh_fixture();
    cx.simulate_resize(size(px(1200.), px(760.)));
    apply(Update::Layout(vec![tab], Some(1)), cx);
    apply(frame("~"), cx);
    let Ok(Request::Browse(1, b)) = rx.try_recv() else {
        panic!("expected SFTP")
    };
    assert!(b.side == Side::Remote && b.path == ".");
    assert!(matches!(rx.try_recv(), Ok(Request::Key(1, Key::Resize(_)))));
    apply(
        Update::Folder(
            1,
            b.ticket,
            b.side,
            Ok(Folder {
                path: "/root".into(),
                entries: vec![],
            }),
        ),
        cx,
    );
    assert!(cx.debug_bounds("path-0").is_none());
    let sidebar = cx.debug_bounds("remote-sidebar").unwrap();
    let viewport = cx.debug_bounds("terminal-viewport").unwrap();
    assert!(
        sidebar.right() <= viewport.left()
            && sidebar.size.width >= px(460.)
            && viewport.size.width > px(670.)
    );
    cx.simulate_keystrokes("a");
    assert!(matches!(rx.try_recv(),Ok(Request::Key(1,Key::Text(s))) if s=="a"));
    apply(frame("/opt"), cx);
    let Ok(Request::Browse(1, b)) = rx.try_recv() else {
        panic!("expected prompt sync")
    };
    assert!(b.side == Side::Remote && b.path == "/opt");
    apply(
        Update::Folder(
            1,
            b.ticket,
            b.side,
            Ok(Folder {
                path: "/opt".into(),
                entries: vec![],
            }),
        ),
        cx,
    );
    click("remote-root", cx);
    let Ok(Request::Browse(1, b)) = rx.try_recv() else {
        panic!("expected root")
    };
    assert_eq!(b.path, "/");
    apply(
        Update::Folder(
            1,
            b.ticket,
            b.side,
            Ok(Folder {
                path: "/".into(),
                entries: vec![],
            }),
        ),
        cx,
    );
    apply(frame("/opt"), cx);
    assert!(
        rx.try_recv().is_err(),
        "same prompt must not undo manual navigation"
    );
    click("path-1", cx);
    cx.simulate_keystrokes("ctrl-a / e t c enter");
    cx.run_until_parked();
    let Ok(Request::Browse(1, b)) = rx.try_recv() else {
        panic!("expected path enter")
    };
    assert_eq!(b.path, "/etc");
    assert!(rx.try_recv().is_err());
    apply(
        Update::Folder(
            1,
            b.ticket,
            b.side,
            Ok(Folder {
                path: "/etc".into(),
                entries: vec![],
            }),
        ),
        cx,
    );
    click("path-1", cx);
    cx.simulate_keystrokes("ctrl-a / t m p");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    cx.simulate_keystrokes("x");
    assert!(matches!(rx.try_recv(),Ok(Request::Key(1,Key::Text(s))) if s=="x"));
    click("session-more", cx);
    assert_eq!(cx.debug_bounds("terminal-viewport"), Some(viewport));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    click("file-transfer", cx);
    assert!(matches!(rx.try_recv(),Ok(Request::Browse(1,b)) if b.side==Side::Local));
    assert!(cx.debug_bounds("path-1").unwrap().right() < cx.debug_bounds("path-0").unwrap().left());
    click("return-terminal", cx);
    cx.simulate_keystrokes("b");
    assert!(matches!(rx.try_recv(),Ok(Request::Key(1,Key::Text(s))) if s=="b"));
    click("sftp-1", cx);
    assert!(cx.debug_bounds("terminal-viewport").unwrap().size.width > viewport.size.width);
    assert!(matches!(rx.try_recv(), Ok(Request::Key(1, Key::Resize(_)))));
    apply(frame("/var"), cx);
    assert!(rx.try_recv().is_err());
    click("sftp-1", cx);
    assert!(
        matches!(rx.try_recv(),Ok(Request::Browse(1,b)) if b.side==Side::Remote && b.path=="/var")
    );
}

#[gpui::test]
fn transfer_needs_two_open_folders_and_a_fresh_confirmation(cx: &mut TestAppContext) {
    use protocol::{Connection, Tab, Target, files::*};
    let (view, mut rx, cx) = form(cx, Library::memory());
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            let target = Target {
                host: format!("peer-{}.invalid", 1),
                user: "fixture".into(),
                port: 22,
                pin: format!("SHA256:{}", "A".repeat(43)),
            };
            let tab = Tab {
                id: 1,
                online: true,
                local: false,
                log_file: None,
                connection: Some(Connection {
                    target: target.clone(),
                    identity: None,
                    profile: None,
                    jump: None,
                }),
            };
            ui.apply(Update::Layout(vec![tab], Some(1)), w, cx);
            ui.apply(demo_frame(1), w, cx);
            ui.toggle_files(w, cx);
            ui.browse(Side::Local, Some("local".into()), false, cx);
            ui.propose(Side::Local, vec!["测试 1".to_owned()].into(), cx);
            assert!(ui.proposed.is_none());
            for path in ["/data", "local"] {
                let Request::Browse(1, b) = rx.try_recv().unwrap() else {
                    panic!()
                };
                ui.apply(
                    Update::Folder(
                        1,
                        b.ticket,
                        b.side,
                        Ok(Folder {
                            path: path.into(),
                            entries: vec![Entry {
                                modified: Some(1760000000),
                                uid: Some(1000),
                                gid: Some(1000),
                                mode: Some(0o644),
                                name: "测试 1".into(),
                                dir: false,
                                size: 0,
                            }],
                        }),
                    ),
                    w,
                    cx,
                );
            }
            ui.toggle_files(w, cx);
            assert!(!ui.files_visible());
            ui.toggle_files(w, cx);
            assert!(ui.files_visible());
            ui.propose(Side::Local, vec!["测试 1".to_owned()].into(), cx);
            assert!(rx.try_recv().is_err());
            assert_eq!(
                ui.proposed.as_ref().unwrap().1[0].options.conflict,
                Conflict::Replace
            );
            ui.submit_transfer(cx);
            let Request::Transfer(1, plan, false) = rx.try_recv().unwrap() else {
                panic!()
            };
            assert!(plan.name == "测试 1" && plan.local == "local" && plan.remote == "/data");
            let task = Transfer {
                resumable: false,
                skipped: 0,
                id: 6,
                session: 1,
                target,
                plan,
                total: 0,
                bytes: 0,
                speed: 0,
                state: State::Failed(Problem::Exists),
            };
            let mut folder = task.clone();
            folder.id = 7;
            folder.plan.dir = true;
            folder.plan.name = "assets".into();
            folder.plan.options = TransferOptions::default();
            folder.state = State::Failed(Problem::FolderExists);
            ui.apply(Update::Transfers(vec![task.clone(), folder.clone()]), w, cx);
            ui.retry(7, cx);
            let (_, plans, overwrite) = ui.proposed.as_ref().unwrap();
            assert!(*overwrite && plans[0].options.merge);
            assert_eq!(plans[0].options.conflict, Conflict::Replace);
            assert!(rx.try_recv().is_err());
            ui.submit_transfer(cx);
            assert!(matches!(rx.try_recv(), Ok(Request::Transfer(1, p, true))
                if p.options.merge && p.options.conflict == Conflict::Replace));
            let mut completed = folder.clone();
            completed.id = 8;
            completed.state = State::Done;
            // A later retry supersedes the old conflict, not another file in the same folder.
            ui.jobs.push(completed);
            assert_eq!(
                ui.visible_jobs()
                    .iter()
                    .filter(|j| super::transfers::is_conflict(j))
                    .count(),
                1
            );
            ui.retry(6, cx);
            assert!(matches!(ui.proposed, Some((1, _, true))));
            assert!(rx.try_recv().is_err());
            ui.apply(Update::Disconnected(1), w, cx);
            ui.submit_transfer(cx);
            assert!(rx.try_recv().is_err());
            assert!(ui.proposed.is_none());
        })
    });
    cx.run_until_parked();
    assert!(rx.try_recv().is_err());
}

#[gpui::test]
fn recovery_stops_login_and_report_contains_only_categories(cx: &mut TestAppContext) {
    let (view, mut rx, cx) = form(cx, Library::memory());
    cx.update(|w,cx|view.update(cx, |ui,cx| {
        ui.host.update(cx, |f,cx| f.set_value("private.invalid",w,cx));
        ui.user.update(cx, |f,cx| f.set_value("sensitive",w,cx));
        ui.pin.update(cx,|f,cx| f.set_value(format!("SHA256:{}", "A".repeat(43)),w,cx));
        assert!(ui.target(cx).validate().is_ok());
        ui.apply(Update::Form(Some(protocol::Failure::Rejected)),w,cx);
        ui.book.load(Err("synthetic database failure"));
        ui.apply(Update::Form(None),w,cx);
        assert!(matches!(ui.page, Page::Maintenance));
        assert_eq!(ui.diagnostics(),format!("EasyCatty {} windows-x64\nlibrary=unavailable\nlast_login_error=Some(Rejected)\ntransfer_error=None\n",env!("CARGO_PKG_VERSION")));
    }));
    cx.run_until_parked();
    assert!(cx.debug_bounds("retry-library").is_some());
    let back = cx.debug_bounds("maintenance-back").unwrap();
    cx.simulate_click(back.center(), Default::default());
    cx.run_until_parked();
    cx.update(|_, cx| assert!(matches!(view.read(cx).page, Page::Form)));
    let connect = cx.debug_bounds("connect-0").unwrap();
    cx.simulate_click(connect.center(), Default::default());
    cx.run_until_parked();
    assert!(rx.try_recv().is_err());
}

#[gpui::test]
fn split_pane_and_remote_editor_flow_work_cleanly(cx: &mut TestAppContext) {
    let (view, mut rx, cx) = form(cx, Library::memory());
    let target = protocol::Target {
        host: "srv.example.invalid".into(),
        port: 22,
        user: "ops".into(),
        pin: format!("SHA256:{}", "B".repeat(43)),
    };
    let tabs = vec![
        protocol::Tab {
            id: 1,
            online: true,
            local: false,
            log_file: None,
            connection: Some(protocol::Connection {
                target,
                identity: None,
                profile: None,
                jump: None,
            }),
        },
        protocol::Tab {
            id: 2,
            online: true,
            local: true,
            log_file: None,
            connection: None,
        },
    ];
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.apply(Update::Layout(tabs.clone(), Some(1)), w, cx);
            ui.apply(demo_frame(1), w, cx);
            ui.start_split(crate::terminal::SplitAxis::Horizontal, w, cx);
            assert_eq!(ui.split_other(), Some(2));
            assert!(matches!(
                rx.try_recv(),
                Ok(Request::SetSplit(Some(protocol::Split {
                    first: 1,
                    second: 2,
                    ..
                })))
            ));
            ui.apply(demo_frame(2), w, cx);
            assert!(ui.split_frames.contains_key(&2));
            // Open remote editor, receive content, edit and trigger atomic save.
            ui.open_remote_editor("/etc/app.conf".into(), w, cx);
            let Request::ReadFile(1, ticket, path) = rx.try_recv().unwrap() else {
                panic!("expected ReadFile request");
            };
            assert_eq!(path, "/etc/app.conf");
            ui.apply(
                Update::FileContent(
                    1,
                    ticket,
                    Ok(protocol::files::TextFile {
                        path: "/etc/app.conf".into(),
                        content: "port=8080\n".into(),
                        mtime: Some(100),
                    }),
                ),
                w,
                cx,
            );
            let ed_text = ui.editor.as_ref().unwrap().text.clone();
            ed_text.update(cx, |s, cx| s.set_value("port=9090\n", w, cx));
            ui.save_remote_editor(cx);
            let Request::WriteFile(1, save_ticket, path, body, mtime) = rx.try_recv().unwrap()
            else {
                panic!("expected WriteFile request");
            };
            assert_eq!(path, "/etc/app.conf");
            assert_eq!(body, "port=9090\n");
            assert_eq!(mtime, Some(100));
            ui.apply(Update::FileSaved(1, save_ticket, Ok(Some(200))), w, cx);
            let ed = ui.editor.as_ref().unwrap();
            assert!(!ed.dirty && ed.saved && ed.mtime == Some(200));
            ui.editor.as_mut().unwrap().dirty = true;
            ui.close_remote_editor(w, cx);
            assert!(ui.editor.as_ref().is_some_and(|ed| ed.dirty));
            ui.close_remote_editor(w, cx);
            assert!(ui.editor.is_none());
        });
    });
}

#[gpui::test]
fn stage_d_monitor_updates_and_ai_inserts_without_newline(cx: &mut TestAppContext) {
    let (view, mut rx, cx) = form(cx, Library::memory());
    let tabs = vec![protocol::Tab {
        id: 1,
        online: true,
        local: true,
        log_file: None,
        connection: None,
    }];
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.apply(Update::Layout(tabs, Some(1)), w, cx);
            ui.apply(demo_frame(1), w, cx);
            ui.apply(
                Update::Metrics(
                    1,
                    Ok(protocol::metrics::Sample {
                        hostname: "lab-box".into(),
                        kernel: "Linux 6.8".into(),
                        uptime_secs: 3660,
                        cores: 4,
                        load: [0.5, 0.4, 0.3],
                        cpu_pct: 42.5,
                        mem_total: 8 * 1024 * 1024 * 1024,
                        mem_used: 4 * 1024 * 1024 * 1024,
                        swap_total: 0,
                        swap_used: 0,
                        disks: vec![],
                        net: vec![],
                        rx_bps: 1024,
                        tx_bps: 512,
                    }),
                ),
                w,
                cx,
            );
            assert_eq!(ui.monitor.cpu_history.len(), 1);
            assert_eq!(ui.monitor.mem_history.len(), 1);
            assert_eq!(
                ui.monitor.sample.as_ref().map(|s| s.hostname.as_str()),
                Some("lab-box")
            );
            ui.ai.session = Some(1);
            ui.insert_ai_command("ss -tulpn | grep 8080\r\n".into(), w, cx);
            let Request::Key(1, protocol::Input::Text(sent)) = rx.try_recv().unwrap() else {
                panic!("expected single Key::Text without newline");
            };
            assert_eq!(sent, "ss -tulpn | grep 8080");
            assert!(!sent.contains('\r') && !sent.contains('\n'));
        });
    });
}

#[gpui::test]
fn status_bar_samples_only_the_active_terminal_without_the_monitor_drawer(cx: &mut TestAppContext) {
    use gpui::{px, size};
    use protocol::metrics::{Disk, Net, Sample};
    use std::time::Duration;
    let (view, mut rx, cx) = form(cx, Library::memory());
    let live = |id| {
        let mut frame = demo_frame(id);
        if let Update::Frame(_, screen) = &mut frame {
            screen.demo = false;
        }
        frame
    };
    let first = ssh_fixture();
    let mut second = first.clone();
    second.id = 2;
    let layout = |id| Update::Layout(vec![first.clone(), second.clone()], Some(id));
    let apply = |update, cx: &mut VisualTestContext| {
        cx.update(|w, cx| view.update(cx, |ui, cx| ui.apply(update, w, cx)));
        cx.run_until_parked();
    };
    cx.simulate_resize(size(px(900.), px(580.)));
    apply(layout(1), cx);
    apply(live(1), cx);
    apply(live(1), cx);
    cx.update(|w, cx| view.update(cx, |ui, cx| ui.toggle_ai(w, cx)));
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(5));
    cx.run_until_parked();
    let mut polls = Vec::new();
    while let Ok(request) = rx.try_recv() {
        if let Request::PollMetrics(id) = request {
            polls.push(id)
        }
    }
    assert_eq!(polls, [1]);
    let sample = Sample {
        hostname: "long-host-".repeat(40),
        kernel: "Linux".into(),
        uptime_secs: 172800,
        cores: 4,
        load: [0.; 3],
        cpu_pct: 70.,
        mem_total: 100,
        mem_used: 90,
        swap_total: 0,
        swap_used: 0,
        disks: vec![Disk {
            mount: "/".into(),
            used_bytes: 90,
            total_bytes: 100,
        }],
        net: vec![Net {
            iface: "eth0".into(),
            rx_bytes: 1024000,
            tx_bytes: 900000,
        }],
        rx_bps: 1024,
        tx_bps: 512,
    };
    apply(Update::Metrics(1, Ok(sample.clone())), cx);
    cx.executor().advance_clock(Duration::from_secs(3));
    cx.run_until_parked();
    assert!(matches!(rx.try_recv(), Ok(Request::PollMetrics(1))));
    apply(Update::Metrics(1, Ok(sample.clone())), cx);
    let bar = cx.debug_bounds("host-status").unwrap();
    let rates = cx.debug_bounds("host-rates").unwrap();
    let resources = cx.debug_bounds("host-resources").unwrap();
    assert!(bar.top() >= cx.debug_bounds("ai-panel").unwrap().bottom() && bar.bottom() <= px(580.));
    assert!(rates.right() <= resources.left() && resources.right() <= bar.right());
    apply(Update::Metrics(1, Err("unavailable".into())), cx);
    cx.update(|_, cx| assert!(view.read(cx).monitor.sample.is_none()));
    apply(layout(2), cx);
    apply(live(2), cx);
    apply(Update::Metrics(1, Ok(sample.clone())), cx);
    cx.update(|_, cx| assert!(view.read(cx).monitor.sample.is_none()));
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert!(
        std::iter::from_fn(|| rx.try_recv().ok()).any(|r| matches!(r, Request::PollMetrics(2)))
    );
    apply(Update::Disconnected(2), cx);
    apply(Update::Metrics(2, Ok(sample)), cx);
    cx.executor().advance_clock(Duration::from_secs(5));
    cx.run_until_parked();
    cx.update(|_, cx| assert!(view.read(cx).monitor.sample.is_none()));
    assert!(
        !std::iter::from_fn(|| rx.try_recv().ok()).any(|r| matches!(r, Request::PollMetrics(_)))
    );
}

#[gpui::test]
fn ai_sidebar_preserves_the_terminal_and_selection_draft(cx: &mut TestAppContext) {
    use gpui::{MouseButton, point, px, size};
    let (view, mut rx, cx) = form(cx, Library::memory());
    let click = |name: &'static str, cx: &mut VisualTestContext| {
        let pos = cx.debug_bounds(name).unwrap().center();
        cx.simulate_click(pos, Default::default());
        cx.run_until_parked();
    };
    cx.simulate_resize(size(px(1200.), px(760.)));
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.ai.has_key = true;
            ui.ai.config.model = "long-model-id-".repeat(12);
            ui.apply(Update::Layout(vec![ssh_fixture()], Some(1)), w, cx);
            let Update::Frame(_, mut frame) = demo_frame(1) else {
                unreachable!()
            };
            frame.demo = false;
            frame.spans = vec![vec![protocol::Span {
                col: 0,
                cells: 5,
                start: 0,
                end: 5,
                style: protocol::Style {
                    fg: 0xffffff,
                    bg: protocol::BACKGROUND,
                    bold: false,
                    underline: false,
                },
            }]];
            ui.apply(Update::Frame(1, frame), w, cx);
        })
    });
    cx.run_until_parked();
    let original = cx.debug_bounds("terminal-viewport").unwrap();
    let directory = cx.debug_bounds("remote-sidebar").unwrap();
    click("toggle-ai", cx);
    let terminal = cx.debug_bounds("terminal-viewport").unwrap();
    let panel = cx.debug_bounds("ai-panel").unwrap();
    assert_eq!(original.size.height, terminal.size.height);
    assert_eq!(terminal.size.height, panel.size.height);
    assert!(cx.debug_bounds("remote-sidebar").unwrap().right() <= terminal.left());
    assert!(terminal.right() <= panel.left() && panel.size.width >= px(320.));
    assert!(
        cx.debug_bounds("ai-model").unwrap().right() <= cx.debug_bounds("ai-mode").unwrap().left()
    );
    assert!(cx.debug_bounds("ai-mode").unwrap().right() <= panel.right());
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            let origin = ui.grid_origin;
            ui.start_selection(origin, cx);
            ui.drag_selection(origin + point(px(55.), px(2.)), true, cx);
            ui.preview_selection(w, cx);
        })
    });
    cx.run_until_parked();
    let preview = cx.debug_bounds("ai-preview").unwrap();
    assert!(preview.size.height < panel.size.height / 2.);
    assert!(preview.bottom() < cx.debug_bounds("ai-prompt").unwrap().top());
    click("drop-selection", cx);
    cx.update(|_, cx| assert!(view.read(cx).ai.prompt.read(cx).value().is_empty()));
    cx.simulate_keystrokes("enter a shift-enter b");
    cx.run_until_parked();
    cx.update(|_, cx| assert_eq!(view.read(cx).ai.prompt.read(cx).value(), "a\nb"));
    let from = cx.debug_bounds("ai-divider").unwrap().center();
    cx.simulate_mouse_down(from, MouseButton::Left, Default::default());
    for dx in [12., 76.] {
        cx.simulate_mouse_move(
            from - point(px(dx), px(0.)),
            MouseButton::Left,
            Default::default(),
        );
        cx.run_until_parked();
    }
    cx.simulate_mouse_up(
        from - point(px(76.), px(0.)),
        MouseButton::Left,
        Default::default(),
    );
    cx.run_until_parked();
    assert!(cx.debug_bounds("ai-panel").unwrap().size.width > panel.size.width + px(60.));
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.ai
                .items
                .push(super::ai::AgentItem::User("previous".into()));
            let origin = ui.grid_origin;
            ui.start_selection(origin, cx);
            ui.drag_selection(origin + point(px(55.), px(2.)), true, cx);
            ui.preview_selection(w, cx);
        })
    });
    cx.simulate_resize(size(px(900.), px(580.)));
    cx.run_until_parked();
    assert_eq!(cx.debug_bounds("terminal-viewport").unwrap().left(), px(0.));
    let panel = cx.debug_bounds("ai-panel").unwrap();
    let messages = cx.debug_bounds("ai-messages").unwrap();
    let preview = cx.debug_bounds("ai-preview").unwrap();
    let prompt = cx.debug_bounds("ai-prompt").unwrap();
    let send = cx.debug_bounds("send-ai").unwrap();
    assert!(messages.size.height > px(120.) && messages.bottom() <= preview.top());
    assert!(preview.bottom() <= prompt.top() && prompt.bottom() <= send.top());
    assert!(send.right() <= panel.right() && prompt.bottom() <= panel.bottom());
    cx.update(|_, cx| {
        let ai = &view.read(cx).ai;
        assert_eq!(
            ai.preview.as_ref().unwrap().read(cx).value().trim_end(),
            "tab-1"
        );
        assert_eq!(ai.prompt.read(cx).value(), "a\nb");
        assert_eq!(ai.items.len(), 1);
    });
    click("agent-new", cx);
    cx.simulate_keystrokes("ctrl-z");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let ai = &view.read(cx).ai;
        assert!(
            ai.items.is_empty() && ai.preview.is_none() && ai.prompt.read(cx).value().is_empty()
        );
    });
    cx.simulate_keystrokes("x y z");
    cx.run_until_parked();
    click("agent-history", cx);
    click("agent-recent-0", cx);
    cx.update(|_, cx| {
        let ai = &view.read(cx).ai;
        assert_eq!(ai.prompt.read(cx).value(), "a\nb");
        assert_eq!(
            ai.preview.as_ref().unwrap().read(cx).value().trim_end(),
            "tab-1"
        );
        assert!(view.read(cx).has_agent_history());
    });
    click("drop-selection", cx);
    cx.update(|_, cx| assert!(view.read(cx).ai.preview.is_none()));
    assert!(cx.debug_bounds("ai-messages").unwrap().size.height > messages.size.height);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    cx.update(|_, cx| assert!(!view.read(cx).ai_visible));
    click("toggle-ai", cx);
    cx.update(|_, cx| assert_eq!(view.read(cx).ai.prompt.read(cx).value(), "a\nb"));
    click("sftp-1", cx);
    cx.update(|_, cx| assert!(!view.read(cx).ai_visible));
    cx.simulate_resize(size(px(1200.), px(760.)));
    cx.run_until_parked();
    assert_eq!(cx.debug_bounds("remote-sidebar"), Some(directory));
    assert_eq!(cx.debug_bounds("terminal-viewport"), Some(original));
    while let Ok(request) = rx.try_recv() {
        assert!(matches!(
            request,
            Request::Key(1, Key::Resize(_)) | Request::Browse(1, _)
        ));
    }
    cx.simulate_keystrokes("t");
    assert!(matches!(rx.try_recv(), Ok(Request::Key(1, Key::Text(s))) if s == "t"));
}

fn click(id: &'static str, cx: &mut VisualTestContext) {
    let pos = cx
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("missing {id}"))
        .center();
    cx.simulate_click(pos, Default::default());
    cx.run_until_parked();
}

// Exercise the actual HTTP -> SSE -> tool approval path without a real host, key or model.
fn agent_fixture(turns: usize) -> (String, std::thread::JoinHandle<Vec<serde_json::Value>>) {
    use serde_json::json;
    tool_fixture(
        turns,
        json!([
            {"index":0,"id":"one","function":{"name":"run_command","arguments":"{\"command\":\"pwd\"}"}},
            {"index":1,"id":"two","function":{"name":"run_command","arguments":"{\"command\":\"ls\"}"}}
        ]),
    )
}

fn tool_fixture(
    turns: usize,
    tools: serde_json::Value,
) -> (String, std::thread::JoinHandle<Vec<serde_json::Value>>) {
    chat_fixture(
        turns,
        serde_json::json!({"content":"检查当前目录。","tool_calls":tools}),
        None,
    )
}

fn chat_fixture(
    turns: usize,
    first_delta: serde_json::Value,
    fail_at: Option<usize>,
) -> (String, std::thread::JoinHandle<Vec<serde_json::Value>>) {
    use serde_json::json;
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let thread = std::thread::spawn(move || {
        let mut requests = Vec::new();
        for i in 0..turns {
            let (mut socket, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(&socket);
            let mut len = 0;
            for line in reader
                .by_ref()
                .lines()
                .map(Result::unwrap)
                .take_while(|l| !l.is_empty())
            {
                assert!(!line.to_ascii_lowercase().starts_with("authorization:"));
                if let Some(v) = line.to_lowercase().strip_prefix("content-length: ") {
                    len = v.parse().unwrap();
                }
            }
            let mut bytes = vec![0; len];
            reader.read_exact(&mut bytes).unwrap();
            let request: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(request["stream"], true);
            let delta = if i == 0
                && (request.get("tools").is_some() || first_delta.get("tool_calls").is_none())
            {
                first_delta.clone()
            } else {
                json!({"content":"分析完成。"})
            };
            requests.push(request);
            if Some(i) == fail_at {
                write!(socket,"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
                continue;
            }
            let chunk = json!({"choices":[{"delta":delta}]});
            let body = format!("data: {chunk}\n\ndata: [DONE]\n\n");
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n{body}\r\n0\r\n\r\n",
                body.len()
            ).unwrap();
        }
        requests
    });
    (base, thread)
}

#[gpui::test]
fn ai_unconfigured_preserves_the_draft_and_opens_model_settings(cx: &mut TestAppContext) {
    let (view, mut rx, cx) = form(cx, Library::memory());
    cx.simulate_resize(gpui::size(gpui::px(900.), gpui::px(580.)));
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.ai.has_key = false;
            ui.ai.config.base_url = "https://example.invalid/v1".into();
            ui.apply(Update::Layout(vec![ssh_fixture()], Some(1)), w, cx);
            ui.apply(demo_frame(1), w, cx);
            ui.toggle_ai(w, cx);
        })
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("ai-starter-0").is_none());
    assert!(
        cx.debug_bounds("ai-prompt").unwrap().bottom()
            <= cx.debug_bounds("ai-model").unwrap().top()
    );
    assert!(
        cx.debug_bounds("send-ai").unwrap().right() <= cx.debug_bounds("ai-panel").unwrap().right()
    );
    click("ai-model", cx);
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            assert!(matches!(ui.settings, Some(super::settings::Section::Model)));
            ui.reset_model_draft(w, cx);
            ui.close_settings(w, cx);
            ui.restore_focus(w, cx);
        })
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("a b c enter");
    cx.run_until_parked();
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            assert!(matches!(ui.settings, Some(super::settings::Section::Model)));
            assert!(ui.ai.items.is_empty());
            assert_eq!(ui.ai.prompt.read(cx).value(), "abc");
            ui.reset_model_draft(w, cx);
            ui.close_settings(w, cx);
            assert_eq!(ui.ai.prompt.read(cx).value(), "abc");
        })
    });
    while let Ok(req) = rx.try_recv() {
        assert!(!matches!(
            req,
            Request::ExecCommand(..) | Request::Key(_, Key::Text(_))
        ));
    }
}

#[gpui::test]
fn ai_streamed_tools_stay_inside_sidebar_and_wait_for_approval(cx: &mut TestAppContext) {
    use gpui::{px, size};
    let (view, mut rx, cx) = form(cx, Library::memory());
    let (base, mock) = agent_fixture(1);
    cx.simulate_resize(size(px(900.), px(580.)));
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.ai.config.base_url = base;
            ui.ai.config.format = super::ai::ApiFormat::ChatCompletions;
            ui.ai.config.mode = super::ai::ExecMode::Ask;
            ui.ai.has_key = false;
            ui.apply(Update::Layout(vec![ssh_fixture()], Some(1)), w, cx);
            ui.apply(demo_frame(1), w, cx);
            ui.toggle_ai(w, cx);
        })
    });
    cx.run_until_parked();
    let panel = cx.debug_bounds("ai-panel").unwrap();
    cx.simulate_keystrokes("h i enter");
    cx.run_until_parked();
    let sent = mock.join().unwrap();
    assert_eq!(sent[0]["messages"][1]["content"], "hi");
    let messages = cx.debug_bounds("ai-messages").unwrap();
    let approve = cx.debug_bounds("tool-approve-1").unwrap();
    let stop = cx.debug_bounds("stop-ai").unwrap();
    let user = cx.debug_bounds("ai-user-0").unwrap();
    let reply = cx.debug_bounds("ai-reply-1").unwrap();
    let card = cx.debug_bounds("tool-approval-1").unwrap();
    assert!(user.left() > reply.left() && user.bottom() <= reply.top());
    assert!(
        reply.bottom() <= card.top()
            && card.bottom() <= cx.debug_bounds("tool-hdr-2").unwrap().top()
    );
    assert!(cx.debug_bounds("tool-approve-2").is_none());
    assert!(
        approve.right() <= messages.right() && approve.bottom() <= messages.bottom(),
        "message viewport {messages:?}, approve {approve:?}, user {user:?}, card {card:?}"
    );
    assert!(messages.bottom() < stop.top() && stop.bottom() < panel.bottom());
    while let Ok(request) = rx.try_recv() {
        assert!(!matches!(request, Request::ExecCommand(..)));
    }
    cx.simulate_click(approve.center(), Default::default());
    cx.run_until_parked();
    let Ok(Request::ExecCommand(1, ticket, _)) = rx.try_recv() else {
        panic!("missing approved step")
    };
    assert!(cx.debug_bounds("tool-hdr-1").is_some());
    assert!(cx.debug_bounds("tool-approve-2").is_none());
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.apply(
                Update::CommandResult(
                    1,
                    ticket,
                    Ok(protocol::ExecResult {
                        stdout: "listening".into(),
                        stderr: String::new(),
                        exit_code: Some(0),
                        truncated: false,
                    }),
                ),
                w,
                cx,
            );
        })
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("tool-result-1").is_none());
    assert!(cx.debug_bounds("tool-approve-2").unwrap().bottom() <= messages.bottom());
    let summary = cx.debug_bounds("tool-hdr-1").unwrap();
    cx.simulate_click(summary.center(), Default::default());
    cx.run_until_parked();
    let result = cx.debug_bounds("tool-result-1").unwrap();
    assert!(
        summary.bottom() <= result.top()
            && result.bottom() <= cx.debug_bounds("tool-approval-2").unwrap().top()
    );
    cx.simulate_click(stop.center(), Default::default());
    cx.run_until_parked();
    cx.update(|_, cx| assert!(view.read(cx).ai.queue.is_empty()));
    assert_eq!(
        cx.debug_bounds("ai-messages").unwrap().size.height,
        messages.size.height
    );
    cx.update(|_, cx| assert_eq!(view.read(cx).ai.llm_history.len(), 1));
    while let Ok(request) = rx.try_recv() {
        assert!(!matches!(request, Request::ExecCommand(..)));
    }
}

#[gpui::test]
fn agent_stop_ignores_late_results_and_the_next_manual_turn_has_no_tools(cx: &mut TestAppContext) {
    let (view, mut rx, cx) = form(cx, Library::memory());
    let (base, mock) = agent_fixture(2);
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.apply(Update::Layout(vec![ssh_fixture()], Some(1)), w, cx);
            ui.apply(demo_frame(1), w, cx);
            ui.ai.has_key = false;
            ui.ai.config.base_url = base;
            ui.ai.config.mode = super::ai::ExecMode::Ask;
            ui.ai.config.format = super::ai::ApiFormat::ChatCompletions;
            ui.ai
                .prompt
                .update(cx, |s, cx| s.set_value("已取消的问题", w, cx));
            ui.submit_ai_prompt(w, cx);
        })
    });
    cx.run_until_parked();
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.approve_ai_tool(1, cx);
            let ticket = ui.ai.running.as_ref().unwrap().ticket;
            ui.stop_ai_run(cx);
            ui.approve_ai_tool(2, cx);
            ui.ai.config.mode = super::ai::ExecMode::Manual;
            ui.ai
                .prompt
                .update(cx, |s, cx| s.set_value("只给建议", w, cx));
            ui.submit_ai_prompt(w, cx);
            ui.apply(Update::CommandResult(1, ticket, Err("late".into())), w, cx);
            assert!(ui.ai.busy && ui.ai.running.is_none());
        })
    });
    cx.run_until_parked();
    let requests = mock.join().unwrap();
    assert!(requests[1].get("tools").is_none());
    let history = requests[1]["messages"].as_array().unwrap();
    assert_eq!(history.len(), 2);
    assert_eq!(history[1]["content"], "只给建议");
    let mut commands = Vec::new();
    while let Ok(req) = rx.try_recv() {
        if let Request::ExecCommand(sid, _, command) = req {
            commands.push((sid, command));
        }
    }
    assert_eq!(commands, vec![(1, "pwd".to_owned())]);
}

#[gpui::test]
fn agent_paths_are_draft_only_and_history_is_bound_to_one_live_session(cx: &mut TestAppContext) {
    use protocol::files::{Entry, Folder, Side};
    let (view, mut rx, cx) = form(cx, Library::memory());
    cx.simulate_resize(gpui::size(gpui::px(1320.), gpui::px(800.)));
    let tabs = vec![
        ssh_fixture(),
        protocol::Tab {
            id: 2,
            ..ssh_fixture()
        },
    ];
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.apply(Update::Layout(tabs.clone(), Some(1)), w, cx);
            ui.apply(demo_frame(1), w, cx);
            ui.toggle_files(w, cx);
            let Request::Browse(1, b) = rx.try_recv().unwrap() else {
                panic!()
            };
            let entries = ["a b.ini", "文档"]
                .into_iter()
                .map(|name| Entry {
                    name: name.into(),
                    dir: name == "文档",
                    size: 0,
                    mode: None,
                    uid: None,
                    gid: None,
                    modified: None,
                })
                .collect();
            ui.apply(
                Update::Folder(
                    1,
                    b.ticket,
                    Side::Remote,
                    Ok(Folder {
                        path: "/work".into(),
                        entries,
                    }),
                ),
                w,
                cx,
            );
            ui.ai.prompt.update(cx, |s, cx| s.set_value("查看", w, cx));
        })
    });
    cx.run_until_parked();
    click("file-1-0", cx);
    cx.simulate_keystrokes("ctrl-a");
    cx.run_until_parked();
    click("file-actions", cx);
    click("reference-agent", cx);
    cx.update(|_, cx| {
        let ui = view.read(cx);
        let draft = ui.ai.prompt.read(cx).value();
        assert!(ui.ai_visible && ui.ai.items.is_empty());
        assert!(
            draft.starts_with("查看")
                && draft.contains("/work/a b.ini")
                && draft.contains("/work/文档/")
        );
    });
    while let Ok(req) = rx.try_recv() {
        assert!(matches!(req, Request::Key(_, Key::Resize(_))))
    }
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.ai.prompt.update(cx, |s, cx| s.set_value("引用", w, cx))
        })
    });
    cx.run_until_parked();
    click("agent-context", cx);
    click("context-files", cx);
    cx.update(|_, cx| {
        let prompt = view.read(cx).ai.prompt.read(cx).value();
        assert!(
            prompt.starts_with("引用")
                && prompt.contains("/work/a b.ini")
                && prompt.contains("/work/文档/")
        );
    });
    assert!(rx.try_recv().is_err());
    let (base, server) = agent_fixture(1);
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.ai.config = super::ai::AiConfig {
                base_url: base,
                mode: super::ai::ExecMode::Manual,
                ..Default::default()
            };
            ui.ai.has_key = false;
            ui.submit_ai_prompt(w, cx);
        })
    });
    cx.run_until_parked();
    server.join().unwrap();
    assert!(cx.debug_bounds("copy-answer-1").is_some());
    click("agent-new", cx);
    cx.update(|_, cx| assert!(view.read(cx).ai.items.is_empty()));
    click("agent-history", cx);
    click("agent-recent-0", cx);
    cx.run_until_parked();
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            assert_eq!(ui.ai.llm_history.len(), 3);
            ui.apply(Update::Layout(tabs.clone(), Some(2)), w, cx);
            assert!(ui.ai.llm_history.is_empty() && ui.ai.items.is_empty());
            assert!(!ui.has_agent_history());
            ui.apply(Update::Layout(tabs.clone(), Some(1)), w, cx);
            assert!(ui.has_agent_history());
            let mut replaced = tabs;
            replaced[0].connection.as_mut().unwrap().target.user = "different".into();
            ui.apply(Update::Layout(replaced, Some(1)), w, cx);
            assert!(!ui.has_agent_history());
        })
    });
}

#[gpui::test]
fn native_agent_browses_searches_and_uses_only_the_current_monitor(cx: &mut TestAppContext) {
    use protocol::files::{Entry, Folder, Side, TextFile};
    use serde_json::json;
    let (view, mut rx, cx) = form(cx, Library::memory());
    let (base, mock) = tool_fixture(
        2,
        json!([
            {"index":0,"id":"a","function":{"name":"list_directory","arguments":"{}"}},
            {"index":1,"id":"b","function":{"name":"search_file","arguments":"{\"path\":\"/work/app.ini\",\"query\":\"port\"}"}},
            {"index":2,"id":"c","function":{"name":"host_metrics","arguments":"{}"}}
        ]),
    );
    cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(760.)));
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.apply(Update::Layout(vec![ssh_fixture()], Some(1)), w, cx);
            ui.apply(demo_frame(1), w, cx);
            ui.sync_remote_directory(1, w, cx);
            let Request::Browse(1, b) = rx.try_recv().unwrap() else {
                panic!()
            };
            ui.apply(
                Update::Folder(
                    1,
                    b.ticket,
                    Side::Remote,
                    Ok(Folder {
                        path: "/work".into(),
                        entries: vec![],
                    }),
                ),
                w,
                cx,
            );
            ui.ai.config = super::ai::AiConfig {
                base_url: base,
                ..Default::default()
            };
            ui.ai.has_key = false;
            ui.monitor.reset(Some(1));
            ui.apply(
                Update::Metrics(
                    1,
                    Ok(protocol::metrics::Sample {
                        hostname: "private-machine".into(),
                        kernel: "linux".into(),
                        uptime_secs: 42,
                        cores: 4,
                        load: [0.; 3],
                        cpu_pct: 23.5,
                        mem_total: 2048,
                        mem_used: 1024,
                        swap_total: 0,
                        swap_used: 0,
                        disks: vec![],
                        net: vec![],
                        rx_bps: 0,
                        tx_bps: 0,
                    }),
                ),
                w,
                cx,
            );
            ui.ai.prompt.update(cx, |s, cx| s.set_value("检查", w, cx));
            ui.submit_ai_prompt(w, cx);
        })
    });
    cx.run_until_parked();
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            while let Ok(request) = rx.try_recv() {
                assert!(matches!(request, Request::Key(_, Key::Resize(_))))
            }
            assert_eq!(ui.ai.queue.len(), 3);
            ui.approve_ai_tool(1, cx);
            let Request::Browse(1, b) = rx.try_recv().unwrap() else {
                panic!()
            };
            assert!(b.side == Side::Remote && b.path == "/work" && b.action.is_none());
            ui.apply(
                Update::Folder(
                    1,
                    b.ticket,
                    Side::Remote,
                    Ok(Folder {
                        path: "/work".into(),
                        entries: vec![Entry {
                            name: "app.ini".into(),
                            modified: None,
                            mode: None,
                            uid: None,
                            gid: None,
                            dir: false,
                            size: 128,
                        }],
                    }),
                ),
                w,
                cx,
            );
            assert_eq!(ui.ready_directory(Side::Remote, cx), Some("/work"));
            ui.approve_ai_tool(2, cx);
            let Request::ReadFile(1, ticket, path) = rx.try_recv().unwrap() else {
                panic!()
            };
            let file = TextFile {
                path,
                content: "password=port-secret\nport=8888\nother=value".into(),
                mtime: Some(3),
            };
            ui.apply(Update::FileContent(1, ticket + 1, Ok(file.clone())), w, cx);
            assert!(ui.ai.running.is_some());
            ui.apply(Update::FileContent(1, ticket, Ok(file)), w, cx);
            assert!(ui.editor.is_none());
            ui.approve_ai_tool(3, cx);
            assert!(rx.try_recv().is_err());
        })
    });
    cx.run_until_parked();
    let log = mock.join().unwrap();
    let m = &log[1]["messages"];
    assert!(m[3]["content"].as_str().unwrap().contains("app.ini"));
    assert_eq!(m[4]["content"], "2: port=8888\n");
    assert!(m[5]["content"].as_str().unwrap().contains("23.5"));
    assert!(!m.to_string().contains("port-secret") && !m.to_string().contains("private-machine"));
}

#[gpui::test]
fn native_agent_diff_requires_new_approval_and_rechecks_content_even_for_same_mtime(
    cx: &mut TestAppContext,
) {
    use protocol::files::TextFile;
    use serde_json::json;
    let (view, mut rx, cx) = form(cx, Library::memory());
    let change = json!({"name":"edit_file","arguments":json!({"path":"/app.ini","old_text":"port=80","new_text":"port=443"}).to_string()});
    let (base, mock) = tool_fixture(
        2,
        json!([
            {"index":0,"id":"conflict","function":change},
            {"index":1,"id":"mismatch","function":change},
            {"index":2,"id":"retry","function":change}
        ]),
    );
    cx.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(660.)));
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.apply(Update::Layout(vec![ssh_fixture()], Some(1)), w, cx);
            ui.apply(demo_frame(1), w, cx);
            ui.ai.config = super::ai::AiConfig {
                base_url: base,
                ..Default::default()
            };
            ui.ai.has_key = false;
            ui.toggle_ai(w, cx);
            ui.ai
                .prompt
                .update(cx, |s, cx| s.set_value("修改端口", w, cx));
            ui.submit_ai_prompt(w, cx);
        })
    });
    cx.run_until_parked();
    let file = TextFile {
        path: "/app.ini".into(),
        content: "port=80\npassword=private-value\n".into(),
        mtime: Some(99),
    };
    while let Ok(req) = rx.try_recv() {
        assert!(matches!(
            req,
            Request::Key(_, Key::Resize(_)) | Request::Browse(..)
        ))
    }
    for (read_id, read_button, diff, write_button) in [
        (1, "tool-approve-1", "agent-diff-4", "tool-approve-4"),
        (2, "tool-approve-2", "agent-diff-5", "tool-approve-5"),
        (3, "tool-approve-3", "agent-diff-6", "tool-approve-6"),
    ] {
        click(read_button, cx);
        cx.update(|w, cx| {
            view.update(cx, |ui, cx| {
                let Request::ReadFile(1, ticket, _) = rx.try_recv().unwrap() else {
                    panic!()
                };
                ui.apply(Update::FileContent(1, ticket, Ok(file.clone())), w, cx);
                ui.approve_ai_tool(read_id, cx);
                assert!(rx.try_recv().is_err());
            })
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds(diff).is_some());
        click(write_button, cx);
        cx.update(|w, cx| {
            view.update(cx, |ui, cx| {
                let Request::ReadFile(1, ticket, _) = rx.try_recv().unwrap() else {
                    panic!()
                };
                let mut current = file.clone();
                if read_id == 1 {
                    current.content.push_str("# changed");
                }
                ui.apply(Update::FileContent(1, ticket, Ok(current)), w, cx);
                if read_id == 1 {
                    assert!(rx.try_recv().is_err());
                    return;
                }
                let Request::WriteFile(1, ticket, path, content, Some(99)) = rx.try_recv().unwrap()
                else {
                    panic!()
                };
                assert_eq!(path, file.path);
                assert_eq!(content, "port=443\npassword=private-value\n");
                ui.apply(Update::FileSaved(1, ticket, Ok(Some(100))), w, cx);
                let Request::ReadFile(1, verify, path) =
                    rx.try_recv().expect("should verify before success")
                else {
                    panic!()
                };
                assert!(ui.ai.busy && ui.ai.running.is_some());
                let content = if read_id == 2 {
                    file.content.clone()
                } else {
                    content
                };
                ui.apply(
                    Update::FileContent(
                        1,
                        verify,
                        Ok(TextFile {
                            path,
                            content,
                            mtime: Some(100),
                        }),
                    ),
                    w,
                    cx,
                );
                if read_id == 2 {
                    assert!(!ui.ai.can_undo(5));
                    assert!(rx.try_recv().is_err());
                }
            })
        });
    }
    cx.run_until_parked();
    let log = mock.join().unwrap();
    let m = &log[1]["messages"];
    assert!(m[3]["content"].as_str().unwrap().contains("已变化"));
    assert!(m[4]["content"].as_str().unwrap().contains("与预期不符"));
    assert!(!m.to_string().contains("private-value"));
    assert!(m[5]["content"].as_str().unwrap().contains("回读校验"));
    for conflict in [true, false] {
        cx.run_until_parked();
        click("agent-undo-6", cx);
        assert!(rx.try_recv().is_err());
        click(
            if conflict {
                "tool-approve-7"
            } else {
                "tool-approve-8"
            },
            cx,
        );
        cx.update(|w, cx| {
            view.update(cx, |ui, cx| {
                let Request::ReadFile(1, ticket, path) = rx.try_recv().expect("preflight rollback")
                else {
                    panic!()
                };
                let content = file
                    .content
                    .replace("port=80", if conflict { "port=999" } else { "port=443" });
                ui.apply(
                    Update::FileContent(
                        1,
                        ticket,
                        Ok(TextFile {
                            path,
                            content,
                            mtime: Some(100),
                        }),
                    ),
                    w,
                    cx,
                );
                if conflict {
                    assert!(rx.try_recv().is_err());
                    return;
                }
                let Request::WriteFile(1, ticket, path, content, Some(100)) =
                    rx.try_recv().unwrap()
                else {
                    panic!()
                };
                assert_eq!(content, file.content);
                ui.apply(Update::FileSaved(1, ticket, Ok(Some(101))), w, cx);
                let Request::ReadFile(1, ticket, _) = rx.try_recv().unwrap() else {
                    panic!()
                };
                ui.apply(
                    Update::FileContent(
                        1,
                        ticket,
                        Ok(TextFile {
                            path,
                            content,
                            mtime: Some(101),
                        }),
                    ),
                    w,
                    cx,
                );
                assert!(!ui.ai.busy && ui.ai.queue.is_empty());
            })
        });
        cx.run_until_parked();
    }
    cx.update(|_, cx| {
        let ai = &view.read(cx).ai;
        let Some(super::ai::AgentItem::Tool(last)) = ai.items.last() else {
            panic!("missing rollback card");
        };
        assert_eq!(last.status, super::ai::ToolStatus::Done, "{:?}", last);
        assert!(last.stdout.contains("已恢复原文"));
    });
    cx.update(|_, cx| assert!(!view.read(cx).ai.can_undo(6)));
}

#[gpui::test]
fn composer_auto_only_runs_fixed_checks_and_resets_on_session_change(cx: &mut TestAppContext) {
    use super::ai::ExecMode;
    let (view, mut rx, cx) = form(cx, Library::memory());
    let (base, mock) = agent_fixture(1);
    let tabs = vec![
        ssh_fixture(),
        protocol::Tab {
            id: 2,
            ..ssh_fixture()
        },
    ];
    cx.simulate_resize(gpui::size(gpui::px(900.), gpui::px(580.)));
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.apply(Update::Layout(tabs.clone(), Some(1)), w, cx);
            ui.apply(demo_frame(1), w, cx);
            ui.ai.config.base_url = base;
            ui.toggle_ai(w, cx);
        })
    });
    cx.run_until_parked();
    for (width, height) in [(1200., 760.), (900., 580.)] {
        cx.simulate_resize(gpui::size(gpui::px(width), gpui::px(height)));
        cx.run_until_parked();
        let tab = cx.debug_bounds("tab-1").unwrap();
        assert_eq!(tab.bottom(), cx.debug_bounds("tab-strip").unwrap().bottom());
        assert!(tab.right() <= cx.debug_bounds("tab-2").unwrap().left());
        assert!(
            cx.debug_bounds("tab-2").unwrap().right() <= cx.debug_bounds("new-tab").unwrap().left()
        );
        let mut bounds = |id: &'static str| cx.debug_bounds(id).unwrap();
        let bar = bounds("agent-composer");
        let plus = bounds("agent-context");
        let model = bounds("ai-model");
        let mode = bounds("ai-mode");
        let send = bounds("send-ai");
        assert!(
            plus.left() >= bar.left()
                && plus.right() <= model.left()
                && model.right() <= mode.left()
                && mode.right() <= send.left()
                && send.right() <= bar.right(),
            "{plus:?} {model:?} {mode:?} {send:?} {bar:?}"
        );
        assert!(
            model.size.width >= gpui::px(84.) && send.size.width >= gpui::px(26.),
            "{model:?} {send:?}"
        );
    }
    click("ai-mode", cx);
    click("mode-自动执行", cx);
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            assert_eq!(ui.ai.config.mode, ExecMode::Automatic);
            ui.ai
                .prompt
                .update(cx, |s, cx| s.set_value("检查工作目录", w, cx));
            ui.submit_ai_prompt(w, cx);
        })
    });
    cx.run_until_parked();
    mock.join().unwrap();
    let mut ticket = None;
    while let Ok(req) = rx.try_recv() {
        if let Request::ExecCommand(1, t, cmd) = req {
            assert!(ticket.is_none());
            assert_eq!(cmd, "pwd");
            ticket = Some(t);
        } else {
            assert!(matches!(
                req,
                Request::Key(_, Key::Resize(_)) | Request::Browse(..)
            ))
        }
    }
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.apply(
                Update::CommandResult(
                    1,
                    ticket.unwrap(),
                    Ok(protocol::ExecResult {
                        stdout: "/tmp".into(),
                        stderr: String::new(),
                        exit_code: Some(0),
                        truncated: false,
                    }),
                ),
                w,
                cx,
            );
            assert_eq!(ui.ai.queue[0].card_id, 2);
            assert!(ui.ai.running.is_none());
        })
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("tool-approve-2").is_some() && rx.try_recv().is_err());
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.apply(Update::Layout(tabs, Some(2)), w, cx);
            assert_eq!(ui.ai.config.mode, ExecMode::Ask);
            assert!(ui.ai.queue.is_empty());
        })
    });
}

#[gpui::test]
fn suggested_command_requires_confirmation_and_stays_local(cx: &mut TestAppContext) {
    use super::ai::ExecMode;
    let (view, mut rx, cx) = form(cx, Library::memory());
    let (base, mock) = chat_fixture(1, serde_json::json!({"content":"```sh\npwd\n```"}), None);
    cx.simulate_resize(gpui::size(gpui::px(900.), gpui::px(580.)));
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.apply(Update::Layout(vec![ssh_fixture()], Some(1)), w, cx);
            ui.apply(demo_frame(1), w, cx);
            ui.ai.config.base_url = base;
            ui.ai.config.mode = ExecMode::Manual;
            ui.toggle_ai(w, cx);
            ui.ai
                .prompt
                .update(cx, |s, cx| s.set_value("建议一条命令", w, cx));
            ui.submit_ai_prompt(w, cx);
        })
    });
    cx.run_until_parked();
    assert!(mock.join().unwrap()[0].get("tools").is_none());
    assert!(cx.debug_bounds("reply-1-0-run").is_none());
    cx.update(|_, cx| {
        view.update(cx, |ui, cx| {
            ui.ai.config.mode = ExecMode::Ask;
            cx.notify()
        })
    });
    cx.run_until_parked();
    while let Ok(req) = rx.try_recv() {
        assert!(matches!(
            req,
            Request::Key(_, Key::Resize(_)) | Request::Browse(..)
        ))
    }
    click("reply-1-0-run", cx);
    assert!(rx.try_recv().is_err());
    click("tool-skip-1", cx);
    assert!(rx.try_recv().is_err());
    click("reply-1-0-run", cx);
    assert!(rx.try_recv().is_err());
    click("tool-approve-2", cx);
    let Request::ExecCommand(1, ticket, command) = rx.try_recv().unwrap() else {
        panic!()
    };
    assert_eq!(command, "pwd");
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.approve_ai_tool(2, cx);
            ui.apply(
                Update::CommandResult(
                    1,
                    ticket,
                    Ok(protocol::ExecResult {
                        stdout: "/work".into(),
                        stderr: String::new(),
                        exit_code: Some(0),
                        truncated: false,
                    }),
                ),
                w,
                cx,
            );
            assert!(!ui.ai.busy && ui.ai.queue.is_empty());
            assert_eq!(ui.ai.llm_history.len(), 3);
        })
    });
    assert!(rx.try_recv().is_err());
}

#[gpui::test]
fn filling_a_pending_command_does_not_leave_it_executable(cx: &mut TestAppContext) {
    let (view, mut rx, cx) = form(cx, Library::memory());
    let (base, mock) = agent_fixture(2);
    cx.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(660.)));
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.apply(Update::Layout(vec![ssh_fixture()], Some(1)), w, cx);
            ui.apply(demo_frame(1), w, cx);
            ui.ai.config.base_url = base;
            ui.toggle_ai(w, cx);
            ui.ai
                .prompt
                .update(cx, |s, cx| s.set_value("查看目录", w, cx));
            ui.submit_ai_prompt(w, cx);
        })
    });
    cx.run_until_parked();
    while let Ok(req) = rx.try_recv() {
        assert!(matches!(
            req,
            Request::Key(_, Key::Resize(_)) | Request::Browse(..)
        ))
    }
    click("tool-fill-1", cx);
    assert!(matches!(rx.try_recv(),Ok(Request::Key(1,Key::Text(s))) if s=="pwd"));
    cx.update(|_, cx| {
        view.update(cx, |ui, cx| {
            ui.approve_ai_tool(1, cx);
            assert_eq!(ui.ai.queue[0].card_id, 2);
            assert!(ui.ai.items.iter().any(|item|matches!(item,super::ai::AgentItem::Tool(c) if c.id==1 && c.status==super::ai::ToolStatus::Inserted)));
        })
    });
    click("tool-skip-2", cx);
    cx.update(|_, cx| assert!(view.read(cx).ai.queue.is_empty()));
    let log = mock.join().unwrap();
    assert!(
        log[1]["messages"][3]["content"]
            .as_str()
            .unwrap()
            .contains("Not executed")
    );
    assert!(rx.try_recv().is_err());
}

#[gpui::test]
fn agent_retries_the_failed_reply_without_replaying_the_command(cx: &mut TestAppContext) {
    use serde_json::json;
    let (view, mut rx, cx) = form(cx, Library::memory());
    let (base, mock) = chat_fixture(
        3,
        json!({"tool_calls":[
            {"index":0,"id":"one","function":{"name":"run_command","arguments":"{\"command\":\"pwd\"}"}}
        ]}),
        Some(1),
    );
    cx.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(660.)));
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.apply(Update::Layout(vec![ssh_fixture()], Some(1)), w, cx);
            ui.apply(demo_frame(1), w, cx);
            ui.ai.config.base_url = base;
            ui.toggle_ai(w, cx);
            ui.ai
                .prompt
                .update(cx, |s, cx| s.set_value("检查目录", w, cx));
            ui.submit_ai_prompt(w, cx);
        })
    });
    cx.run_until_parked();
    while let Ok(req) = rx.try_recv() {
        assert!(!matches!(req, Request::ExecCommand(..)))
    }
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.approve_ai_tool(1, cx);
            let Request::ExecCommand(1, ticket, _) = rx.try_recv().unwrap() else {
                panic!("missing command")
            };
            ui.apply(
                Update::CommandResult(
                    1,
                    ticket,
                    Ok(protocol::ExecResult {
                        stdout: "/work".into(),
                        stderr: String::new(),
                        exit_code: Some(0),
                        truncated: false,
                    }),
                ),
                w,
                cx,
            );
        })
    });
    cx.run_until_parked();
    cx.update(|_, cx| assert_eq!(view.read(cx).ai.llm_history.len(), 1));
    click("agent-new", cx);
    click("agent-history", cx);
    click("agent-recent-0", cx);
    click("retry-model-turn", cx);
    cx.update(|_, cx| {
        let ai = &view.read(cx).ai;
        assert!(!ai.busy && ai.queue.is_empty() && ai.running.is_none());
        assert_eq!(ai.llm_history.last().unwrap()["content"], "分析完成。");
        assert_eq!(ai.rounds, 2);
    });
    assert!(rx.try_recv().is_err());
    let requests = mock.join().unwrap();
    assert_eq!(requests[1], requests[2]);
    assert_eq!(requests[2]["messages"][3]["tool_call_id"], "one");
}

#[gpui::test]
fn agent_only_sends_redacted_results_and_requires_in_order_approval(cx: &mut TestAppContext) {
    let (view, mut rx, cx) = form(cx, Library::memory());
    let (base, mock) = agent_fixture(2);
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.apply(Update::Layout(vec![ssh_fixture()], Some(1)), w, cx);
            ui.apply(demo_frame(1), w, cx);
            ui.ai.has_key = false;
            ui.ai.config.base_url = base;
            ui.ai.config.mode = super::ai::ExecMode::Ask;
            ui.ai.config.format = super::ai::ApiFormat::ChatCompletions;
            ui.ai
                .prompt
                .update(cx, |s, cx| s.set_value("检查当前目录", w, cx));
            ui.submit_ai_prompt(w, cx);
        })
    });
    cx.run_until_parked();
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            while let Ok(req) = rx.try_recv() {
                assert!(matches!(
                    req,
                    Request::Key(1, Key::Resize(_)) | Request::Browse(1, _)
                ));
            }
            assert_eq!(ui.ai.queue.len(), 2);
            ui.approve_ai_tool(2, cx);
            assert!(rx.try_recv().is_err());
            ui.approve_ai_tool(1, cx);
            let Request::ExecCommand(1, ticket, cmd) = rx.try_recv().unwrap() else {
                panic!("missing command")
            };
            assert_eq!(cmd, "pwd");
            ui.apply(
                Update::CommandResult(2, ticket, Err("wrong target".into())),
                w,
                cx,
            );
            assert!(ui.ai.running.is_some());
            ui.apply(
                Update::CommandResult(
                    1,
                    ticket,
                    Ok(protocol::ExecResult {
                        stdout: "/home/user\nDB_PASSWORD=supersecret".into(),
                        stderr: String::new(),
                        exit_code: Some(0),
                        truncated: false,
                    }),
                ),
                w,
                cx,
            );
            ui.skip_ai_tool(2, false, cx);
            assert!(rx.try_recv().is_err());
        })
    });
    cx.run_until_parked();
    let sent = mock.join().unwrap();
    let messages = &sent[1]["messages"];
    assert_eq!(messages[3]["tool_call_id"], "one");
    assert!(
        messages[3]["content"]
            .as_str()
            .unwrap()
            .contains("/home/user")
    );
    assert!(!messages.to_string().contains("supersecret"));
    assert_eq!(messages[4]["tool_call_id"], "two");
    assert!(
        messages[4]["content"]
            .as_str()
            .unwrap()
            .contains("declined")
    );
    cx.update(|_, cx| {
        let ai = &view.read(cx).ai;
        assert!(!ai.busy && ai.queue.is_empty());
        assert_eq!(ai.llm_history.last().unwrap()["content"], "分析完成。");
    });
}

#[gpui::test]
fn host_actions_reuse_only_matching_live_profiles(cx: &mut TestAppContext) {
    let db = Library::memory();
    let target = protocol::Target {
        host: "node.invalid".into(),
        user: "fixture".into(),
        port: 22,
        pin: format!("SHA256:{}", "A".repeat(43)),
    };
    let profile = db
        .save(
            &Host {
                id: 0,
                name: "研发".into(),
                target: target.clone(),
                identity: None,
                remembered: false,
                recent: 0,
                favorite: true,
                group: "测试".into(),
                tags: String::new(),
                jump_host: None,
            },
            false,
        )
        .unwrap();
    let tab = |id, profile, online| protocol::Tab {
        id,
        online,
        local: false,
        log_file: None,
        connection: Some(protocol::Connection {
            target: target.clone(),
            identity: None,
            profile,
            jump: None,
        }),
    };
    let (view, mut rx, cx) = form(cx, db);
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            let mut tabs = vec![
                tab(1, None, true),
                tab(2, Some(profile), false),
                tab(3, Some(profile), true),
            ];
            let mut changed = tab(4, Some(profile), true);
            changed.connection.as_mut().unwrap().target.port = 2200;
            tabs.push(changed);
            ui.apply(Update::Layout(tabs.clone(), None), w, cx);
            ui.apply(Update::Form(None), w, cx);
            ui.activate_host(profile, w, cx);
            assert!(matches!(rx.try_recv(), Ok(Request::Select(3))));
            tabs.push(tab(5, Some(profile), true));
            ui.apply(Update::Layout(tabs, None), w, cx);
            ui.apply(Update::Form(None), w, cx);
            ui.activate_host(profile, w, cx);
            assert!(ui.picker.is_some());
            assert_eq!(ui.filtered_sessions(cx), vec![3, 5]);
            assert!(rx.try_recv().is_err());
            ui.choose_session(5, w, cx);
            assert!(matches!(rx.try_recv(), Ok(Request::Select(5))));
        })
    });
}

#[cfg(unix)]
#[gpui::test]
fn unix_local_chat_does_not_advertise_unavailable_tools(cx: &mut TestAppContext) {
    let (view, _rx, cx) = form(cx, Library::memory());
    let (base, mock) = agent_fixture(1);
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            let tab = protocol::Tab {
                local: true,
                connection: None,
                ..ssh_fixture()
            };
            ui.apply(Update::Layout(vec![tab], Some(1)), w, cx);
            ui.apply(demo_frame(1), w, cx);
            ui.ai.config.base_url = base;
            ui.ai.config.mode = super::ai::ExecMode::Ask;
            ui.ai.prompt.update(cx, |s, cx| s.set_value("检查", w, cx));
            ui.submit_ai_prompt(w, cx);
        })
    });
    cx.run_until_parked();
    let requests = mock.join().unwrap();
    assert!(requests[0].get("tools").is_none());
    let prompt = requests[0]["messages"][0]["content"].as_str().unwrap();
    assert!(prompt.contains("本机 Shell（仅建议）"));
}

#[gpui::test]
fn global_panels_block_terminal_input_and_switch_invalidates_approval(cx: &mut TestAppContext) {
    let (view, mut rx, cx) = form(cx, Library::memory());
    let tabs = vec![
        ssh_fixture(),
        protocol::Tab {
            id: 2,
            online: true,
            local: true,
            log_file: None,
            connection: None,
        },
    ];
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.apply(Update::Layout(tabs.clone(), Some(1)), w, cx);
            ui.apply(demo_frame(1), w, cx);
            ui.settings = Some(super::settings::Section::Model);
            ui.input(Key::Text("not terminal text".into()), cx);
            ui.close_settings(w, cx);
            ui.queue_visible = true;
            ui.input(Key::Text("not terminal text".into()), cx);
            ui.queue_visible = false;
            let (base, _mock) = agent_fixture(1);
            ui.ai.has_key = false;
            ui.ai.config.base_url = base;
            ui.ai.config.format = super::ai::ApiFormat::ChatCompletions;
            ui.ai.config.mode = super::ai::ExecMode::Ask;
            ui.ai.prompt.update(cx, |s, cx| s.set_value("检查", w, cx));
            ui.submit_ai_prompt(w, cx);
        })
    });
    cx.run_until_parked();
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            while let Ok(req) = rx.try_recv() {
                assert!(matches!(req, Request::Key(1, Key::Resize(_))));
            }
            let pending = ui.ai.queue[0].card_id;
            let generation = ui.ai.run_id;
            ui.apply(Update::Layout(tabs, Some(2)), w, cx);
            ui.apply(demo_frame(2), w, cx);
            ui.approve_ai_tool(pending, cx);
            assert!(ui.ai.run_id > generation);
            assert!(ui.ai.queue.is_empty() && ui.ai.items.is_empty());
            assert!(rx.try_recv().is_err());
        })
    });
}

#[gpui::test]
fn split_picker_and_restored_split_do_not_retarget_input(cx: &mut TestAppContext) {
    use protocol::{Split, SplitAxis};
    let (view, mut rx, cx) = form(cx, Library::memory());
    let mut tabs: Vec<_> = (1..=4)
        .map(|id| protocol::Tab {
            id,
            online: id != 4,
            local: true,
            log_file: None,
            connection: None,
        })
        .collect();
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.apply(Update::Layout(tabs.clone(), Some(1)), w, cx);
            ui.apply(demo_frame(1), w, cx);
            ui.start_split(SplitAxis::Vertical, w, cx);
            assert_eq!(ui.filtered_sessions(cx), vec![2, 3]);
            ui.choose_session(4, w, cx);
            assert!(rx.try_recv().is_err());
            ui.choose_session(3, w, cx);
            let pair = Split {
                axis: SplitAxis::Vertical,
                first: 1,
                second: 3,
            };
            assert_eq!(ui.active, Some(1));
            assert!(matches!(rx.try_recv(),Ok(Request::SetSplit(Some(p))) if p==pair));
            ui.split = None;
            ui.apply(Update::RestoreSplit(pair), w, cx);
            ui.apply(Update::Layout(tabs.clone(), Some(2)), w, cx);
            assert_eq!(ui.split_other(), None);
            ui.apply(Update::Layout(tabs.clone(), Some(3)), w, cx);
            ui.apply(demo_frame(3), w, cx);
            assert_eq!(ui.split_other(), Some(1));
            assert_eq!(ui.split, Some(pair));
            ui.input(Key::Text("x".into()), cx);
            assert!(matches!(rx.try_recv(), Ok(Request::Key(3, Key::Text(_)))));
            tabs.retain(|t| t.id != 1);
            ui.apply(Update::Layout(tabs, Some(3)), w, cx);
            assert!(ui.split.is_none());
        })
    });
}

#[test]
fn existing_preferences_keep_appearance_and_enable_ssh_sidebar() {
    let prefs: super::settings::Preferences =
        serde_json::from_str(r#"{"font_size":18.0,"highlight":false,"list":true}"#).unwrap();
    assert!(prefs.auto_files && prefs.follow_directory && prefs.list && !prefs.highlight);
    assert_eq!(prefs.font_size, 18.);
}

#[gpui::test]
fn saved_model_menu_preserves_draft_and_separates_histories(cx: &mut TestAppContext) {
    use super::ai::{AgentItem, ApiFormat, profiles::Profiles};
    let (view, mut rx, cx) = form(cx, Library::memory());
    let dir = tempfile::tempdir().unwrap();
    cx.simulate_resize(gpui::size(gpui::px(900.), gpui::px(580.)));
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.apply(Update::Layout(vec![ssh_fixture()], Some(1)), w, cx);
            ui.apply(demo_frame(1), w, cx);
            ui.ai.profiles = Profiles::load(dir.path().to_owned()).unwrap();
            ui.toggle_ai(w, cx);
            ui.open_settings(super::settings::Section::Model, w, cx);
            ui.ai
                .base_url
                .update(cx, |s, cx| s.set_value("http://127.0.0.1:11434/v1", w, cx));
            ui.ai
                .model
                .update(cx, |s, cx| s.set_value("fixture", w, cx));
        })
    });
    cx.run_until_parked();
    click("save-model", cx);
    click("Responses", cx);
    click("save-model", cx);
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            assert_eq!(ui.ai.config.format, ApiFormat::Responses);
            assert!(!ui.ai.model_dirty(cx));
            ui.close_settings(w, cx);
            ui.ai
                .prompt
                .update(cx, |s, cx| s.set_value("未发送的草稿", w, cx));
            ui.ai.session = Some(1);
            ui.ai.items.push(AgentItem::User("原对话".into()));
            ui.ai
                .llm_history
                .push(serde_json::json!({"role":"user","content":"原对话"}));
        })
    });
    cx.run_until_parked();
    click("ai-model", cx);
    click("saved-model-1", cx);
    cx.update(|_, cx| {
        let ui = view.read(cx);
        assert_eq!(ui.ai.config.format, ApiFormat::ChatCompletions);
        assert!(ui.ai.llm_history.is_empty() && ui.ai.items.is_empty() && !ui.has_agent_history());
        assert_eq!(ui.ai.prompt.read(cx).value().as_str(), "未发送的草稿");
    });
    click("ai-model", cx);
    click("saved-model-1", cx);
    cx.update(|_, cx| assert!(view.read(cx).has_agent_history()));
    click("agent-history", cx);
    click("agent-recent-0", cx);
    cx.update(|_, cx| assert_eq!(view.read(cx).ai.llm_history[0]["content"], "原对话"));
    while let Ok(req) = rx.try_recv() {
        assert!(matches!(
            req,
            Request::Key(_, Key::Resize(_)) | Request::Browse(..)
        ))
    }
}

#[gpui::test]
fn model_settings_show_edit_state_and_revert_without_saving(cx: &mut TestAppContext) {
    use gpui::{px, size};
    let (view, mut rx, cx) = form(cx, Library::memory());
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.apply(Update::Form(None), w, cx);
            ui.open_settings(super::settings::Section::Model, w, cx);
            ui.ai
                .api_key
                .update(cx, |s, cx| s.set_value("fixture", w, cx));
        })
    });
    for (width, height) in [(1200., 760.), (900., 580.)] {
        cx.simulate_resize(size(px(width), px(height)));
        cx.run_until_parked();
        let card = cx.debug_bounds("model-connection").unwrap();
        let save = cx.debug_bounds("save-model").unwrap();
        assert!(save.right() <= card.right() && save.bottom() < px(height));
        let address = cx.debug_bounds("接口地址").unwrap();
        assert!(
            address.size.height >= px(50.)
                && address.bottom() < cx.debug_bounds("key-draft").unwrap().top()
        );
        assert!(
            cx.debug_bounds("接口地址").unwrap().bottom()
                < cx.debug_bounds("模型 ID").unwrap().top()
                && cx.debug_bounds("模型 ID").unwrap().right()
                    < cx.debug_bounds("fetch-models").unwrap().left()
                && cx.debug_bounds("Responses").unwrap().right() <= card.right()
        );
        assert!(cx.debug_bounds("key-draft").is_some() && cx.debug_bounds("model-dirty").is_some());
        assert!(
            cx.debug_bounds("仅建议").unwrap().right()
                < cx.debug_bounds("请求审查").unwrap().left()
        );
        assert!(
            cx.debug_bounds("请求审查").unwrap().right()
                < cx.debug_bounds("自动执行").unwrap().left()
        );
        assert!(cx.debug_bounds("自动执行").unwrap().right() <= card.right());
        assert!(cx.debug_bounds("内置自动").is_none());
    }
    for (label, format) in [
        ("Responses", super::ai::ApiFormat::Responses),
        ("Chat Completions", super::ai::ApiFormat::ChatCompletions),
    ] {
        let pos = cx.debug_bounds(label).unwrap().center();
        cx.simulate_click(pos, Default::default());
        cx.run_until_parked();
        cx.update(|_, cx| assert_eq!(view.read(cx).ai.format, format));
    }
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.ai.base_url.update(cx, |s, cx| {
                s.set_value("https://example.invalid/proxy/v1/responses", w, cx)
            });
        })
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let ai = &view.read(cx).ai;
        assert_eq!(ai.format, super::ai::ApiFormat::Responses);
        assert!(
            ai.api_key.read(cx).value().is_empty(),
            "draft key followed the new address"
        );
    });
    let pos = cx.debug_bounds("revert-model").unwrap().center();
    cx.simulate_click(pos, Default::default());
    cx.run_until_parked();
    cx.update(|_, cx| assert!(!view.read(cx).ai.model_dirty(cx)));
    assert!(rx.try_recv().is_err());
}

#[gpui::test]
fn settings_cannot_silently_discard_model_draft(cx: &mut TestAppContext) {
    use super::settings::Section;
    let (view, mut rx, cx) = form(cx, Library::memory());
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.apply(Update::Form(None), w, cx);
            ui.open_settings(Section::Appearance, w, cx);
            ui.ai
                .model
                .update(cx, |s, cx| s.set_value("unsaved-local-model", w, cx));
            ui.close_settings(w, cx);
            assert!(ui.discard_model && matches!(ui.settings, Some(Section::Model)));
            let model = ui.ai.config.model.clone();
            ui.ai.model.update(cx, |s, cx| s.set_value(model, w, cx));
            ui.close_settings(w, cx);
            assert!(ui.settings.is_none() && matches!(ui.page, Page::Form));
            assert!(rx.try_recv().is_err());
        })
    });
}

#[test]
fn keyboard_selection_follows_ids_not_positions() {
    use super::tabs::search_index;
    assert_eq!(search_index::<i64>(&[], None, true), None);
    assert_eq!(search_index(&[6, 2, 9], None, false), Some(2));
    assert_eq!(search_index(&[6, 2, 9], Some(2), false), Some(0));
    assert_eq!(search_index(&[6, 2, 9], Some(9), true), Some(2));
    assert_eq!(search_index(&[6, 2, 9], Some(17), true), Some(0));
}

#[gpui::test]
fn drag_files_checks_destination_before_sending(cx: &mut TestAppContext) {
    use gpui::{MouseButton, point, px, size};
    use protocol::files::{Entry, Folder, Side};
    let (view, mut rx, cx) = form(cx, Library::memory());
    cx.simulate_resize(size(px(1200.), px(760.)));
    let click = |name: &'static str, cx: &mut VisualTestContext| {
        let pos = cx.debug_bounds(name).unwrap().center();
        cx.simulate_click(pos, Default::default());
        cx.run_until_parked();
    };
    let drag = |name: &'static str, dest, cx: &mut VisualTestContext| {
        let from = cx.debug_bounds(name).unwrap().center();
        cx.simulate_mouse_down(from, MouseButton::Left, Default::default());
        for to in [from + point(px(12.), px(0.)), dest] {
            cx.simulate_mouse_move(to, MouseButton::Left, Default::default());
            cx.run_until_parked();
        }
        cx.simulate_mouse_up(dest, MouseButton::Left, Default::default());
        cx.run_until_parked();
    };
    let listing = |b: protocol::files::Browse, path: &str, cx: &mut VisualTestContext| {
        let folder = Folder {
            path: path.into(),
            entries: vec![
                Entry {
                    modified: Some(1760000000),
                    uid: Some(1000),
                    gid: Some(1000),
                    mode: Some(0o644),
                    name: "测试 1.txt".into(),
                    dir: false,
                    size: 123,
                },
                Entry {
                    modified: Some(1760000000),
                    uid: Some(1000),
                    gid: Some(1000),
                    mode: Some(0o644),
                    name: "目标".into(),
                    dir: true,
                    size: 0,
                },
                Entry {
                    modified: Some(1760000000),
                    uid: Some(1000),
                    gid: Some(1000),
                    mode: Some(0o644),
                    name: "第二份.txt".into(),
                    dir: false,
                    size: 44,
                },
                Entry {
                    modified: Some(1760000000),
                    uid: Some(1000),
                    gid: Some(1000),
                    mode: Some(0o644),
                    name: ".last.log".into(),
                    dir: false,
                    size: 15,
                },
            ],
        };
        cx.update(|w, cx| {
            view.update(cx, |ui, cx| {
                ui.apply(Update::Folder(1, b.ticket, b.side, Ok(folder)), w, cx)
            })
        });
        cx.run_until_parked();
    };
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.apply(Update::Layout(vec![ssh_fixture()], Some(1)), w, cx);
            ui.apply(demo_frame(1), w, cx);
            ui.toggle_files(w, cx);
        })
    });
    let Request::Browse(_, b) = rx.try_recv().unwrap() else {
        panic!()
    };
    listing(b, "/opt/app", cx);
    assert!(matches!(rx.try_recv(), Ok(Request::Key(1, Key::Resize(_)))));
    let splitter = cx.debug_bounds("file-divider").unwrap().center();
    drag("file-divider", splitter + point(px(80.), px(0.)), cx);
    assert!(cx.debug_bounds("file-divider").unwrap().center().x > splitter.x + px(60.));
    assert!(matches!(rx.try_recv(), Ok(Request::Key(1, Key::Resize(_)))));
    while let Ok(req) = rx.try_recv() {
        assert!(matches!(req, Request::Key(1, Key::Resize(_))))
    }
    for (button, path) in [
        ("crumb-1-1", "/opt"),
        ("back-1", "/opt/app"),
        ("forward-1", "/opt"),
    ] {
        click(button, cx);
        let Request::Browse(_, b) = rx.try_recv().unwrap() else {
            panic!()
        };
        assert_eq!(b.path, path);
        listing(b, path, cx);
    }
    use protocol::files::FolderAction;
    let pos = cx.debug_bounds("file-1-1").unwrap().center();
    cx.simulate_mouse_down(pos, MouseButton::Right, Default::default());
    cx.simulate_mouse_up(pos, MouseButton::Right, Default::default());
    cx.run_until_parked();
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    let Request::Browse(_, b) = rx.try_recv().expect("right-click > open folder") else {
        panic!()
    };
    assert_eq!(b.path, "/opt/目标");
    listing(b, "/opt/目标", cx);
    click("back-1", cx);
    let Request::Browse(_, b) = rx.try_recv().unwrap() else {
        panic!()
    };
    assert_eq!(b.path, "/opt");
    listing(b, "/opt", cx);

    click("file-1-0", cx);
    cx.simulate_keystrokes("ctrl-shift-c");
    assert_eq!(
        cx.read_from_clipboard().unwrap().text().unwrap(),
        "/opt/测试 1.txt"
    );
    cx.simulate_keystrokes("f2 ctrl-a a b c enter");
    cx.run_until_parked();
    let Request::Browse(_, b) = rx.try_recv().expect("rename") else {
        panic!()
    };
    assert!(
        matches!(&b.action, Some(FolderAction::Rename { name, new_name, dir: false }) if name == "测试 1.txt" && new_name == "abc")
    );
    listing(b, "/opt", cx);
    click("file-1-1", cx);
    cx.simulate_keystrokes("delete enter escape");
    cx.run_until_parked();
    assert!(rx.try_recv().is_err(), "delete needs explicit confirmation");
    cx.simulate_keystrokes("delete");
    cx.run_until_parked();
    click("apply-action-1", cx);
    let Request::Browse(_, b) = rx.try_recv().expect("delete after confirmation") else {
        panic!()
    };
    assert!(
        matches!(&b.action, Some(FolderAction::Delete(items)) if items.len()==1 && items[0].dir && items[0].name=="目标")
    );
    listing(b, "/opt", cx);
    click("file-1-0", cx);
    click("file-actions", cx);
    cx.simulate_keystrokes("up up enter");
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-a 8 8 8 enter");
    cx.run_until_parked();
    assert!(rx.try_recv().is_err(), "invalid mode must not be sent");
    cx.simulate_keystrokes("ctrl-a 6 4 0 enter");
    cx.run_until_parked();
    let Request::Browse(_, b) = rx.try_recv().expect("permissions from toolbar menu") else {
        panic!()
    };
    assert!(
        matches!(&b.action, Some(FolderAction::Permissions { items, recursive:false, mode: 0o640 }) if items.len()==1 && items[0].name == "测试 1.txt")
    );
    listing(b, "/opt", cx);
    let modified = |id: &'static str, control, shift, cx: &mut VisualTestContext| {
        let pos = cx.debug_bounds(id).unwrap().center();
        cx.simulate_click(
            pos,
            gpui::Modifiers {
                control,
                shift,
                ..Default::default()
            },
        );
        cx.run_until_parked();
    };
    click("file-1-0", cx);
    modified("file-1-2", true, false, cx);
    cx.simulate_keystrokes("f2");
    cx.run_until_parked();
    assert!(cx.debug_bounds("rename-preview").is_some());
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let Request::Browse(_, b) = rx.try_recv().expect("batch rename") else {
        panic!()
    };
    assert!(
        matches!(&b.action,Some(FolderAction::BatchRename{items,pattern}) if items.len()==2 && pattern=="{name}-{n}{ext}")
    );
    listing(b, "/opt", cx);
    click("file-1-1", cx);
    modified("file-1-2", true, false, cx);
    click("file-actions", cx);
    cx.simulate_keystrokes("up up enter");
    cx.run_until_parked();
    click("permission-0-2", cx);
    click("recursive-mode", cx);
    click("apply-action-1", cx);
    let Request::Browse(_, b) = rx.try_recv().expect("permission matrix") else {
        panic!()
    };
    assert!(
        matches!(&b.action,Some(FolderAction::Permissions{items,mode:0o744,recursive:true}) if items.len()==2)
    );
    listing(b, "/opt", cx);
    click("file-1-1", cx);
    click("file-actions", cx);
    cx.simulate_keystrokes("up up up up enter");
    cx.run_until_parked();
    click("archive-format-2", cx);
    click("apply-action-1", cx);
    let Request::Browse(_, b) = rx.try_recv().expect("archive") else {
        panic!()
    };
    assert!(
        matches!(&b.action,Some(FolderAction::Pack{items,name}) if items.len()==1 && name=="目标.tar.gz")
    );
    listing(b, "/opt", cx);
    for cut in [false, true] {
        click("file-1-0", cx);
        modified("file-1-2", true, false, cx);
        cx.simulate_keystrokes(if cut { "ctrl-x" } else { "ctrl-c" });
        cx.run_until_parked();
        assert!(cx.debug_bounds("paste-here").is_some());
        assert!(
            rx.try_recv().is_err(),
            "copy and cut must not modify the source"
        );
        click("file-1-1", cx);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let Request::Browse(_, b) = rx.try_recv().unwrap() else {
            panic!()
        };
        assert_eq!(b.path, "/opt/目标");
        listing(b, "/opt/目标", cx);
        if cut {
            click("paste-here", cx);
        } else {
            cx.simulate_keystrokes("ctrl-v");
            cx.run_until_parked();
        }
        let Request::Browse(_, b) = rx.try_recv().expect("paste to current directory") else {
            panic!()
        };
        assert_eq!(b.path, "/opt/目标");
        assert!(
            matches!(&b.action, Some(FolderAction::Paste {source,items,cut: moving}) if *moving==cut && source=="/opt" && items.len()==2 && items[1].name=="第二份.txt")
        );
        listing(b, "/opt/目标", cx);
        click("back-1", cx);
        let Request::Browse(_, b) = rx.try_recv().unwrap() else {
            panic!()
        };
        listing(b, "/opt", cx);
    }
    click("file-1-0", cx);
    modified("file-1-1", true, false, cx);
    cx.simulate_keystrokes("delete");
    cx.run_until_parked();
    assert!(rx.try_recv().is_err());
    assert!(cx.debug_bounds("delete-confirmation").is_some());
    click("cancel-delete", cx);
    assert!(cx.debug_bounds("delete-confirmation").is_none());
    assert!(rx.try_recv().is_err());
    cx.simulate_keystrokes("delete");
    cx.run_until_parked();
    click("apply-action-1", cx);
    assert!(cx.debug_bounds("folder-busy-1").is_some());
    assert!(cx.debug_bounds("file-1-0").is_some());
    let Request::Browse(_, b) = rx.try_recv().unwrap() else {
        panic!()
    };
    assert!(
        matches!(&b.action, Some(FolderAction::Delete(items)) if items.len()==2 && items[1].dir)
    );
    listing(b, "/opt", cx);
    click("search-files-1", cx);
    cx.simulate_keystrokes("t x t");
    cx.run_until_parked();
    click("file-1-0", cx);
    cx.simulate_keystrokes("ctrl-a");
    cx.run_until_parked();
    assert!(cx.debug_bounds("selected-1-2").is_some());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("selected-1-0").is_some());
    click("search-files-1", cx);
    click("file-1-0", cx);
    cx.simulate_keystrokes("ctrl-a");
    cx.run_until_parked();
    assert!(
        rx.try_recv().is_err(),
        "file shortcuts must not reach the shell"
    );
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("测试 单文件.txt");
    std::fs::write(&file, b"fixture").unwrap();
    cx.update(|_, cx| {
        view.update(cx, |ui, cx| {
            for invalid in [
                vec![file.clone(), file.clone()],
                vec![temp.path().join("missing")],
            ] {
                ui.local_choice(1, "/opt".into(), None, &invalid, cx);
                assert!(ui.proposed.is_none());
            }
            let other = temp.path().join("第二份.log");
            std::fs::write(&other, b"mock").unwrap();
            ui.local_choice(
                1,
                "/opt".into(),
                None,
                &[file, other, temp.path().to_owned()],
                cx,
            );
            let (_, plans, overwrite) = ui.proposed.as_ref().unwrap();
            assert_eq!(plans.len(), 3);
            assert!(plans[2].dir);
            assert_eq!(plans[1].name, "第二份.log");
            let plan = &plans[0];
            assert_eq!(plan.name, "测试 单文件.txt");
            assert_eq!(plan.remote, "/opt");
            assert!(!overwrite);
        })
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("terminal-viewport").is_some());
    assert!(rx.try_recv().is_err());
    click("back", cx);
    click("file-transfer", cx);
    let Request::Browse(_, b) = rx.try_recv().unwrap() else {
        panic!()
    };
    listing(b, r"C:\data", cx);
    let check_download = |expected: &[&str], cx: &mut VisualTestContext| {
        click("send-1", cx);
        cx.update(|_, cx| {
            let (_, plans, overwrite) = view
                .read(cx)
                .proposed
                .as_ref()
                .expect("multi-file confirmation");
            assert!(!overwrite);
            assert_eq!(
                plans.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
                expected
            );
        });
        click("back", cx);
    };
    check_download(&["测试 1.txt", "目标", "第二份.txt", ".last.log"], cx);
    click("file-1-0", cx);
    modified("file-1-3", true, false, cx);
    check_download(&["测试 1.txt", ".last.log"], cx);
    modified("file-1-3", true, false, cx);
    check_download(&["测试 1.txt"], cx);
    click("file-0-0", cx);
    modified("file-0-2", false, true, cx);
    drag(
        "file-0-0",
        cx.debug_bounds("file-1-1").unwrap().center(),
        cx,
    );
    cx.update(|_, cx| {
        let (_, plans, overwrite) = view.read(cx).proposed.as_ref().unwrap();
        let plan = &plans[0];
        assert_eq!(plans.len(), 3);
        assert!(plans[1].dir);
        assert_eq!(plans[2].name, "第二份.txt");
        assert_eq!(plans[1].remote, "/opt/目标");
        assert_eq!(plan.remote, "/opt/目标");
        assert!(plan.from == Side::Local);
        assert!(!overwrite);
    });
    assert!(rx.try_recv().is_err());
    assert!(cx.debug_bounds("file-pane-1").is_some());
    click("back", cx);
    let divider = cx.debug_bounds("file-divider").unwrap().center();
    drag("file-divider", divider + point(px(72.), px(0.)), cx);
    let divider = cx.debug_bounds("file-divider").unwrap();
    let swap = cx.debug_bounds("swap-files").unwrap();
    assert!(divider.center().x > px(650.));
    assert!((f32::from(swap.center().x - divider.center().x)).abs() < 1.);
    assert_eq!(swap.top(), divider.top());
    click("swap-files", cx);
    assert_eq!(cx.debug_bounds("file-divider").unwrap(), divider);
    assert!(
        cx.debug_bounds("file-pane-0").unwrap().right()
            < cx.debug_bounds("file-pane-1").unwrap().left()
    );
    click("file-1-0", cx);
    modified("file-1-2", false, true, cx);
    drag(
        "file-1-0",
        cx.debug_bounds("file-pane-0").unwrap().center(),
        cx,
    );
    assert!(rx.try_recv().is_err());
    click("conflict-2", cx);
    cx.update(|_, cx| {
        let (_, plans, _) = view.read(cx).proposed.as_ref().unwrap();
        assert!(
            plans
                .iter()
                .all(|p| p.options.conflict == protocol::files::Conflict::Replace
                    && p.options.merge == p.dir)
        );
    });
    assert!(rx.try_recv().is_err());
    click("conflict-3", cx);
    click("merge-folders", cx);
    cx.update(|_, cx| {
        let (_, plans, _) = view.read(cx).proposed.as_ref().unwrap();
        assert!(
            plans
                .iter()
                .all(|p| p.options.merge
                    && p.options.conflict == protocol::files::Conflict::KeepBoth)
        );
    });
    click("send-file", cx);
    let Request::Transfer(1, plan, false) = rx.try_recv().unwrap() else {
        panic!()
    };
    assert!(plan.from == Side::Remote);
    assert_eq!(plan.local, r"C:\data");
    assert_eq!(plan.remote, "/opt");
    assert!(
        matches!(rx.try_recv(),Ok(Request::Transfer(1,folder,false)) if folder.dir && folder.name=="目标")
    );
    assert!(
        matches!(rx.try_recv(),Ok(Request::Transfer(1,second,false)) if second.name=="第二份.txt" && second.from==Side::Remote)
    );
    assert!(rx.try_recv().is_err());
    click("file-view-1", cx);
    cx.simulate_keystrokes("down down down enter");
    cx.run_until_parked();
    click("file-1-0", cx);
    cx.simulate_keystrokes("ctrl-a");
    cx.run_until_parked();
    check_download(&["目标", ".last.log", "第二份.txt", "测试 1.txt"], cx);
    click("file-1-0", cx);
    cx.simulate_keystrokes("ctrl-h ctrl-a");
    cx.run_until_parked();
    check_download(&["目标", "第二份.txt", "测试 1.txt"], cx);
    click("file-1-0", cx);
    modified("file-1-3", false, true, cx);
    check_download(&["目标", "第二份.txt", "测试 1.txt"], cx);
    click("file-view-1", cx);
    cx.simulate_keystrokes("up up enter");
    cx.run_until_parked();
    assert_eq!(cx.debug_bounds("file-1-0").unwrap().size.height, px(44.));
    let done = protocol::files::Transfer {
        resumable: false,
        skipped: 0,
        id: 1,
        session: 1,
        plan,
        target: ssh_fixture().connection.unwrap().target,
        total: 123,
        bytes: 123,
        speed: 0,
        state: protocol::files::State::Done,
    };
    let mut second = done.clone();
    second.id = 2;
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.apply(Update::Transfers(vec![done.clone()]), w, cx)
        })
    });
    let Request::Browse(1, b) = rx.try_recv().unwrap() else {
        panic!()
    };
    assert!(b.side == Side::Local && b.path == r"C:\data");
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.apply(Update::Transfers(vec![done, second]), w, cx)
        })
    });
    assert!(
        rx.try_recv().is_err(),
        "no parallel reloads of the same pane"
    );
    listing(b, r"C:\data", cx);
    let Request::Browse(1, b) = rx
        .try_recv()
        .expect("refresh a second completion during the pending read")
    else {
        panic!()
    };
    assert!(b.side == Side::Local && b.path == r"C:\data");
    listing(b, r"C:\data", cx);
    assert!(rx.try_recv().is_err());
}

#[gpui::test]
fn relay_targets_the_selected_tab_and_refreshes_after_return(cx: &mut TestAppContext) {
    use protocol::files::*;
    let (view, mut rx, cx) = form(cx, Library::memory());
    let mut other = ssh_fixture();
    other.id = 2;
    other.connection.as_mut().unwrap().target.host = "receiver.invalid".into();
    let tabs = vec![ssh_fixture(), other];
    for (id, path) in [(2, "/inbox"), (1, "/src")] {
        cx.update(|w, cx| {
            view.update(cx, |ui, cx| {
                ui.apply(Update::Layout(tabs.clone(), Some(id)), w, cx);
                ui.apply(demo_frame(id), w, cx);
                ui.toggle_files(w, cx);
                let Request::Browse(_, b) = rx.try_recv().unwrap() else {
                    panic!()
                };
                let folder = Folder {
                    path: path.into(),
                    entries: vec![Entry {
                        modified: None,
                        uid: None,
                        gid: None,
                        name: "item.zip".into(),
                        mode: Some(0o644),
                        dir: false,
                        size: 15,
                    }],
                };
                ui.apply(Update::Folder(id, b.ticket, b.side, Ok(folder)), w, cx);
            })
        });
        cx.run_until_parked();
        while let Ok(req) = rx.try_recv() {
            assert!(matches!(req, Request::Key(_, Key::Resize(_))));
        }
    }
    let click = |name: &'static str, cx: &mut VisualTestContext| {
        let pos = cx.debug_bounds(name).unwrap().center();
        cx.simulate_click(pos, Default::default());
        cx.run_until_parked();
    };
    click("file-1-0", cx);
    click("file-actions", cx);
    cx.simulate_keystrokes("up right down enter");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let (_, plans, _) = view
            .read(cx)
            .proposed
            .as_ref()
            .expect("send to second session");
        assert_eq!(plans[0].options.peer, Some(2));
        assert_eq!(plans[0].local, "/inbox");
    });
    // A stale confirmation must not send to a changed receiver.
    cx.update(|_, cx| {
        view.update(cx, |ui, cx| {
            let proposal = ui.proposed.clone();
            ui.proposed.as_mut().unwrap().1[0].local = "/previous".into();
            ui.submit_transfer(cx);
            assert!(ui.error.is_some() && rx.try_recv().is_err());
            ui.error = None;
            ui.queue_visible = false;
            ui.proposed = proposal;
        })
    });
    click("send-file", cx);
    let Request::Transfer(1, plan, false) = rx.try_recv().unwrap() else {
        panic!()
    };
    assert_eq!(plan.remote, "/src");
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            let target = tabs[0].connection.as_ref().unwrap().target.clone();
            ui.apply(
                Update::Transfers(vec![Transfer {
                    id: 1,
                    session: 1,
                    plan,
                    target,
                    total: 15,
                    bytes: 15,
                    speed: 0,
                    resumable: false,
                    skipped: 0,
                    state: State::Done,
                }]),
                w,
                cx,
            );
            assert!(rx.try_recv().is_err());
            ui.apply(Update::Layout(tabs, Some(2)), w, cx);
            ui.apply(demo_frame(2), w, cx);
            ui.sync_remote_directory(2, w, cx);
            assert!(matches!(rx.try_recv(),Ok(Request::Browse(2,b)) if b.path=="/inbox"));
        })
    });
}

#[gpui::test]
fn fetch_and_choose_a_model_without_sending_another_endpoints_key(cx: &mut TestAppContext) {
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let mock = std::thread::spawn(move || {
        for with_draft in [false, true] {
            let (mut stream, _) = listener.accept().unwrap();
            let headers = BufReader::new(&stream)
                .lines()
                .map(Result::unwrap)
                .take_while(|l| !l.is_empty())
                .collect::<Vec<_>>();
            assert!(headers[0].starts_with("GET /v1/models "));
            let auth = headers
                .iter()
                .find(|line| line.to_ascii_lowercase().starts_with("authorization:"));
            if with_draft {
                assert!(auth.is_some_and(|line| {
                    line.eq_ignore_ascii_case("authorization: bearer fixture-key")
                }));
            } else {
                assert!(auth.is_none(), "the other endpoint's key leaked");
            }
            let body = r#"{"data":[{"id":"test-b"},{"id":"test-a"}]}"#;
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    let dir = tempfile::tempdir().unwrap();
    let (view, mut rx, cx) = form(cx, Library::memory());
    cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(760.)));
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.apply(Update::Form(None), w, cx);
            ui.open_settings(super::settings::Section::Model, w, cx);
            ui.ai.profiles = super::ai::profiles::Profiles::load(dir.path().to_owned()).unwrap();
            ui.ai
                .base_url
                .update(cx, |s, cx| s.set_value("https://example.invalid/v1", w, cx));
            ui.ai
                .api_key
                .update(cx, |s, cx| s.set_value("saved-fixture", w, cx));
            ui.save_ai_settings(w, cx);
            assert!(ui.ai.has_key && !ui.ai.model_dirty(cx));
            ui.ai
                .api_key
                .update(cx, |s, cx| s.set_value("unsaved-old-key", w, cx));
        })
    });
    cx.run_until_parked();
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.ai.base_url.update(cx, |s, cx| s.set_value(base, w, cx));
            ui.ai.model.update(cx, |s, cx| s.set_value("", w, cx));
        })
    });
    cx.run_until_parked();
    let initial = cx.debug_bounds("model-connection").unwrap().size.height;
    click("fetch-models", cx);
    assert!(cx.debug_bounds("model-option-1").is_some());
    cx.update(|w, cx| {
        view.update(cx, |ui, cx| {
            ui.ai
                .api_key
                .update(cx, |s, cx| s.set_value("fixture-key", w, cx));
        })
    });
    cx.run_until_parked();
    click("fetch-models", cx);
    click("model-option-1", cx);
    mock.join().unwrap();
    assert_eq!(
        cx.debug_bounds("model-connection").unwrap().size.height,
        initial
    );
    cx.update(|_, cx| {
        let ai = &view.read(cx).ai;
        assert_eq!(ai.model.read(cx).value().as_ref(), "test-b");
        assert!(ai.model_dirty(cx));
        assert_eq!(ai.config.base_url, "https://example.invalid/v1");
    });
    assert!(rx.try_recv().is_err());
}

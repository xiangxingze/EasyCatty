//! GPUI uses an in-memory test window. No OS input, network, shell or saved profiles.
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
fn reopened_library_requires_verified_target_and_explicit_use(cx: &mut TestAppContext) {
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
                ui.authenticate(true, cx).unwrap();
                match rx.try_recv().unwrap() {
                    Request::Authenticate(Credential::Password(value)) => {
                        assert!(id == 1 && value == "test-value")
                    }
                    Request::Authenticate(Credential::EncryptedKey { path, passphrase }) => {
                        assert!(id == 2 && path == key_path && passphrase == "test-value")
                    }
                    _ => panic!("wrong request"),
                }
            }
            ui.apply(Update::Form(None), w, cx);
            let h = ui.book.library().unwrap().hosts().unwrap().remove(0);
            ui.book
                .library()
                .unwrap()
                .store_secret(&h, Some(b"damaged"))
                .unwrap();
            ui.select_host(h.id, w, cx);
            ui.apply(Update::Password, w, cx);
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
            ui.toggle_files(w, cx);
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
            ui.propose(Side::Local, "测试 1".into(), cx);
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
            ui.propose(Side::Local, "测试 1".into(), cx);
            assert!(rx.try_recv().is_err());
            ui.submit_transfer(cx);
            let Request::Transfer(1, plan, false) = rx.try_recv().unwrap() else {
                panic!()
            };
            assert!(plan.name == "测试 1" && plan.local == "local" && plan.remote == "/data");
            let task = Transfer {
                id: 6,
                session: 1,
                target,
                plan,
                total: 0,
                bytes: 0,
                speed: 0,
                state: State::Failed(Problem::Exists),
            };
            ui.apply(Update::Transfers(vec![task]), w, cx);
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
            ui.start_split(crate::terminal::SplitAxis::Horizontal, cx);
            assert_eq!(ui.split_other(), Some(2));
            assert!(matches!(rx.try_recv(), Ok(Request::Watch(Some(2)))));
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
fn agent_exec_modes_auto_and_ask_flow(cx: &mut TestAppContext) {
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
            // Ensure deterministic offline-ops-plan mode regardless of host environment.
            ui.ai.has_key = false;
            ui.ai.config.base_url = "https://api.openai.com/v1".into();
            ui.ai.config.mode = crate::ai::ExecMode::Auto;

            // Auto mode executes read-only checks immediately and stores real output.
            ui.send_ai_prompt(Some("执行主机健康巡检"), cx);
            let Request::ExecCommand(1, ticket1, cmd1) = rx.try_recv().unwrap() else {
                panic!("expected ExecCommand in Auto mode");
            };
            assert!(!cmd1.is_empty());
            ui.apply(
                Update::CommandResult(
                    1,
                    ticket1,
                    Ok(protocol::ExecResult {
                        stdout: "CSName : LAB-PC\n".into(),
                        stderr: String::new(),
                        exit_code: Some(0),
                        truncated: false,
                    }),
                ),
                w,
                cx,
            );
            let first_card = ui
                .ai
                .items
                .iter()
                .find_map(|i| match i {
                    crate::ai::AgentItem::Tool(c) => Some(c),
                    _ => None,
                })
                .unwrap();
            assert_eq!(first_card.status, crate::ai::ToolStatus::Done);
            assert!(first_card.stdout.contains("LAB-PC"));

            // Drain any queued second step in Auto mode, then verify Ask mode approval/rejection.
            ui.stop_ai_run(cx);
            while rx.try_recv().is_ok() {}
            ui.clear_ai_chat(cx);
            ui.ai.config.mode = crate::ai::ExecMode::Ask;
            ui.send_ai_prompt(Some("排查监听端口与进程"), cx);
            assert!(rx.try_recv().is_err(), "Ask mode must wait for approval");
            let card_ids: Vec<u64> = ui
                .ai
                .items
                .iter()
                .filter_map(|i| match i {
                    crate::ai::AgentItem::Tool(c) => Some(c.id),
                    _ => None,
                })
                .collect();
            assert!(card_ids.len() >= 2);
            ui.approve_ai_tool(card_ids[0], cx);
            let Request::ExecCommand(1, ticket2, _) = rx.try_recv().unwrap() else {
                panic!("expected ExecCommand after approve_ai_tool");
            };
            ui.apply(
                Update::CommandResult(
                    1,
                    ticket2,
                    Ok(protocol::ExecResult {
                        stdout: "LocalPort 8080\n".into(),
                        stderr: String::new(),
                        exit_code: Some(0),
                        truncated: false,
                    }),
                ),
                w,
                cx,
            );
            // Second tool stays PendingApproval in Ask mode until explicitly rejected.
            assert!(rx.try_recv().is_err());
            ui.reject_ai_tool(card_ids[1], cx);
            let second = ui
                .ai
                .items
                .iter()
                .find_map(|i| match i {
                    crate::ai::AgentItem::Tool(c) if c.id == card_ids[1] => Some(c),
                    _ => None,
                })
                .unwrap();
            assert_eq!(second.status, crate::ai::ToolStatus::Rejected);
        });
    });
}

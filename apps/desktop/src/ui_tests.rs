//! GPUI uses an in-memory test window. No OS input, network, shell or saved profiles.
use super::{EasyCatty, Page, Request, Root, Screen, Update, mpsc};
use gpui::{AppContext, EntityInputHandler, TestAppContext, VisualTestContext};
use protocol::{Direction, Input as Key, Size};

fn form(
    cx: &mut TestAppContext,
) -> (
    gpui::Entity<EasyCatty>,
    mpsc::Receiver<Request>,
    &mut VisualTestContext,
) {
    cx.update(super::init);
    let (tx, rx) = mpsc::channel(32);
    let mut view = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let ui = cx.new(|cx| {
            EasyCatty::with_requests(tx, Ok(super::library::Library::memory()), window, cx)
        });
        view = Some(ui.clone());
        Root::new(ui, window, cx)
    });
    (view.unwrap(), rx, cx)
}

#[gpui::test]
fn terminal_focus_composition_and_key_routing(cx: &mut TestAppContext) {
    let (view, mut rx, cx) = form(cx);
    let apply = |update, cx: &mut VisualTestContext| {
        cx.update(|w, cx| view.update(cx, |ui, cx| ui.apply(update, w, cx)));
        cx.run_until_parked();
    };
    apply(Update::Form(None), cx);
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
        Update::Frame(Screen {
            size: Size::INITIAL,
            lines: vec![],
            spans: vec![],
            cursor: Some((0, 0)),
            demo: false,
        }),
        cx,
    );
    assert!(matches!(rx.try_recv(), Ok(Request::Key(Key::Resize(_)))));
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
    while let Ok(Request::Key(key)) = rx.try_recv() {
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
    let (view, mut rx, cx) = form(cx);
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

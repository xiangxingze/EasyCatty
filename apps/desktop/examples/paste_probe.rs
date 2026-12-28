//! Headless desktop for the opt-in --paste test. No access to the Windows clipboard.
#[allow(dead_code, unused_attributes)]
#[path = "../src/main.rs"]
mod app;
use app::{library, vault};
use gpui::{AppContext, ClipboardItem, TestAppContext};
use gpui_component::Root;
use std::{env, thread::sleep, time::Duration};

fn main() {
    let pid = env::args().nth(1).unwrap().parse().unwrap();
    assert!(env::var("EC_FIXTURE").is_ok());
    protocol::pipe::verify_host_image(pid).unwrap();
    assert_eq!(
        env::current_dir().unwrap(),
        env::current_exe().unwrap().parent().unwrap()
    );
    assert_eq!(
        env::current_dir().unwrap(),
        std::path::PathBuf::from(env::var_os("LOCALAPPDATA").unwrap())
    );
    let mut cx = TestAppContext::single();
    cx.update(app::init);
    let (_, cx) = cx.add_window_view(|w, cx| {
        let view = cx.new(|cx| app::EasyCatty::new(pid, w, cx));
        Root::new(view, w, cx)
    });
    for _ in 0..400 {
        cx.run_until_parked();
        if cx.debug_bounds("terminal-viewport").is_some() {
            break;
        }
        sleep(Duration::from_millis(10));
    }
    assert!(cx.debug_bounds("terminal-viewport").is_some());
    cx.write_to_clipboard(ClipboardItem::new_string("cancel\r\nthis".into()));
    cx.simulate_keystrokes("ctrl-v");
    assert!(cx.debug_bounds("paste-preview").is_some());
    cx.simulate_keystrokes("escape");
    assert!(cx.debug_bounds("paste-preview").is_none());
    cx.write_to_clipboard(ClipboardItem::new_string("single-line".into()));
    cx.simulate_keystrokes("ctrl-shift-v");
    for _ in 0..25 {
        cx.run_until_parked();
        sleep(Duration::from_millis(10));
    }
}

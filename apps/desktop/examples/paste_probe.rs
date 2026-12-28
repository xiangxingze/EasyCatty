//! Headless desktop for the opt-in --paste and --daily tests. No access to the Windows clipboard.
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
    if env::var("EC_TEST_RECOVERY").as_deref() == Ok("yes") {
        return recovery(cx);
    }
    if env::var("EC_DAILY").as_deref() == Ok("yes") {
        return daily(cx);
    }
    wait(cx, "terminal-viewport");
    cx.write_to_clipboard(ClipboardItem::new_string("cancel\r\nthis".into()));
    cx.simulate_keystrokes("ctrl-v");
    assert!(cx.debug_bounds("paste-preview").is_some());
    cx.simulate_keystrokes("escape");
    // GPUI may retain bounds from earlier frames. The next paste reaching the
    // server exactly once proves the modal closed; the unit test checks UI state.
    cx.write_to_clipboard(ClipboardItem::new_string("single-line".into()));
    cx.simulate_keystrokes("ctrl-shift-v");
    for _ in 0..25 {
        cx.run_until_parked();
        sleep(Duration::from_millis(10));
    }
}

// Exercise the rendered controls, not a second implementation of the workflow.
fn wait(cx: &mut gpui::VisualTestContext, id: &'static str) -> gpui::Bounds<gpui::Pixels> {
    for _ in 0..500 {
        cx.run_until_parked();
        if let Some(b) = cx.debug_bounds(id) {
            return b;
        }
        sleep(Duration::from_millis(10));
    }
    panic!("control not ready: {id}")
}
fn click(cx: &mut gpui::VisualTestContext, id: &'static str) {
    let bounds = wait(cx, id);
    cx.simulate_click(bounds.center(), Default::default());
    cx.run_until_parked();
}
fn fill(cx: &mut gpui::VisualTestContext, id: &'static str, value: String) {
    let bounds = wait(cx, id);
    cx.simulate_click(
        gpui::point(bounds.center().x, bounds.bottom() - gpui::px(14.)),
        Default::default(),
    );
    cx.write_to_clipboard(ClipboardItem::new_string(value));
    cx.simulate_keystrokes("ctrl-a ctrl-v");
}
fn daily(cx: &mut gpui::VisualTestContext) {
    use std::fs;
    let dir = env::current_dir().unwrap();
    if dir.join("detached").exists() {
        wait(cx, "tab-1");
        wait(cx, "tab-2");
        click(cx, "queue");
        wait(cx, "task-Done");
        click(cx, "back");
        let local = fs::read(dir.join("local").join("测试 文件")).unwrap();
        assert!(local == fs::read(dir.join("remote-2/slow").join("测试 文件")).unwrap());
        assert!(!dir.join("remote-1").join("测试 文件").exists());
        let db = library::Library::local().unwrap();
        let list = db.hosts().unwrap();
        assert_eq!(list.len(), 1);
        assert!(list[0].favorite && !list[0].remembered);
        click(cx, "disconnect");
        click(cx, "end-session");
        wait(cx, "sftp-1");
        click(cx, "exit");
        click(cx, "end-all");
        for _ in 0..30 {
            cx.run_until_parked();
            sleep(Duration::from_millis(10));
        }
        return;
    }
    for n in 1..=2 {
        let connect = if n == 1 { "connect-0" } else { "connect-1" };
        let login = if n == 1 { "login-0" } else { "login-1" };
        wait(cx, connect);
        fill(cx, "主机名称", format!("fixture-{n}"));
        fill(cx, "主机地址", std::net::Ipv4Addr::LOCALHOST.to_string());
        fill(cx, "端口", env::var("EC_PORT").unwrap());
        fill(cx, "用户名", format!("test-{n}"));
        fill(cx, "可信主机指纹", env::var("EC_PIN").unwrap());
        click(cx, connect);
        wait(cx, login);
        fill(cx, "登录密码", env::var("EC_FIXTURE").unwrap());
        click(cx, login);
        wait(cx, if n == 1 { "sftp-1" } else { "sftp-2" });
        cx.write_to_clipboard(ClipboardItem::new_string(format!("daily-{n}")));
        cx.simulate_keystrokes("ctrl-v");
        if n == 1 {
            click(cx, "quick-favorite");
            click(cx, "new-tab");
            wait(cx, "connect-1");
            fill(cx, "host-search", "fixture-1".into());
            click(cx, "profile-1");
        }
    }
    click(cx, "sftp-2");
    click(cx, "file-1-0");
    fill(cx, "path-0", dir.join("local").to_str().unwrap().into());
    click(cx, "go-0");
    wait(cx, "file-0-0");
    wait(cx, "empty-1");
    click(cx, "file-0-0");
    click(cx, "send-file");
    wait(cx, "task-Running");
    click(cx, "back");
    click(cx, "exit");
    fs::write(dir.join("detached"), b"ok").unwrap();
    click(cx, "detach");
}

fn recovery(cx: &mut gpui::VisualTestContext) {
    use std::fs;
    let root = env::current_dir().unwrap().join("EasyCatty");
    let src = root.join("library.sqlite3");
    // Fixture directory is disposable. Never open the Windows user's existing profiles.
    assert_eq!(fs::read(&src).unwrap(), b"test-broken");
    wait(cx, "retry-library");
    click(cx, "report");
    assert!(
        fs::read_to_string(root.join("diagnostics.txt"))
            .unwrap()
            .contains("library=unavailable")
    );
    fs::rename(&src, root.join("original.fixture")).unwrap();
    drop(library::Library::open(&src).unwrap());
    click(cx, "retry-library");
    click(cx, "maintenance");
    click(cx, "restore");
    click(cx, "profile-1");
    click(cx, "connect-0");
    wait(cx, "host-search");
    let db = library::Library::open(&src).unwrap();
    let rows = db.hosts().unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].identity == Some(0) && !rows[0].remembered && rows[0].favorite);
    fs::rename(root.join("hosts.json"), root.join("imported.fixture")).unwrap();
    click(cx, "maintenance");
    click(cx, "export");
    assert!(
        fs::read_to_string(root.join("hosts.json"))
            .unwrap()
            .contains("fixture.invalid")
    );
    fs::write(root.join("recovery-ok"), b"ok").unwrap();
}

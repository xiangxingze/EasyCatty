//! The tray lives on its own thread only while the desktop is detached.
use protocol::SessionId;
use std::ptr::{null, null_mut};
use tokio::task::AbortHandle;
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::w,
};

pub struct Item {
    pub id: SessionId,
    pub label: String,
    pub task: AbortHandle,
}
#[derive(Debug, PartialEq)]
pub enum Action {
    Open,
    Tab(SessionId),
    End,
}

const ICON: u32 = WM_APP + 1;
const SHOW: u32 = WM_APP + 2;
const RESTORE: u32 = WM_APP + 3;

unsafe extern "system" fn callback(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // Only a menu selection can choose a target. No command IDs from window messages.
    unsafe {
        if msg == ICON && matches!(lp as u32, WM_LBUTTONUP | WM_RBUTTONUP | NIN_SELECT) {
            PostMessageW(hwnd, SHOW, 0, 0);
            return 0;
        }
        if msg >= 0xc000 && msg == RegisterWindowMessageW(w!("TaskbarCreated")) {
            PostMessageW(hwnd, RESTORE, 0, 0);
            return 0;
        }
        if msg == WM_CLOSE {
            return 0;
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

struct Icon(NOTIFYICONDATAW);
impl Icon {
    fn create() -> Option<Self> {
        // All handles are used on this thread. The icon is shared with Windows.
        unsafe {
            let class = WNDCLASSW {
                hInstance: GetModuleHandleW(null()),
                lpfnWndProc: Some(callback),
                lpszClassName: w!("EasyCatty.Tray"),
                ..Default::default()
            };
            RegisterClassW(&class);
            let hwnd = CreateWindowExW(
                0,
                class.lpszClassName,
                w!("EasyCatty"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                class.hInstance,
                null(),
            );
            if hwnd.is_null() {
                return None;
            }
            let mut data = NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: hwnd,
                uID: 1,
                uFlags: NIF_ICON | NIF_TIP | NIF_MESSAGE,
                uCallbackMessage: ICON,
                hIcon: LoadIconW(class.hInstance, 1 as *const u16),
                ..Default::default()
            };
            for (slot, c) in data
                .szTip
                .iter_mut()
                .zip("EasyCatty · 接回后台会话".encode_utf16())
            {
                *slot = c
            }
            let icon = Self(data);
            (Shell_NotifyIconW(NIM_ADD, &icon.0) != 0).then_some(icon)
        }
    }
}
impl Drop for Icon {
    fn drop(&mut self) {
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &self.0);
            DestroyWindow(self.0.hWnd);
        }
    }
}

fn entry(item: &Item) -> String {
    let state = if item.task.is_finished() {
        "已断开"
    } else {
        "运行中"
    };
    let label = item.label.replace('&', "&&");
    format!("{} · {label} · {state}", item.id)
}

fn selected(index: i32, items: &[Item]) -> Option<Action> {
    match index {
        1 => Some(Action::Open),
        2 => Some(Action::End),
        i if i >= 3 => items.get((i - 3) as usize).map(|t| Action::Tab(t.id)),
        _ => None,
    }
}

fn menu(items: &[Item]) -> HMENU {
    // AppendMenu copies each NUL-terminated string. The caller owns this popup.
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return menu;
        }
        AppendMenuW(menu, MF_STRING, 1, w!("接回工作区"));
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        for (i, item) in items.iter().enumerate() {
            let name: Vec<_> = entry(item).encode_utf16().chain([0]).collect();
            AppendMenuW(menu, MF_STRING, i + 3, name.as_ptr());
        }
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(menu, MF_STRING, 2, w!("全部断开并退出…"));
        menu
    }
}

pub fn wait(items: &[Item]) -> Option<Action> {
    let icon = Icon::create()?;
    let hwnd = icon.0.hWnd;
    // The hidden window and its menu are destroyed before returning to the host.
    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            if msg.hwnd == hwnd && msg.message == RESTORE {
                if Shell_NotifyIconW(NIM_ADD, &icon.0) == 0
                    && Shell_NotifyIconW(NIM_MODIFY, &icon.0) == 0
                {
                    return None;
                }
            } else if msg.hwnd == hwnd && msg.message == SHOW {
                let mut pt = POINT::default();
                GetCursorPos(&mut pt);
                let popup = menu(items);
                if popup.is_null() {
                    return None;
                }
                SetForegroundWindow(hwnd);
                let index = TrackPopupMenu(
                    popup,
                    TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                    pt.x,
                    pt.y,
                    0,
                    hwnd,
                    null(),
                );
                DestroyMenu(popup);
                PostMessageW(hwnd, WM_NULL, 0, 0);
                if let Some(action) = selected(index, items) {
                    if action == Action::End
                        && MessageBoxW(
                            hwnd,
                            w!("断开全部后台会话并退出？"),
                            w!("EasyCatty"),
                            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
                        ) != IDYES
                    {
                        continue;
                    }
                    return Some(action);
                }
            } else {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn tray_uses_stable_ids_and_refreshes_state() {
        let task = tokio::spawn(std::future::pending::<()>());
        let items = [Item {
            id: 7,
            label: "A&B".into(),
            task: task.abort_handle(),
        }];
        assert_eq!(entry(&items[0]), "7 · A&&B · 运行中");
        assert_eq!(selected(0, &items), None);
        assert_eq!(selected(1, &items), Some(Action::Open));
        assert_eq!(selected(2, &items), Some(Action::End));
        assert_eq!(selected(3, &items), Some(Action::Tab(7)));
        assert_eq!(selected(4, &items), None);
        task.abort();
        let _ = task.await;
        assert!(entry(&items[0]).ends_with("已断开"));
    }

    #[tokio::test]
    #[ignore = "needs an interactive Windows notification area"]
    async fn windows_tray_smoke() {
        let task = tokio::spawn(std::future::pending::<()>());
        let items = [Item {
            id: 8,
            label: "隔离测试".into(),
            task: task.abort_handle(),
        }];
        for _ in 0..2 {
            let icon = Icon::create().expect("no notification area");
            unsafe {
                assert_ne!(Shell_NotifyIconW(NIM_MODIFY, &icon.0), 0);
                let popup = menu(&items);
                assert_eq!(GetMenuItemCount(popup), 5);
                assert_eq!(
                    selected(GetMenuItemID(popup, 2) as i32, &items),
                    Some(Action::Tab(8))
                );
                DestroyMenu(popup);
            }
        }
        task.abort();
    }
}

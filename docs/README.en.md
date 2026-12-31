# EasyCatty

[简体中文](../README.md) · [Report a bug](https://github.com/xiangxingze/EasyCatty/issues/new?template=bug.yml) · [Suggest a change](https://github.com/xiangxingze/EasyCatty/issues/new?template=feature.yml) · [Contribute](#contribute)

**Close the window. Keep the shell.** EasyCatty is a local-first SSH client for Windows x64, built with Rust and GPUI. Its background process owns the SSH connections, so closing the desktop window doesn't have to end your sessions.

- Import hosts from your SSH config, group them, and reuse login identities.
- Split the terminal horizontally or vertically to compare two sessions.
- Open the SFTP sidebar alongside the terminal to transfer files or edit remote UTF-8 text.
- Keep connections, transfers and port forwarding running in the background. Reopen a session from the Windows system tray.

No cloud account or extra server agent is required. The original connection and local background process must stay alive. Reconnecting after a dropped connection or a PC restart starts a new shell.

## Try it from source

This is a **source preview** with a Chinese interface. Use a test environment with Git, stable Rust (x64 MSVC), Visual Studio C++ Build Tools and the Windows SDK. In PowerShell:

```powershell
git clone https://github.com/xiangxingze/EasyCatty.git
cd EasyCatty
cargo build --locked -p desktop -p session-host --bins
.\target\debug\session-host.exe
```

Keep `desktop.exe` and `session-host.exe` from the same build together.

1. Choose **快速连接** (Quick connect), enter the test host details and its independently verified SHA256 host key fingerprint, then sign in.
2. In Bash, run `ec_check=$$; echo "$ec_check"`. Note the shell's process ID.
3. Close the window with **保留会话并关闭窗口** (Keep sessions). From the tray, choose **接回工作区** (Restore workspace).
4. In the original tab, run `echo "$ec_check $$"`. Both numbers should match the original PID.

No server handy? Run `cargo test --locked -p session-host --test reattach` for an offline test that replaces the desktop client 20 times.

## How did 300 sessions behave?

In [one local benchmark](ssh-300.png), a development build of the Windows background process established 300 loopback SSH connections **sequentially** in 5.646 s. All stayed connected for 75.963 s. Every session returned its own marker both before and after 65 s of idle time: **600/600 correct replies**.

This short Debug run used an echo server and a headless client. It did not measure GUI performance, WAN latency, SFTP throughput or long-term stability. The 300-session harness is not included. For the repository's 10-session loopback test, run `cargo test --locked -p session-host --test workspace`.

## Contribute

Try the split view and file sidebar at 100% and 150% display scaling. Can you reach the path controls and return focus to the intended terminal? [Report what you observed](https://github.com/xiangxingze/EasyCatty/issues/new?template=bug.yml) with redacted examples. Never post credentials, host details or raw logs.

For code changes, start with the [desktop](../apps/desktop/src), [session host](../apps/session-host/src) or [shared protocol](../crates/protocol/src). Keep each PR focused on one problem and describe what you tested. To help maintain a module, [introduce your first task](https://github.com/xiangxingze/EasyCatty/issues/new?template=maintenance.yml).

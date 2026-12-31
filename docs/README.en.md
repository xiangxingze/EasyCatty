<a name="easycatty"></a>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="brand/wordmark-dark.png">
    <img src="brand/wordmark-light.png" width="320" alt="EasyCatty">
  </picture>
</p>

<div align="center">

**An SSH workspace for Windows.**

[Quick start](#quick-start) · [Screenshots](#screenshots) · [Benchmarks](#ssh-300) · [Contribute](#contribute) · [Feedback](https://github.com/xiangxingze/EasyCatty/issues/new/choose) · [简体中文](../README.md)

</div>

Compare logs from two servers, edit a configuration file and upload your changes without switching apps. EasyCatty keeps host profiles on your PC. No cloud account or extra server agent is required.

**Windows x64 · Source preview · Chinese interface** — Built with Rust and GPUI. [Run from source](#quick-start) in a test environment.

<a name="screenshots"></a>

**Screenshots from earlier Windows builds.** The original interface and icon are shown with fictional hosts and test settings.

![The host library in light mode, with host groups, login identities and favorites.](screenshots/hosts.png)

<details>
<summary>More screenshots: dark mode, identities, snippets and port forwarding</summary>

| Host library in dark mode | Identities and keys |
| :---: | :---: |
| [![Host library in dark mode](screenshots/dark.png)](screenshots/dark.png) | [![Identities and keys](screenshots/identities.png)](screenshots/identities.png) |
| **Command snippets** | **Port forwarding** |
| [![Command snippets](screenshots/snippets.png)](screenshots/snippets.png) | [![Port forwarding](screenshots/forwarding.png)](screenshots/forwarding.png) |

</details>

## Read logs and edit files side by side

Suppose `web-01` and `web-02` serve the same site, but only one has a new configuration. Open both sessions in a split view and compare the logs. Once you spot the difference, open **终端目录** (remote files) for that host and edit `site.conf` without leaving the terminal.

### Hosts and terminals

- Import hosts from your local SSH config. Find them by group, tag or favorite. Reuse login identities and configure jump hosts.
- Split tabs horizontally or vertically. Keep local PowerShell next to a remote shell and preview multiline pastes before sending them.
- Search terminal history, save command snippets and manage port forwarding.

### Files alongside the shell

- The file sidebar reuses the active SSH connection. Open the transfer view to browse local and remote folders side by side, or edit remote UTF-8 text files up to 512 KiB.
- Upload or download files, track progress, cancel a transfer or retry a failed one. Existing files are not overwritten by default.

### Close the window, keep the shell

Choose **保留会话并关闭窗口** (Keep sessions) when closing the window. The background process keeps connections, transfers and port forwarding running. Choose **接回工作区** (Restore workspace) from the Windows system tray to return to the original shell.

This requires the original SSH connection and local background process to stay alive. If the connection drops, the background process exits or the PC restarts, logging in again starts a new shell.

<a name="quick-start"></a>

## Quick start

Install Git, stable Rust (x64 MSVC), Visual Studio C++ Build Tools and the Windows SDK. Run in PowerShell:

```powershell
git clone https://github.com/xiangxingze/EasyCatty.git
cd EasyCatty
cargo build --locked -p desktop -p session-host --bins
.\target\debug\session-host.exe
```

Keep `desktop.exe` and `session-host.exe` from the same build together.

- **No server handy?** Choose **本地终端** (Local terminal) to open PowerShell and try split panes and terminal search.
- **Connect to a test server.** Choose **快速连接** (Quick connect). Enter the host, port, username and password. On first connection, verify the displayed host key fingerprint through a trusted channel before continuing.
- **Transfer a file.** Drag a local file into **终端目录** to upload it. Select a remote file and choose **下载** to download it.

<details>
<summary>How can I tell whether this is the same shell?</summary>

1. In Bash, run `ec_check=$$; echo "$ec_check"` and note the shell's process ID.
2. Close the window with **保留会话并关闭窗口**. From the tray, select **接回工作区**.
3. In the original tab, run `echo "$ec_check $$"`. Both numbers should match the original PID.

</details>

<a name="contribute"></a>

## Help shape EasyCatty

Try the split view and file sidebar at 150% display scaling. Can you read the full paths? When you close the sidebar, which terminal receives keyboard input? A short report with window dimensions and steps to reproduce can help even if you don't write Rust.

[Report a bug](https://github.com/xiangxingze/EasyCatty/issues/new?template=bug.yml) · [Suggest a change](https://github.com/xiangxingze/EasyCatty/issues/new?template=feature.yml) · [Pick a first task](../CONTRIBUTING.md#first-task) · [Help maintain a module](https://github.com/xiangxingze/EasyCatty/issues/new?template=maintenance.yml)

We're exploring how to find the right host among many tabs, surface host metrics without crowding the terminal and make AI-suggested commands easy to review. The repository includes [host monitoring](../apps/desktop/src/monitor.rs) and the [AI assistant](../apps/desktop/src/ai.rs). The source includes model discovery, Chat Completions and Responses for Windows, macOS and Linux. On macOS and Linux, API keys stay in memory until exit and the assistant offers suggestions only in local terminals. Tools are available in SSH sessions. Local performance counters still require Windows.

The [GPUI desktop](../apps/desktop/src) and [session host](../apps/session-host/src) communicate through [local named pipes](../crates/protocol/src/pipe.rs). To test 20 desktop replacements offline, run `cargo test --locked -p session-host --test reattach`. See the [contribution guide](../CONTRIBUTING.md#checks) for more checks. Redact all identifying information before posting examples.

<a name="ssh-300"></a>

## Performance and reliability

| Test | Recorded result |
| --- | --- |
| [Session reattachment](M1-ACCEPTANCE.md) | The original shell and task kept their process IDs across 20 headless client replacements. |
| [SFTP transfer](M4.md) | A 1 GiB file matched byte for byte after both upload and download. |
| [Session retention](ssh-300.png) | All 300 loopback sessions returned the correct markers before and after the idle period. |

<details>
<summary>300-session benchmark: chart, method and limits</summary>

![300 loopback SSH connections, 600 correct replies across two rounds.](ssh-300.png)

In [one local benchmark](ssh-300.png), a development build of the Windows background process established 300 loopback SSH connections **sequentially** in 5.646 s. All stayed connected for 75.963 s. Every session returned its own marker both before and after 65 s of idle time: **600/600 correct replies**.

This short Debug run used an echo server and a headless client. It did not measure GUI performance, WAN latency, SFTP throughput or long-term stability. The [300-session Windows harness](../apps/session-host/examples/hold_300.rs) is included. For the repository's 10-session loopback test, run `cargo test --locked -p session-host --test workspace`.

</details>

[EasyCatty ragdoll logo (SVG)](brand/easycatty.svg)

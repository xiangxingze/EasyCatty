<a name="easycatty"></a>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/brand/wordmark-dark.png">
    <img src="docs/brand/wordmark-light.png" width="320" alt="EasyCatty">
  </picture>
</p>

<div align="center">

**让服务器管理更简单。**

[快速上手](#quick-start)　·　[界面实拍](#screenshots)　·　[性能实测](#ssh-300)　·　[参与开发](#contribute)　·　[反馈与建议](https://github.com/xiangxingze/EasyCatty/issues/new/choose)　·　[English](docs/README.en.md)

</div>

**EasyCatty 是一款 Windows SSH 工作台。** 你可以并排查看两台服务器的日志，在同一个窗口里编辑配置、传输文件。主机资料保存在本机，无需注册云账号，也不用在服务器上安装 EasyCatty。

**Windows x64 · 源码预览**　使用 Rust 和 GPUI 构建。欢迎在测试环境中[从源码运行](#build)。

<a name="screenshots"></a>

**Windows 历史开发版实拍** · 以下截图使用虚构主机和测试配置，保留了当时的界面和旧图标。

![浅色主机库：按分组查找主机，查看登录身份和收藏状态。](docs/screenshots/hosts.png)

<details>
<summary>查看更多实拍：深色主机库、身份与密钥、命令片段、端口转发</summary>

| 深色主机库 | 身份与密钥 |
| :---: | :---: |
| [![深色主机库](docs/screenshots/dark.png)](docs/screenshots/dark.png) | [![身份与密钥](docs/screenshots/identities.png)](docs/screenshots/identities.png) |
| **命令片段** | **端口转发** |
| [![命令片段](docs/screenshots/snippets.png)](docs/screenshots/snippets.png) | [![端口转发](docs/screenshots/forwarding.png)](docs/screenshots/forwarding.png) |

</details>

## 一边看日志，一边改配置

假设同一套站点部署在 `web-01` 和 `web-02` 上，其中一台刚改过配置。打开两个会话，选 **左右分屏** 对照日志。找到差异后，在对应会话展开 **终端目录**，就能打开 `site.conf`，不用再启动一个文件传输客户端。

### 找到主机，选对会话

- **主机库**：从本机 SSH 配置导入常用主机，按分组、标签和收藏查找。多台主机可以复用同一登录身份，也可以指定跳板机。
- **终端工作区**：在标签页间切换，或左右、上下分屏。把本机 PowerShell 放在服务器终端旁边，粘贴多行命令时先预览并核对目标。
- **日常操作**：搜索历史输出、保存常用命令片段，或为需要访问的服务配置端口转发。

### 终端与文件同屏

- **浏览和编辑**：复用当前 SSH 连接。终端目录与终端同屏，进入文件互传视图后可以并排浏览本机和服务器目录。可直接编辑不超过 512 KiB 的远端 UTF-8 文本。
- **双向传输**：选好源文件和目标目录后上传或下载。传输队列显示进度，支持取消和重试。遇到同名文件时，不会默认覆盖。

### 关掉窗口，留住工作现场

选择 **保留会话并关闭窗口**，后台进程会继续管理 SSH 连接、传输和端口转发。回来后，从 Windows 托盘选择 **接回工作区**，或直接选择一个标签，继续使用原来的 Shell。

这依赖本机后台进程和原 SSH 连接持续运行。断网导致连接中断、退出后台或重启电脑后，重新登录会开启新的 Shell。

<a name="quick-start"></a>

## 快速上手

<a name="build"></a>

### 从源码运行

准备 Git、Rust stable（MSVC x64 工具链）、Visual Studio C++ 生成工具和 Windows SDK。在 PowerShell 中运行：

```powershell
git clone https://github.com/xiangxingze/EasyCatty.git
cd EasyCatty
cargo build --locked -p desktop -p session-host --bins
.\target\debug\session-host.exe
```

`session-host.exe` 管理连接并启动界面程序 `desktop.exe`。请将同一次构建的两个程序放在同一目录。

### 第一次打开

- **手边没有服务器**：点 **本地终端** 打开 PowerShell，试试标签切换、分屏和历史搜索。
- **连接测试服务器**：点 **快速连接**，填写地址、端口、用户名和密码。首次连接会显示服务器指纹，先通过可信渠道核对，确认一致后再继续登录。
- **传一个文件**：将本机文件拖入 **终端目录** 即可上传。选中服务器上的文件，点 **下载** 选择本机目录。

<details>
<summary>怎么确认接回的是同一个 Shell？</summary>

1. 在 Linux 测试机的 Bash 中输入 `ec_check=$$; echo "$ec_check"`，记住输出的 Shell 进程号。
2. 关闭窗口时选择 **保留会话并关闭窗口**，然后从系统托盘选择 **接回工作区**。
3. 在原标签输入 `echo "$ec_check $$"`。如果显示两个相同的进程号，且都与第 1 步一致，原 Shell 和它的临时变量都还在。

</details>

<a name="contribute"></a>

## 一起打磨 EasyCatty

**第一次参与，不必先会 Rust。** 试着在 150% 显示缩放下打开分屏和文件侧栏。路径能看全吗？收起侧栏后，键盘输入落在哪个终端？一份写清窗口尺寸、操作步骤和预期结果的反馈就很有价值。

[报告问题](https://github.com/xiangxingze/EasyCatty/issues/new?template=bug.yml) · [提出体验建议](https://github.com/xiangxingze/EasyCatty/issues/new?template=feature.yml) · [挑一个小任务](CONTRIBUTING.md#first-task) · [参与长期维护](https://github.com/xiangxingze/EasyCatty/issues/new?template=maintenance.yml)

### 接下来想解决的问题

- **多主机工作区**：标签很多时，怎样更快地找到目标主机，避免把操作发错窗口？
- **主机状态**：怎样在不挤占终端空间的前提下，让人及时注意到资源和网络变化？
- **AI 运维助手**：怎样让用户看清建议命令的目标、执行前的审查步骤和执行结果？

公开源码已包含[主机监控](apps/desktop/src/monitor.rs)和 [AI 助手](apps/desktop/src/ai.rs)。Windows、macOS 和 Linux 均已接入模型列表、Chat Completions 和 Responses。macOS 和 Linux 的 API Key 仅在本次运行中有效，本机终端仅提供建议；连接 SSH 后可使用工具。本机性能采集仍仅支持 Windows。

### 开发者入口

[桌面界面](apps/desktop/src) 负责主机库、终端交互和文件侧栏。[会话进程](apps/session-host/src) 负责 SSH、传输与托盘。两者通过[本机命名管道](crates/protocol/src/pipe.rs)通信，所以关闭图形窗口不必断开连接。

从[贡献指南](CONTRIBUTING.md)查看模块分工、复测命令和 PR 要求。无需服务器即可运行 `cargo test --locked -p session-host --test reattach`，检查替换界面进程 20 次后输入是否保留。

<a name="ssh-300"></a>

## 性能与可靠性

| 验证场景 | 已记录的结果 |
| --- | --- |
| [后台接回](docs/M1-ACCEPTANCE.md) | 本机回环 SSH 测试中，替换无界面客户端 20 次，原 Shell 和任务进程保持不变。 |
| [文件传输](docs/M4.md) | 通过 SFTP 上传、下载 1 GiB 测试文件，两次逐字节比对一致。 |
| [多会话保活](docs/ssh-300.png) | 本机回环测试中，300 条连接同时在线 75.963 秒，600 次回显全部匹配。 |

<details>
<summary>展开 300 路 SSH 测试图、方法与内存占用</summary>

这次本机测试中，后台进程用 **5.646 秒** 逐条建立 300 条 SSH 连接，随后保持全部在线 **75.963 秒**。测试程序逐个切换会话、发送不同的标记，空闲 65 秒后再测一轮。**600 次回显均来自预期会话，退出后 300 条连接全部释放。**

[![Windows x64 本机回环测试：逐条建连共 5.646 秒，连续 77 次采样均有 300 条连接，两轮回显 P95 分别为 31.613 和 31.195 毫秒。](docs/ssh-300.png)](docs/ssh-300.png)

这是一次开发版 `session-host` 的短时回环测试，不是公开分支的性能保证。测试不覆盖 300 台服务器同时握手、图形界面渲染、SFTP 吞吐或长时间稳定性。

- **环境**：Windows x64，Debug 构建。测试程序代替图形界面，后台进程为每条连接完成 SSH 握手、认证和终端通道申请。本机 SSH 服务只回显标记，不执行 Shell 命令。全部连接建立后停止监听，不允许补连。
- **计时**：5.646 秒从开始逐条建连算起，75.963 秒从全部在线算到第二轮检查完成。折线图按测试进程启动时间采集 Windows 客户端连接数，首次和末次采到 300 条相隔 74.87 秒。
- **回显**：从请求切换会话到收齐匹配的终端帧，包含切换和进程间通信，不是网络往返时间。两轮各 300 次，P50 分别为 15.682 和 15.667 毫秒。
- **内存**：仅统计后台进程。空闲前 60 秒的工作集中位数为 45.86 MiB，私有提交量中位数为 686.82 MiB；全程峰值分别为 75.60 和 686.88 MiB。两项口径不同，不能相加。

仓库已收录 [300 路回环测试程序](apps/session-host/examples/hold_300.rs)。想验证会话隔离，可以先跑已有的 [10 路 SSH 回环测试](apps/session-host/tests/workspace.rs)，[命令见贡献指南](CONTRIBUTING.md#checks)。

</details>

## 文档与历史记录

[配置恢复](docs/RECOVERY.md) · [v1 使用手册](docs/USER-GUIDE.md) · [早期路线图](docs/ROADMAP.md) · [布偶猫标志（SVG）](docs/brand/easycatty.svg)

以下资料按当时版本归档。当前版本的功能和入口请以本页及公开源码为准。

- <a name="stage-1"></a>[单会话登录与接回](docs/M1-ACCEPTANCE.md) — 终端输入、指纹核对、窗口替换
- <a name="stage-2"></a>[主机与身份](docs/M2.md) — 搜索、凭据、身份绑定
- <a name="stage-3"></a>[多会话与托盘](docs/M3.md) — 标签切换、粘贴、工作区恢复
- <a name="stage-4"></a>[文件传输](docs/M4.md) — 双向传输、覆盖、取消与重试
- <a name="stage-5"></a>[安装与恢复](docs/M5.md) — 升级、资料备份、稳定性验证范围

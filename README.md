<a name="easycatty"></a>

![EasyCatty · 关掉窗口，留住 SSH 会话。流程示意：窗口关闭前与托盘接回后，Bash 的进程号相同。](docs/session-flow.png)

[从源码试用](#quick-start) · [300 条连接实测](#ssh-300) · [参与开发](CONTRIBUTING.md#first-task) · [反馈与建议](https://github.com/xiangxingze/EasyCatty/issues/new/choose) · [English](docs/README.en.md)

**EasyCatty 是一款本地优先的 Windows SSH 客户端。** 关闭窗口时选择保留会话，稍后从系统托盘接回原来的 Shell，继续看日志、改配置、传文件。界面使用 Rust 和 GPUI 编写，连接由独立的后台进程管理。

## 一个窗口，从登录到传文件

| 你想做的事 | 在 EasyCatty 里 |
| --- | --- |
| 找到上次用的服务器 | 从本机 SSH 配置导入主机，按分组、标签或收藏查找；多台主机可以共用一个登录身份。 |
| 对照两台机器的输出 | 打开两个会话，左右或上下分屏。一边跟踪日志，一边检查配置；粘贴多行内容前可以核对目标。 |
| 边看终端边改文件 | 展开 **SFTP** 侧栏，复用当前 SSH 连接。浏览终端目录、编辑远端 UTF-8 文本，或在本机与服务器之间传文件。 |
| 连接需要跳板机的主机 | 在主机配置里选择跳板机。需要端口转发时，可以保存规则并在会话中启停。 |
| 先关窗口，稍后回来 | 选择 **保留会话并关闭窗口**。后台继续管理连接和传输；从 Windows 托盘选择 **接回工作区**，或直接选一个会话。 |

不需要云账号，也不需要在服务器上安装 EasyCatty。**接回的前提是后台进程和原连接仍在**。电脑重启、后台进程退出或 SSH 连接断开后，重新登录不会恢复原 Shell。

<a name="ssh-300"></a>

## 300 条 SSH 连接同时在线，切换后还能响应吗？

这次本机测试中，后台进程用 **5.646 秒** 逐条建立 300 条 SSH 连接，随后保持全部在线 **75.963 秒**。测试程序逐个切换会话、发送不同的标记，空闲 65 秒后再测一轮。**600 次回显均来自预期会话，退出后 300 条连接全部释放。**

[![Windows x64 本机回环测试：逐条建连共 5.646 秒，连续 77 次采样均有 300 条连接，两轮回显 P95 分别为 31.613 和 31.195 毫秒。](docs/ssh-300.png)](docs/ssh-300.png)

这是一次开发版 `session-host` 的短时回环测试，不是公开分支的性能保证。测试不覆盖 300 台服务器同时握手、图形界面渲染、SFTP 吞吐或长时间稳定性。

<details>
<summary>测试方法、计时口径与内存占用</summary>

- **环境**：Windows x64，Debug 构建。测试程序代替图形界面，后台进程为每条连接完成 SSH 握手、认证和终端通道申请。本机 SSH 服务只回显标记，不执行 Shell 命令。全部连接建立后停止监听，不允许补连。
- **计时**：5.646 秒从开始逐条建连算起，75.963 秒从全部在线算到第二轮检查完成。折线图按测试进程启动时间采集 Windows 客户端连接数，首次和末次采到 300 条相隔 74.87 秒。
- **回显**：从请求切换会话到收齐匹配的终端帧，包含切换和进程间通信，不是网络往返时间。两轮各 300 次，P50 分别为 15.682 和 15.667 毫秒。
- **内存**：仅统计后台进程。空闲前 60 秒的工作集中位数为 45.86 MiB，私有提交量中位数为 686.82 MiB；全程峰值分别为 75.60 和 686.88 MiB。两项口径不同，不能相加。

这次 300 路测试使用的专用程序尚未收录在仓库。想验证会话隔离，可以先跑已有的 [10 路 SSH 回环测试](apps/session-host/tests/workspace.rs)，[命令见贡献指南](CONTRIBUTING.md#checks)。

</details>

<a name="quick-start"></a>

## 从源码试用

当前提供 **Windows x64 源码预览**。请在测试环境中使用。准备 Git、Rust stable（MSVC x64 工具链）、Visual Studio C++ 生成工具和 Windows SDK，在 PowerShell 中运行：

```powershell
git clone https://github.com/xiangxingze/EasyCatty.git
cd EasyCatty
cargo build --locked -p desktop -p session-host --bins
.\target\debug\session-host.exe
```

`session-host.exe` 管理连接并启动界面程序 `desktop.exe`。请将同一次构建的两个程序放在同一目录。

### 试一次：接回的是原来的 Shell 吗？

1. 在 **快速连接** 中填写测试主机、端口和用户名，填入从可信渠道核实的完整 `SHA256:` 服务器公钥指纹，点 **核对指纹并连接**，按提示登录。
2. 在 Linux 测试机的 Bash 中输入 `ec_check=$$; echo "$ec_check"`，记住输出的 Shell 进程号。
3. 关闭窗口时选择 **保留会话并关闭窗口**，然后从系统托盘选择 **接回工作区**。
4. 在原标签输入 `echo "$ec_check $$"`。如果显示两个相同的进程号，且都与第 2 步一致，原 Shell 和它的临时变量都还在。

没有测试服务器？运行 `cargo test --locked -p session-host --test reattach`，用离线测试检查后台进程经历 20 次界面替换后能否保留输入。它不需要登录凭据，也不测试真实 SSH。

## 一起维护 EasyCatty

不用先学 Rust。告诉我们哪个操作让你停下来找按钮，或在另一台电脑上复现一个问题，就能帮到项目。

| 我想…… | 从这里开始 |
| --- | --- |
| 反馈一个能复现的问题 | [提交问题](https://github.com/xiangxingze/EasyCatty/issues/new?template=bug.yml)，说明操作步骤、预期和实际结果。 |
| 让一项操作更顺手 | [提个建议](https://github.com/xiangxingze/EasyCatty/issues/new?template=feature.yml)，举一个日常使用的例子。 |
| 做第一次贡献 | [挑个小任务](CONTRIBUTING.md#first-task)，或[帮忙复测已有问题](https://github.com/xiangxingze/EasyCatty/issues)。 |
| 持续跟进一个模块 | [介绍想维护的方向](https://github.com/xiangxingze/EasyCatty/issues/new?template=maintenance.yml)，从一次复测、代码审查或文档修订开始。 |

## 文档与验证记录

[使用手册](docs/USER-GUIDE.md) · [恢复指南](docs/RECOVERY.md) · [路线图](docs/ROADMAP.md)

以下记录按当时版本归档，部分界面名称和入口可能与当前源码不同。

- <a name="stage-1"></a>[单会话登录与接回](docs/M1-ACCEPTANCE.md) — 终端输入、指纹核对、窗口替换
- <a name="stage-2"></a>[主机与身份](docs/M2.md) — 搜索、凭据、身份绑定
- <a name="stage-3"></a>[多会话与托盘](docs/M3.md) — 标签切换、粘贴、工作区恢复
- <a name="stage-4"></a>[文件传输](docs/M4.md) — 双向传输、覆盖、取消与重试
- <a name="stage-5"></a>[安装与恢复](docs/M5.md) — 升级、资料备份、稳定性验证范围

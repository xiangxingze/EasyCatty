# 参与 EasyCatty

欢迎试用、写文档、复现问题、审查代码或长期维护一个模块。**第一次贡献不必是代码。** 一份能让另一台 Windows 电脑复现问题的报告，同样有用。

[查看现有问题](https://github.com/xiangxingze/EasyCatty/issues) · [新建 Issue](https://github.com/xiangxingze/EasyCatty/issues/new/choose) · [查看待审查的 PR](https://github.com/xiangxingze/EasyCatty/pulls) · [返回首页](README.md)

<a name="first-task"></a>

## 选一件小事开始

下面是可以独立完成的任务建议。动手前先搜一下 Issues 和 PR，避免重复。小的文档修正可以直接提 PR；如果要改变交互、存储格式或进程间协议，请先开 Issue 讨论。

| 方向 | 从哪里开始 | 做到什么算完成 |
| --- | --- | --- |
| 校对快速上手 | 对照 [使用手册](docs/USER-GUIDE.md) 和 [当前首页](README.md#quick-start)，检查首次连接和托盘接回的入口。 | 修正一处过时步骤，写出实际按钮名和操作后能看到的结果；标明验证时的提交号。 |
| 测试窗口布局 | 在 100% 和 150% 缩放下，开两个终端，左右分屏，再展开和收起文件侧栏。 | 记录窗口尺寸、文字是否截断、输入焦点回到哪里。若有问题，附最短复现步骤和脱敏截图。 |
| 补一个桌面回归测试 | 读 [GPUI 测试](apps/desktop/src/ui_tests.rs)，尝试在多行粘贴预览期间切换分屏。 | 用不同标记区分两个会话，断言取消预览后两端都没有收到内容；若已有覆盖，说明对应测试即可。 |
| 检查会话隔离 | 从 [10 路回环测试](apps/session-host/tests/workspace.rs) 入手，新增关闭一个标签后切换到其他标签的用例。 | 一条会话结束后，确认其余会话仍能收发各自的标记。不要把连接数本身当成正确性证明。 |

## 报告问题或提出建议

先在 [Issues](https://github.com/xiangxingze/EasyCatty/issues) 搜索相同现象。已有报告时，优先补充不同环境的复测结果。

- [提交问题](https://github.com/xiangxingze/EasyCatty/issues/new?template=bug.yml)：把「文件侧栏显示不全」写成「150% 缩放，左右分屏后打开文件侧栏，目标路径被截断」。这是描述示例，不是已确认的缺陷。
- [提出建议](https://github.com/xiangxingze/EasyCatty/issues/new?template=feature.yml)：写清楚想完成什么、目前怎么做、哪一步希望省掉。可以附手绘草图。

**发出前请检查附件。** 用虚构主机和测试文件复现，遮住地址、账号、指纹、本地路径和终端内容。不要上传密码、私钥、令牌、主机库、原始日志或完整配置文件。

<a name="checks"></a>

## 开发与验证

参照[快速上手](README.md#quick-start)准备 Windows x64 开发环境。要提交代码，请先 Fork 仓库，从最新的 `main` 创建主题分支。界面与后台通过 [命名管道](crates/protocol/src/pipe.rs) 通信；改动消息结构时同时检查发送端与接收端。

| 改动范围 | 代码入口 | 优先验证 |
| --- | --- | --- |
| 主机、分屏、文件侧栏与编辑器 | [apps/desktop/src](apps/desktop/src) | 焦点、缩放、取消操作、错误提示 |
| SSH、托盘、后台传输 | [apps/session-host/src](apps/session-host/src) | 切换会话不串输入，关闭窗口不等于断开，失败后原文件仍在 |
| 界面与后台间的消息 | [crates/protocol/src](crates/protocol/src) | 接回后的布局、消息归属和过期响应 |
| 安装、升级、恢复 | [apps/installer/src](apps/installer/src) · [恢复指南](docs/RECOVERY.md) | 在隔离环境中检查升级失败后能否启动旧版本，保留测试资料 |

在仓库根目录按改动选择命令，不必为文档修正编译程序：

```powershell
# 文档：检查空白问题，另在 GitHub 预览中点开相对链接和图片
git diff --check

# Rust 格式
cargo fmt --all -- --check

# 桌面逻辑与 GPUI 测试窗口
cargo test --locked -p desktop --bin desktop

# 离线：同一后台进程，替换界面 20 次
cargo test --locked -p session-host --test reattach

# 本机回环：10 条独立 SSH 连接，核对每条连接收到的内容
cargo test --locked -p session-host --test workspace
```

后两项使用测试数据，不需要真实账号。它们不能复现[首页的 300 条连接实测](README.md#ssh-300)。GPUI 测试窗口也不能替代在真实桌面上检查输入法、系统托盘和高分屏。

## 发起 Pull Request

一个 PR 解决一个问题，避免混入构建产物、个人配置或无关格式化。向 `xiangxingze/EasyCatty:main` 发起 PR，说明：

- **问题**：用户在哪一步遇到了什么？如果有 Issue，请关联。
- **改动**：以前怎样，现在怎样？界面改动附同尺寸的脱敏前后对比图。
- **验证**：列出实际运行的命令、结果和未验证的场景。修复缺陷时，尽量补一条修复前失败、修复后通过的测试。

<a name="maintain"></a>

## 想长期维护一个方向？

从复测一条 Issue 或审查一个 PR 开始。也可以[新建维护意向](https://github.com/xiangxingze/EasyCatty/issues/new?template=maintenance.yml)，写明你愿意跟进的模块、可测试的 Windows 环境，以及准备先解决的一个问题。例如：

> 我想跟进文件传输。可以在 Windows 11 上复测上传和下载，先补一个回归用例：遇到同名文件时点取消，源文件和目标文件都应保持不变。

持续维护可以从整理重复问题、复核修复、更新使用手册做起，不需要一次接手整个模块。

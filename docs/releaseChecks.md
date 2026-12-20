# SQLitiLite 发布核对记录

## 自动发布

在 `master` 上更新 `Cargo.toml` 的版本号，运行 `cargo test` 同步 `Cargo.lock` 并测试。以 0.6.3 为例，提交前把正文换成本次更新内容。

```sh
git add Cargo.toml Cargo.lock
git commit -m "bump version 0.6.3" -m "- 增加自动发布和 SHA256 校验文件"
git tag v0.6.3
git push --atomic origin master master:release refs/tags/v0.6.3
```

只有推送到 `release` 才会触发检查。分支最新提交的标题、标签和 Cargo 版本须按上例对应，标签也要指向这次提交。单独补推标签不会触发发布。

Windows 和 Linux x64 都通过测试和打包后，GitHub Actions 才会创建 Release。更新日志取自提交正文，去掉空行，正文为空时显示“无更新内容”。已有的 Release 不会被覆盖。

下载对应平台的文件和同名 `.sha256` 文件，放在同一目录。在 Linux 上运行 `sha256sum -c 文件名.sha256`，在 Windows 上用 PowerShell 运行 `Get-FileHash 文件名`，与校验文件里的哈希值比对，忽略大小写。

## 0.6.1 发布文件

2026-12-20，使用 [buildRelease.ps1](../buildRelease.ps1) 连续构建两次。两个平台各自的 SHA-256 在两次构建中一致。以下两个文件放在同一个版本目录。

| 相对路径 | 字节 | 运行检查 |
| --- | ---: | --- |
| `sqlitilite-v0.6.1-windows-x64.exe` | 9,406,976 | Windows GUI 和 ConPTY 终端打开样例库后正常退出 |
| `sqlitilite-v0.6.1-linux-x64.tar.gz` | 4,973,530 | 在 QEMU 的 Linux 中解压到用户目录，终端显示样例数据，按 `q` 正常退出，随后成功卸载 |

Linux 包只含 `sqlitilite`，解压后权限为 0755，大小为 11,912,352 字节。解压文件与编译结果的 SHA-256 一致。

两个平台的 62 项自动化测试均通过。本次未重复 Linux 图形桌面启动检查。下文记录上一个版本的完整验证环境。

## 0.6.0 双平台验证

2026-12-20，Windows 和 Linux x64。使用 Cargo.lock 锁定依赖，按 Release 配置构建。安装和操作见[使用说明](../README.md)。

## 原始需求

| 需求 | 核对结果 |
| --- | --- |
| 单个可执行文件 | Windows 的 `sqlitilite.exe` 为 9,406,976 字节，Linux 的 `sqlitilite` 为 11,912,352 字节。两者都内置 SQLite，使用系统图形库和字体 |
| GUI 和 TUI 可视化编辑 | 两端共用会话和保存流程，支持行编辑、结构管理、SQL、CSV、BLOB、撤销和重做。界面示例见使用说明 |
| 每次打开默认只读 | 已验证初次打开、保存后重开和只读浏览备份。只读查询拦截夹带写入和修改库属性的语句 |
| 程序安全编辑 | 限制主键、结构、触发器和外键操作，禁止改名和改写库版本。不能保证库外程序的业务逻辑或按固定列数读写的 SQL 仍兼容 |
| 完全放行编辑 | 部分满足。支持事务内写入、脚本和常规结构变更。跨库、手动事务、扩展、虚拟表建删、日志模式切换、VACUUM 和文件改名仍受限 |
| 内存暂存、二次确认和备份 | 两种编辑模式均通过。大于 64 MiB 的库只在内存排队。备份可设 1 至 9 代，单代用 `.bak`，多代从 `.bak1` 开始 |
| 资源紧张的服务器 | 推荐 TUI。[既有 Windows 实测](performanceAcceptance.md)中，120 万行只读浏览的工作集约为 10.51 MiB，GUI 约为 102.50 MiB。GUI 超过 50 MB 参考值，Linux 低配机器性能尚未实测 |

## 安全回归

两个平台各运行 62 项自动化测试，全部通过，无跳过。以下列出关键检查，完整测试还包括界面、查询和导入导出。

- 两种编辑模式下，进入最终确认窗口时逐字节比对原库，检查目录尚无备份或临时文件。取消后暂存仍在，确认后原库读到新值，首代备份读到旧值。
- 验证只读权限、安全模式限制、视图和触发器依赖、外键检查、脚本失败回滚及大库整批回滚。
- 验证并发提交、WAL、锁冲突、备份轮换、同名文件、备份被改动及设置文件保护。
- 模拟备份 I/O 失败、SQLite 空间不足和五个保存阶段的进程退出。未做物理断电测试。异常处理见[中断后的处理](editing.md#中断后的处理)。

## 平台和复查方法

- Windows x64 使用 MSVC。用样例库检查图形窗口和 ConPTY 终端，两个入口均正常退出。格式检查和 Clippy 通过。
- Linux x64 使用 Zig 0.14.1 和 cargo-zigbuild 0.25.0 交叉编译。在 QEMU 中启动 Linux 6.12.115，使用 Debian 12 的 glibc 2.36。串口终端显示样例数据，按 `q` 正常退出。
- Linux GUI 在 Xvfb 和 Mesa softpipe 下打开样例库，缩放窗口后按 `F6`，画面校验值发生变化。按 `Esc`、`Ctrl+Q` 后退出码为 0。前两次等待较短，脚本终止了进程。另试 llvmpipe 时 LLVM 报虚拟 CPU 不支持所需的 64 位代码。未验证物理显卡、Wayland、中文字体显示或跨主机 SSH。

原生环境在项目根目录运行以下命令。

```sh
cargo fmt --check
cargo clippy --release --locked --all-targets -- -D warnings
cargo test --release --locked
cargo build --release --locked
```

本次 Linux 构建使用 `cargo zigbuild --release --locked --target x86_64-unknown-linux-gnu.2.28 --bins --tests`。测试程序单独在 Linux 内运行，发布包只带应用程序、说明和许可证。glibc 2.28 是构建目标，未在该版本上运行。

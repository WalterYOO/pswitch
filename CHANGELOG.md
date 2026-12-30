# Changelog

本文件记录 pswitch 的显著变更。三份实现（Python / Go / Rust）共用同一版本号。
格式参考 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)，
版本号遵循[语义化版本](https://semver.org/lang/zh-CN/)。

0.1.5 及更早版本没有独立的变更文件，可查看 git 历史与
[tags](https://github.com/WalterYOO/pswitch/tags)。

## [0.1.12] - 2026-12-30

三份实现（Python / Go / Rust）统一版本号 0.1.12；本次为 Rust 版双平台适配。

### 新增

- **Rust 版 Linux/GNOME 系统代理支持**：`system on|off|status|use|bypass` 在
  Ubuntu/GNOME 下改走 `gsettings` 的 `org.gnome.system.proxy`（`mode`、
  http/https/socks 的 host/port、`ignore-hosts`），macOS 仍使用 `networksetup`；
  系统 bypass 差异询问、`--bypass merge|overwrite` 与 `system use` 行为两平台一致。
  缺少 `DBUS_SESSION_BUS_ADDRESS` 时自动回退到 `/run/user/<uid>/bus`。
  `install` / `uninstall` 仍仅支持 macOS launchd。

### 文档

- 根目录与 Rust 版 README 补充说明 Linux/GNOME 系统代理支持范围。

## [0.1.11] - 2026-12-02

三份实现（Python / Go / Rust）统一发布 0.1.11。

### 新增

- **`pswitch no-proxy [list|add|remove|set|clear]`**：在命令行查看和修改
  `no_proxy` 绕过列表，支持一次给多个项及逗号分隔；增删按大小写不敏感去重，
  修改后提示执行 `pswitch system on` 写入系统代理 bypass。`pswitch env` 会立即
  反映新列表。此前只能手工编辑 `config.json`。

## [0.1.10] - 2026-12-02

三份实现（Python / Go / Rust）统一发布 0.1.10。

### 新增

- **可配置的 `no_proxy`**：配置文件新增 `no_proxy` 数组（也接受逗号分隔字符串），
  默认 `["127.0.0.1", "localhost"]`。`pswitch env` 输出的 `no_proxy` / `NO_PROXY`
  和 `system on` / `system use` 写入的系统 bypass 列表都从它读取；加载时自动去
  空白、去重。
- **`pswitch system bypass [--merge|--overwrite]`**：查看系统与 pswitch 两份 bypass
  列表及差异。`--merge` 把系统独有项并入 pswitch 配置，`--overwrite` 用系统列表
  覆盖 pswitch 配置。
- **`system on` / `system use` 的差异保护**：写入前先读系统 bypass。系统项全部包含
  在 pswitch 配置里时直接应用；存在系统独有项时列出差异并询问 并入 / 覆盖 / 取消。
  非交互场景用 `--bypass merge` 或 `--bypass overwrite`，否则直接报错退出，不会
  静默丢掉系统里已有的绕过项。读取失败（包括 networksetup 在无授权会话下把错误
  写到 stdout / stderr）时中止，只有显式 `--bypass overwrite` 才会继续。
- `no_proxy` 为空时向 `networksetup -setproxybypassdomains` 传 `Empty`，确保旧
  bypass 列表真的被清空；所有 `networksetup -set*` 命令现在会检查返回码，失败时
  报错退出而不是打印成功。

## [0.1.9] - 2026-10-30

三份实现（Python / Go / Rust）统一发布 0.1.9。

### 修复

- **direct 模式下域名请求全部 502**：launchd 给守护进程的 fd 软上限默认只有
  256，浏览器连接多起来后撞顶，`accept` 返回 EMFILE；macOS 的 `getaddrinfo`
  在 fd 耗尽时会退化成 `EAI_NONAME`，于是所有按域名建连的 CONNECT / SOCKS5
  都失败（纯 IP 目标反而正常）。守护进程启动时把 fd 软上限抬到硬上限的一半
  （硬上限为 unlimited 时取 `kern.maxfilesperproc` 的一半），并在生成的
  launchd plist 里写入 `SoftResourceLimits.NumberOfFiles`。

### 变更

- **隧道两端开启 TCP keepalive**（Rust / Python 新增，Go 原本已有）：对端机器
  掉线时不会有 FIN/RST，之前这类死隧道会一直占着 fd 累积到上限；现在空闲 30
  秒后开始探测，间隔 10 秒、3 次无响应即回收连接。

## [0.1.8] - 2026-10-29

三份实现（Python / Go / Rust）统一发布 0.1.8。

### 新增

- **`pswitch lan on|off|allow|status`**（三版）：在 `127.0.0.1` 与 `0.0.0.0`
  之间切换监听。开启 LAN 监听前必须指定允许来源（任意多个 IP 或 CIDR，例如
  `pswitch lan on 192.168.3.0/24 192.168.3.40`）；`pswitch lan allow` 可随时
  查看/覆盖，`--clear` 清空。回环地址始终允许，列表为空时只有本机可连接。
  切换监听地址会自动重启守护进程。
- **来源白名单**：配置新增 `allow_cidrs`。守护进程在 accept 后按来源 IP 校验，
  不在列表中的连接直接断开并记录日志；白名单变更随配置热重载生效。
- **来源拒绝列表**：配置新增 `deny_cidrs`，用 `pswitch lan deny ...` 维护；
  优先级高于 `allow_cidrs`，命中即断开。回环地址不受 allow / deny 限制。

### 变更

- `pswitch status` 在监听 `0.0.0.0` 时显示允许来源，并用 `127.0.0.1` 做端口探测。
- `pswitch env` / `pswitch test` 在监听 `0.0.0.0` 时改用 `127.0.0.1` 访问本地端口。

## [0.1.7] - 2026-10-28

三份实现（Python / Go / Rust）统一发布 0.1.7。

### 新增

- **`pswitch completion [zsh|bash|fish]`**（三版）：安装 shell 补全，
  默认按 `$SHELL` 识别；`--print` 只把脚本打印到标准输出，`--uninstall`
  移除。zsh / bash 会在启动文件里维护可重复执行的
  `# >>> pswitch completion >>>` 区块，fish 写入
  `$XDG_CONFIG_HOME/fish/completions/`。补全内容包含子命令、选项和
  当前配置里的上游名字，三份实现共用同一份脚本。

## [0.1.6] - 2026-10-24

三份实现（Python / Go / Rust）统一发布 0.1.6。

### 新增

- **Go 实现**（`go/`）：与 Python 版功能对齐的独立二进制，覆盖转发、
  `auto` 选路与故障转移、`direct` 模式、上游管理、日志轮转、launchd 与
  macOS 系统代理；面向高吞吐、低延迟场景。
- **Rust 实现**（`rust/`）：基于 tokio 的等价实现，配置、状态、日志与
  CLI 行为与 Python 版一致；新建连接延迟与转发吞吐明显优于 Python 版。
- **`pswitch system use <名字|host:port>`**（三版）：把 macOS 系统代理
  直接指向指定上游，绕过本地转发端口；禁用的上游会被拒绝，
  `pswitch system on` 可切回本地端口。
- **可重复基准**（`bench/`）：新增延迟（`micro` / `loaded` / `failover`）
  与转发吞吐（`throughput`）用例，以及 `ab` 宏基准，结果写入
  `bench/results/<时间戳>/SUMMARY.md`。
- **`bench.py --impl python|rust|go` 与 `--binary PATH`**：同一套用例、
  端口与统计口径可以测任意一份实现。
- **`bench/COMPARISON.md`**：Python / Go / Rust 三实现同机横向对比数据与结论。

### 变更

- 三份实现的版本号统一为 0.1.6；Go 版此前自报 0.2.0。
- 根 README 的基准入口改为 `--impl`，`PSWITCH_BIN` 环境变量被移除。

### 修复

- `bench.py` 生成的「复现」命令补上 `--offset` 与 `--upstream`，
  按提示重跑不会换端口，也不会因缺少参数直接失败。
- `bench.py` 把连接被 RST 视为快速失败，不再误判为挂住。

### 文档

- 根 README 增加 Go / Rust 版的构建与安装说明，以及 `system use`
  绕过本地转发时的注意事项。
- `go/README.md`、`rust/README.md` 补充功能对齐表、设计要点与各自基准数据。
- `bench/README.md` 说明如何用 `--impl` / `--binary` 比较不同实现。

[0.1.6]: https://github.com/WalterYOO/pswitch/releases/tag/0.1.6

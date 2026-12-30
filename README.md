# pswitch

把多个上游代理聚合到一个固定本地端口（默认 `127.0.0.1:17000`）。
客户端只认这个端口，切换上游只需一条命令，不再改环境变量。

```
                  ┌──────────────────────┐
 curl/git/npm ───▶│ 127.0.0.1:17000      │
 浏览器/GUI   ───▶│ pswitch (TCP 转发)    │───▶ upstream A
                  │                      │───▶ upstream B
                  └──────────────────────┘───▶ upstream C
```

## 安装

```bash
uv tool install pswitch
# 或者
pip install pswitch
```

升级：

```bash
uv tool upgrade pswitch
# 或者
pip install -U pswitch
```

从源码安装（开发用）：

```bash
git clone https://github.com/WalterYOO/pswitch.git
uv tool install ./pswitch
```

安装后可执行文件位于 `~/.local/bin/pswitch`，确认该目录在 `PATH` 中：

```bash
command -v pswitch
```

### Rust 版（高吞吐 / 低延迟）

仓库内还有一份功能等价的 Rust 实现，配置与状态文件格式完全兼容：

```bash
cargo build --release --manifest-path rust/Cargo.toml
install -m 755 rust/target/release/pswitch ~/.local/bin/pswitch
```

构建方式、设计要点和与 Python 版的基准对照见 [`rust/README.md`](rust/README.md)。

## 首次运行

代码里**不内置任何上游**。第一次执行任意命令时会自动创建配置文件，
其中 `upstreams` 为空：

```bash
pswitch status
# 已创建配置文件: ~/.config/proxy_switch/config.json（还没有上游，用 pswitch add 添加）
```

添加上游后才能启动：

```bash
pswitch add local  127.0.0.1:17890
pswitch add office 192.168.212.21:17090
pswitch start
```

**没有配置任何上游时，`pswitch start` 和 `pswitch install` 会拒绝执行并返回退出码 1。**

## 日常使用

```bash
pswitch status          # 当前走哪个、各上游实时探活
pswitch use office      # 固定走某一个
pswitch use auto        # 自动：按优先级顺序选第一个真正能通的（推荐）
pswitch use direct      # 全部直连：不经过任何上游
pswitch priority        # 查看优先级顺序
pswitch priority office 1   # 把 office 提到最高优先级
pswitch list            # 列出全部上游
pswitch test            # 经本地端口发真实请求验证
pswitch env             # 打印代理环境变量
pswitch no-proxy add '*.corp.example' 10.0.0.0/8  # 修改绕过列表
pswitch system on       # 系统代理 -> 本地端口 127.0.0.1:17000
pswitch system use office    # 系统代理 -> 直接指向 office 的地址（不经过 pswitch）
pswitch system use 10.0.0.8:8080   # 也可以直接给 host:port
pswitch system bypass   # 对比系统与 pswitch 的 bypass 列表
pswitch system bypass --merge   # 把系统独有项并入 pswitch 的 no_proxy 配置
pswitch lan on 192.168.3.0/24   # 允许局域网访问，只放行这个网段
pswitch lan allow 10.0.0.8      # 覆盖允许来源（本机回环始终允许）
pswitch lan deny 192.168.3.66   # 从允许网段里再排除某个地址
pswitch lan status              # 查看监听地址与来源列表
pswitch lan off                 # 收回成 127.0.0.1，仅本机可用
pswitch disable office  # 临时不用它（如内网代理在当前网络不可达），配置保留
pswitch enable office   # 恢复
pswitch completion      # 安装当前 shell 的命令补全
pswitch version         # 查看当前版本号
```

## 命令

| 命令 | 作用 |
| --- | --- |
| `start` / `stop` / `restart` | 管理守护进程 |
| `status` | 进程、监听、当前上游、各上游实时探活结果 |
| `use <名字\|auto\|direct>` | 切换出口（auto = 自动选择；direct = 不经上游直接连目标） |
| `list` / `add <名> <host:port>` / `remove <名>` | 管理上游列表 |
| `enable <名>` / `disable <名>` | 临时启用/禁用某个上游：配置保留，禁用后不参与 `use`、auto 选路和故障转移 |
| `priority [<名> [位置]]` | 查看优先级顺序；给出名字和位置则把该上游移到该位置（1 = 最高） |
| `env` | 打印代理环境变量 |
| `no-proxy [list\|add\|remove\|set\|clear] [项...]` | 查看/修改 pswitch 的 `no_proxy` 绕过列表；支持逗号分隔，修改后执行 `pswitch system on` 写入系统 |
| `test` | 经本地端口请求 gstatic 的 204 接口 |
| `logs [-n 行数]` | 查看日志（`~/.config/proxy_switch/pswitch.log`） |
| `install` / `uninstall` | 安装/卸载 launchd 开机自启 |
| `system on [--bypass merge\|overwrite]` | 把系统代理指向本地端口（macOS networksetup / Linux GNOME gsettings）；会对比系统 bypass 与配置，`--bypass` 用于非交互处理差异 |
| `system off` / `system status` | 取消指向本地端口 / 查看系统代理状态 |
| `system use <名\|host:port> [--bypass merge\|overwrite]` | 把系统代理直接指向某个上游（不经过 pswitch；`system on` 可切回本地端口） |
| `system bypass [--merge\|--overwrite]` | 查看系统与 pswitch 的 bypass 列表；`--merge` 并入配置，`--overwrite` 用系统列表覆盖配置 |
| `lan on [IP\|网段...]` | 切到 `0.0.0.0` 监听，可同时覆盖允许来源；没有白名单时拒绝开启 |
| `lan off` | 切回 `127.0.0.1`，只有本机能连接 |
| `lan allow [IP\|网段...]` | 查看/覆盖允许来源；`--clear` 清空；本机回环始终允许 |
| `lan deny [IP\|网段...]` | 查看/覆盖拒绝来源；命中即拒绝，优先级高于 allow；`--clear` 清空 |
| `lan status` | 查看监听地址、允许/拒绝来源与守护进程状态 |
| `completion [zsh\|bash\|fish]` | 安装 shell 补全；`--print` 只输出脚本，`--uninstall` 移除 |
| `version`（或 `-V` / `--version`） | 查看版本号 |

## Shell 补全

三份实现共用同一份补全脚本，装好后 `pswitch <TAB>`、`pswitch use <TAB>`
（自动列出当前配置里的上游名字）、`pswitch system <TAB>` 都能补全：

```bash
pswitch completion            # 按 $SHELL 自动识别
pswitch completion zsh        # 也可以显式指定 zsh / bash / fish
pswitch completion --print zsh    # 只打印脚本，自己放到别处
pswitch completion --uninstall    # 移除（省略 shell 时清理全部）
```

安装位置：

- zsh / bash：`$PSWITCH_HOME/completions/`，并在 `~/.zshrc` 或
  `~/.bashrc` / `~/.bash_profile` 里维护一个
  `# >>> pswitch completion >>>` 区块；重复执行只会更新该区块。
- fish：`$XDG_CONFIG_HOME/fish/completions/pswitch.fish`，fish 会自动加载。

补全脚本只调用 `pswitch list`，所以 Python / Go / Rust 三份实现装出来的
补全行为完全一致。

## 配置文件

`~/.config/proxy_switch/config.json`（`PSWITCH_HOME` 可覆盖目录）：

```json
{
  "listen": "127.0.0.1:17000",
  "mode": "auto",
  "active": null,
  "health_check_interval": 10,
  "connect_timeout": 3,
  "failover": true,
  "probe_url": "http://connectivitycheck.gstatic.com/generate_204",
  "probe_timeout": 3,
  "allow_cidrs": [],
  "deny_cidrs": [],
  "no_proxy": ["127.0.0.1", "localhost"],
  "upstreams": []
}
```

- 直接编辑也没关系，守护进程会检测到文件变化并自动重载。
- 改 `listen` 需要 `pswitch restart` 才生效；用 `pswitch lan on|off` 切换会自动重启。
- `allow_cidrs` 是监听非本机地址时允许的来源（IP 或 CIDR），例如
  `["192.168.3.0/24", "192.168.3.40/32"]`。回环地址（`127.0.0.1` / `::1`）始终允许；
  列表为空时只有本机能连接。用 `pswitch lan on <IP|网段...>` 或
  `pswitch lan allow ...` 维护，不建议手改。
- `deny_cidrs` 是拒绝来源，优先级高于 `allow_cidrs`：先命中 deny 就断开，再按
  allow 放行。回环地址不受这两个列表限制。用 `pswitch lan deny ...` 维护。
- `no_proxy` 是绕过列表，`pswitch env` 会输出成 `no_proxy` / `NO_PROXY`，
  `pswitch system on|use` 会写入系统代理的 bypass 列表（macOS `networksetup` /
  Linux GNOME `ignore-hosts`）。写成数组或
  逗号分隔字符串都可以；加载时自动去空白、去重。用 `pswitch no-proxy`
  查看/增删，或用 `pswitch system bypass` 查看与系统列表的差异、`--merge` /
  `--overwrite` 从系统列表导入。改完后执行 `pswitch system on` 写入系统。
- **LAN 监听没有认证**：`allow_cidrs` / `deny_cidrs` 是访问控制，按来源 IP / 网段放行
  或拒绝。除非明确知道风险，不要配置 `0.0.0.0/0` 之类的全放行网段。
- `mode: auto` 时按 `upstreams` 顺序取第一个探活通过的；`mode: manual` 时固定 `active`。
- `mode: direct` 时完全不使用上游：pswitch 自己解析 HTTP CONNECT / 普通 HTTP / SOCKS5，
  直接连接目标。此时没有配置上游也能 `pswitch start`，`use direct` 与 `use auto|名字`
  可随时互切，客户端的环境变量和系统代理指向都不用改。
- **`upstreams` 的数组顺序就是优先级**：先比探活等级（HTTP 通 > 只通 TCP），同级按顺序取第一个，
  不看延迟。`pswitch add` 追加到末尾（最低），`pswitch priority <名> <位置>` 调整，
  `list` / `priority` 里的编号就是选路顺序。
- 每个上游可带 `"enabled": false`（`pswitch disable <名>` 会写入）。禁用的上游保留在配置里，
  但探活、auto 选路、故障转移都会跳过它；如果 `mode: manual` 的 `active` 正好被禁用，
  选路会当作没命中，退回 auto 顺序。`pswitch enable <名>` 即可恢复。
- 全部上游都被禁用时，`pswitch start` 会拒绝启动，系统代理也不会被打开。
- 探活地址可以换成内网地址，避免依赖外网：例如
  `"probe_url": "http://your-intranet/health"`（要求返回 200/204）。

## 与 shell 环境变量的关系

如果环境变量由 `zsh-osx-autoproxy` 之类的插件从 **macOS 系统代理设置**导出，
让系统代理指向本地端口即可，新终端会自动跟随：

```bash
pswitch install        # 开机自启，挂了自动拉起
pswitch system on      # 系统代理 -> 127.0.0.1:17000
```

GUI 应用也一起生效。恢复直连或换回原来的代理：`pswitch system off`。

如果只想影响命令行，把 `pswitch env` 的输出追加到 `~/.zshrc` 末尾
（放在 oh-my-zsh 加载之后，才能覆盖插件设置）。

## 工作方式

- 在 TCP 层透明转发，同一个本地端口既能当 HTTP 代理，也能当 SOCKS5 代理。
- 每 `health_check_interval` 秒对每个上游做一次真实 HTTP 探活；只通 TCP 但转发失败
  （例如返回 502）的上游会被标记为 `TCP only`，自动选路时排在后面。
- 当前上游临时连不上时，单条连接会自动借用其它可用上游。
- direct 模式下 pswitch 自己充当代理：支持 HTTP CONNECT、普通 HTTP（首个请求改写为
  origin-form 并强制 `Connection: close`）和无认证 SOCKS5 CONNECT；BIND / UDP ASSOCIATE
  和 SOCKS4 不支持，会明确拒绝。

## Go 实现

`go/` 下有一份功能完全对齐的 Go 重写，面向高吞吐、低延迟场景：

```bash
cd go
go build -o bin/pswitch ./cmd/pswitch
./bin/pswitch version
```

配置目录、`state.json`、PID、日志格式和全部 CLI 命令都与 Python 版一致，
可直接替换二进制。设计说明与同机基准对比见 [go/README.md](go/README.md)。

## 性能测试

`bench/` 下有一套可重复的延迟与转发吞吐基准。
每次运行使用独立的临时 `PSWITCH_HOME` 和 171xx 端口，
不会影响正在运行的 `127.0.0.1:17000`：

```bash
python bench/bench.py all

# 测其它实现（需先按各自的 README 构建）
python bench/bench.py all --impl go
python bench/bench.py all --impl rust
```

结果写入 `bench/results/<时间戳>/SUMMARY.md`。
测量口径见 [bench/PLAN.md](bench/PLAN.md)（延迟）与
[bench/THROUGHPUT-PLAN.md](bench/THROUGHPUT-PLAN.md)（吞吐），
用法与基线结果见 [bench/README.md](bench/README.md)，
三份实现的横向对比见 [bench/COMPARISON.md](bench/COMPARISON.md)。

## 更新记录

见 [CHANGELOG.md](CHANGELOG.md)。

## 注意事项

- 系统代理指向本地端口后，`pswitch` 停掉就等于断网。建议先 `install` 再 `system on`。
- Linux/GNOME 下 `system on|off|status|use|bypass` 通过 `gsettings` 修改
  `org.gnome.system.proxy`（需要 GNOME 会话与 D-Bus；非 GNOME 桌面无效）；
  `install` / `uninstall` 仍仅支持 macOS 的 launchd。
- `pswitch system use` 会让系统代理直接连上游，绕过本地转发：此时 `pswitch use`、
  auto 选路和故障转移都不生效，上游挂了就直接断网。切回本地端口用 `pswitch system on`。
- 手动 `use <名字>` 的语义是“钉死”；要自动避开坏上游就用 `use auto`。
- `no_proxy` 由配置文件的 `no_proxy` 数组控制（默认 `127.0.0.1,localhost`；也接受
  逗号分隔字符串），同时用于 `pswitch env` 和系统代理的 bypass 列表。改完后
  重新执行 `pswitch system on` 才会写入系统。
- `pswitch system on` / `system use` 发现系统 bypass 里有 pswitch 未包含的项时会
  询问：并入配置、用 pswitch 覆盖、或取消。脚本/非交互场景用
  `--bypass merge` 或 `--bypass overwrite`，否则会直接报错退出。询问中按 Ctrl-C
  会直接终止且不会写入系统代理；要正常取消请输入 `c`。
- 系统里保留 `127.0.0.1,localhost` 这类本地项仍是必要的，否则访问本地服务可能被绕一圈。
- 从源码目录执行 `python -m pswitch` 时，注意不要与旧版的 `pswitch.py` 同名冲突；
  正常使用安装后的 `pswitch` 命令即可。

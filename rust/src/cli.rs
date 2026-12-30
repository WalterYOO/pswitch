//! pswitch 命令行接口。

use std::collections::{HashMap, HashSet};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command as ProcessCommand, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use clap::{Parser, Subcommand, ValueEnum};

use crate::completion;
use crate::config::{self, Config, Health, Upstream};
use crate::launchd;
use crate::probe;
use crate::system_proxy;
use crate::util;

#[derive(Parser)]
#[command(name = "pswitch", version, about = "一个本地端口，多个上游代理")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// 前台运行转发进程（调试用，通常由 start / launchd 调用）
    Serve {
        #[arg(long, hide = true)]
        foreground: bool,
        #[arg(long, hide = true)]
        debug: bool,
    },
    /// 启动转发守护进程
    Start,
    /// 停止守护进程
    Stop,
    /// 重启守护进程
    Restart,
    /// 查看状态（含实时可达性）
    Status,
    /// 列出上游
    List,
    /// 打印应设置的代理环境变量
    Env,
    /// 安装为 launchd 开机自启
    Install,
    /// 卸载开机自启
    Uninstall,
    /// 查看版本号
    Version,
    /// 切换出口：use <名字> | use auto | use direct
    Use { target: String },
    /// 添加上游
    Add { name: String, addr: String },
    /// 删除上游
    Remove { name: String },
    /// 查看/调整优先级（auto 按此顺序选）
    Priority {
        /// 要调整的上游，省略则只列出顺序
        name: Option<String>,
        /// 目标位置，1 = 最高优先级
        pos: Option<usize>,
    },
    /// 启用上游（保留配置，重新参与 use / auto 选路）
    Enable { name: String },
    /// 禁用上游（保留配置，不参与 use / auto 选路）
    Disable { name: String },
    /// 经本地端口做一次真实请求
    Test {
        #[arg(long, default_value_t = 8.0)]
        timeout: f64,
    },
    /// 查看最近日志
    Logs {
        #[arg(short = 'n', long, default_value_t = 30)]
        lines: usize,
    },
    /// 管理系统代理指向（macOS networksetup / Linux GNOME gsettings）
    System {
        #[command(subcommand)]
        action: SystemAction,
    },
    /// 管理 LAN 监听（127.0.0.1 ↔ 0.0.0.0）与允许来源
    Lan {
        #[command(subcommand)]
        action: LanAction,
    },
    /// 查看或修改 no_proxy 绕过列表
    NoProxy {
        #[command(subcommand)]
        action: Option<NoProxyAction>,
    },
    /// 安装 shell 补全（默认按 $SHELL 识别）
    Completion {
        /// 目标 shell：zsh | bash | fish
        shell: Option<String>,
        /// 只把补全脚本打印到标准输出
        #[arg(long)]
        print: bool,
        /// 移除已安装的补全（省略 shell 时清理全部）
        #[arg(long)]
        uninstall: bool,
    },
}

#[derive(Subcommand)]
enum LanAction {
    /// 切到 0.0.0.0 监听，可同时覆盖允许来源
    On {
        /// 允许来源：IP 或网段，可给多个
        entries: Vec<String>,
    },
    /// 切回 127.0.0.1 监听
    Off,
    /// 查看/覆盖允许来源（本机始终允许）
    Allow {
        /// IP 或网段，可给多个；省略则只查看
        entries: Vec<String>,
        /// 清空允许来源
        #[arg(long)]
        clear: bool,
    },
    /// 查看/覆盖拒绝来源（优先于允许来源）
    Deny {
        /// IP 或网段，可给多个；省略则只查看
        entries: Vec<String>,
        /// 清空拒绝来源
        #[arg(long)]
        clear: bool,
    },
    /// 查看当前监听与来源列表
    Status,
}

#[derive(Subcommand)]
enum NoProxyAction {
    /// 查看当前 no_proxy
    List,
    /// 追加项（已存在则跳过）
    Add { entries: Vec<String> },
    /// 删除项（大小写不敏感）
    Remove { entries: Vec<String> },
    /// 覆盖为给定项（至少一个）
    Set { entries: Vec<String> },
    /// 清空 no_proxy
    Clear,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum BypassMode {
    /// 把系统独有项并入 pswitch 配置后应用
    Merge,
    /// 用 pswitch 配置覆盖系统列表，丢弃系统独有项
    Overwrite,
}

#[derive(Subcommand)]
enum SystemAction {
    /// 把系统代理指向本地 pswitch 端口
    On {
        /// 系统 bypass 有 pswitch 未包含项时如何处理（默认交互询问）
        #[arg(long, value_enum)]
        bypass: Option<BypassMode>,
    },
    /// 关闭系统代理
    Off,
    /// 查看系统代理状态
    Status,
    /// 直接把系统代理指向某个上游（不经过 pswitch）
    Use {
        /// 上游名字，或 host:port
        target: String,
        /// 系统 bypass 有 pswitch 未包含项时如何处理（默认交互询问）
        #[arg(long, value_enum)]
        bypass: Option<BypassMode>,
    },
    /// 查看系统 bypass 列表，或导入到 pswitch 配置
    Bypass {
        /// 把系统项并入 pswitch 配置
        #[arg(long, conflicts_with = "overwrite")]
        merge: bool,
        /// 用系统列表覆盖 pswitch 配置
        #[arg(long)]
        overwrite: bool,
    },
}

pub fn run() -> u8 {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    if no_proxy_rejects_separator(&raw) {
        eprintln!("{}", NO_PROXY_USAGE);
        return 2;
    }
    let cli = Cli::parse();
    let code = match cli.cmd {
        Cmd::Serve { foreground, debug } => serve(foreground, debug),
        Cmd::Version => {
            // 纯查询，不应该顺手创建配置文件
            println!("pswitch {}", env!("CARGO_PKG_VERSION"));
            0
        }
        Cmd::Completion {
            shell,
            print,
            uninstall,
        } => {
            // 只是装补全，同样不该创建配置文件
            completion::run(shell.as_deref(), print, uninstall)
        }
        other => {
            if config::ensure_config() {
                println!(
                    "已创建配置文件: {}（还没有上游，用 pswitch add 添加）",
                    config::config_path().display()
                );
            }
            dispatch(other)
        }
    };
    code.clamp(0, 255) as u8
}

fn dispatch(cmd: Cmd) -> i32 {
    match cmd {
        Cmd::Serve { .. } | Cmd::Version => 0,
        Cmd::Start => cmd_start(),
        Cmd::Stop => cmd_stop(),
        Cmd::Restart => {
            cmd_stop();
            cmd_start()
        }
        Cmd::Status => cmd_status(),
        Cmd::List => cmd_list(),
        Cmd::Env => cmd_env(),
        Cmd::Install => cmd_install(),
        Cmd::Uninstall => cmd_uninstall(),
        Cmd::Use { target } => cmd_use(&target),
        Cmd::Add { name, addr } => cmd_add(&name, &addr),
        Cmd::Remove { name } => cmd_remove(&name),
        Cmd::Priority { name, pos } => cmd_priority(name.as_deref(), pos),
        Cmd::Enable { name } => set_enabled(&name, true),
        Cmd::Disable { name } => set_enabled(&name, false),
        Cmd::Test { timeout } => cmd_test(timeout),
        Cmd::Logs { lines } => cmd_logs(lines),
        Cmd::System { action } => cmd_system(action),
        Cmd::Lan { action } => cmd_lan(action),
        Cmd::NoProxy { action } => cmd_no_proxy(action),
        Cmd::Completion { .. } => 0,
    }
}

// --------------------------------------------------------------------------
// 小工具
// --------------------------------------------------------------------------

fn block_on<F: std::future::Future>(fut: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("创建 tokio runtime 失败")
        .block_on(fut)
}

fn require_upstreams(cfg: &Config, action: &str) -> bool {
    if config::has_upstreams(cfg) {
        return true;
    }
    println!("还没有配置任何上游，拒绝{}。", action);
    println!("先添加一个，例如:");
    println!("  pswitch add local 127.0.0.1:17890");
    println!("{}", config::config_hint());
    false
}

fn require_enabled_upstreams(cfg: &Config, action: &str) -> bool {
    if !config::enabled_upstreams(cfg).is_empty() {
        return true;
    }
    println!("所有上游都被禁用了，拒绝{}。", action);
    println!("先启用一个，例如: pswitch enable <名字>");
    println!("{}", config::config_hint());
    false
}

fn live_probe(cfg: &Config) -> Vec<Health> {
    let enabled = config::enabled_upstreams(cfg);
    let url = cfg.probe_url.clone();
    let timeout = cfg.probe_timeout;
    block_on(async move {
        let mut handles = Vec::with_capacity(enabled.len());
        for u in &enabled {
            let addr = u.addr.clone();
            let url = url.clone();
            handles.push(tokio::spawn(async move {
                probe::probe_full(&addr, &url, timeout).await
            }));
        }
        let mut out = Vec::with_capacity(handles.len());
        for h in handles {
            out.push(h.await.unwrap_or_default());
        }
        out
    })
}

/// auto 选路：先 HTTP 通，再 TCP 通，最后退回第一个。
fn auto_pick(ups: &[Upstream], probes: &[Health]) -> Option<String> {
    for http in [true, false] {
        for (u, h) in ups.iter().zip(probes.iter()) {
            let ok = if http { h.http } else { h.tcp };
            if ok {
                return Some(u.name.clone());
            }
        }
    }
    ups.first().map(|u| u.name.clone())
}

// --------------------------------------------------------------------------
// 进程管理
// --------------------------------------------------------------------------

fn serve(foreground: bool, debug: bool) -> i32 {
    crate::logging::init(config::log_path(), foreground, debug);
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("pswitch")
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("初始化运行时失败: {}", e);
            return 1;
        }
    };
    rt.block_on(crate::proxy::serve_main())
}

fn cmd_start() -> i32 {
    let cfg = config::load_config();
    if !cfg.is_direct() {
        if !require_upstreams(&cfg, "启动") {
            return 1;
        }
        if !require_enabled_upstreams(&cfg, "启动") {
            return 1;
        }
    }
    if let Some(pid) = util::daemon_running() {
        println!("已经在运行 (pid {})", pid);
        return 0;
    }
    let _ = std::fs::create_dir_all(config::home());
    let (host, port) = match util::split_hostport(&cfg.listen) {
        Ok(v) => v,
        Err(e) => {
            println!("{}", e);
            return 1;
        }
    };

    if launchd::installed() {
        match launchd::bootstrap() {
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr).to_string();
                if !out.status.success() && !stderr.contains("already bootstrapped") {
                    println!("launchctl 启动失败: {}", stderr.trim());
                    return 1;
                }
            }
            Err(e) => {
                println!("launchctl 启动失败: {}", e);
                return 1;
            }
        }
    } else {
        let file = match std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(config::log_path())
        {
            Ok(f) => f,
            Err(e) => {
                println!("无法打开日志 {}: {}", config::log_path().display(), e);
                return 1;
            }
        };
        let out = match file.try_clone() {
            Ok(f) => f,
            Err(e) => {
                println!("启动失败: {}", e);
                return 1;
            }
        };
        let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("pswitch"));
        let mut child = ProcessCommand::new(exe);
        child
            .arg("serve")
            .stdin(Stdio::null())
            .stdout(Stdio::from(out))
            .stderr(Stdio::from(file));
        unsafe {
            child.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        if let Err(e) = child.spawn() {
            println!("启动失败: {}", e);
            return 1;
        }
    }

    for _ in 0..60 {
        std::thread::sleep(Duration::from_millis(100));
        if let Some(pid) = util::daemon_running() {
            if util::port_open(&host, port, Duration::from_millis(400)) {
                println!("已启动 (pid {})，监听 {}:{}", pid, host, port);
                return 0;
            }
        }
    }
    println!("启动失败或超时，看日志: {}", config::log_path().display());
    1
}

fn cmd_stop() -> i32 {
    if launchd::installed() {
        // 先摘掉 launchd 作业，否则 KeepAlive 会立刻把它拉起来
        let _ = launchd::bootout();
    }
    let Some(pid) = util::daemon_running() else {
        println!("没有在运行");
        return 0;
    };
    for _ in 0..50 {
        if !util::pid_alive(pid) {
            println!("已停止");
            return 0;
        }
        unsafe {
            libc::kill(pid as libc::pid_t, libc::SIGTERM);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    unsafe {
        libc::kill(pid as libc::pid_t, libc::SIGKILL);
    }
    std::thread::sleep(Duration::from_millis(50));
    if util::pid_alive(pid) {
        println!("已强制停止");
    } else {
        println!("进程已退出");
    }
    0
}

// --------------------------------------------------------------------------
// 状态 / 上游管理
// --------------------------------------------------------------------------

fn cmd_status() -> i32 {
    let cfg = config::load_config();
    let st = config::read_state();
    let pid = util::daemon_running();
    let (host, port) = match util::split_hostport(&cfg.listen) {
        Ok(v) => v,
        Err(e) => {
            println!("{}", e);
            return 1;
        }
    };
    let check_host = if host == "0.0.0.0" || host == "::" {
        "127.0.0.1"
    } else {
        host.as_str()
    };
    let listening = pid.is_some() && util::port_open(check_host, port, Duration::from_millis(400));

    println!("pswitch");
    println!("  配置文件  {}", config::config_path().display());
    match pid {
        Some(pid) => println!("  守护进程  运行中 (pid {})", pid),
        None => println!("  守护进程  未运行  → pswitch start"),
    }
    println!(
        "  监听      {}  {}",
        cfg.listen,
        if listening { "可连接" } else { "不可连接" }
    );
    if !util::is_loopback_host(&host) {
        println!("  允许来源  {}", allow_text(&cfg.allow_cidrs));
        if !cfg.deny_cidrs.is_empty() {
            println!("  拒绝来源  {}", list_text(&cfg.deny_cidrs, "无"));
        }
    }

    let direct = cfg.is_direct();

    if !config::has_upstreams(&cfg) {
        if direct {
            println!("  模式      direct 全部直连");
            println!("  当前出口  direct（直接连接目标，不使用上游）");
        }
        println!("  上游      未配置  → pswitch add <名字> <host:port>");
        return 0;
    }

    let enabled = config::enabled_upstreams(&cfg);
    let probes = live_probe(&cfg);
    let health: HashMap<String, Health> = enabled
        .iter()
        .map(|u| u.name.clone())
        .zip(probes.iter().cloned())
        .collect();

    let active: Option<String> = if direct {
        println!("  模式      direct 全部直连");
        println!("  当前出口  direct（直接连接目标，不使用上游）");
        None
    } else {
        let interval = cfg.health_check_interval.max(2);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        let fresh = pid.is_some() && (now - st.updated) < (15.0f64).max(3.0 * interval as f64);
        let state_active_ok = st
            .active
            .as_ref()
            .map(|a| health.contains_key(a))
            .unwrap_or(false);
        let manual_ok = cfg
            .active
            .as_ref()
            .map(|a| health.contains_key(a))
            .unwrap_or(false);

        let active = if fresh && st.mode.as_deref() == Some(cfg.mode.as_str()) && state_active_ok {
            st.active.clone()
        } else if cfg.is_manual() && manual_ok {
            cfg.active.clone()
        } else {
            auto_pick(&enabled, &probes)
        };

        println!(
            "  模式      {}",
            if cfg.is_manual() {
                "manual 固定"
            } else {
                "auto 自动选择"
            }
        );
        if enabled.is_empty() {
            println!("  当前上游  -（所有上游都已禁用）");
        } else {
            println!("  当前上游  {}", active.as_deref().unwrap_or("-"));
            if let Some(manual_target) = cfg.active.as_deref() {
                if cfg.is_manual() && !health.contains_key(manual_target) {
                    println!(
                        "  说明      manual 目标 {} 已禁用或不存在，按 auto 顺序选择",
                        manual_target
                    );
                }
            }
        }
        active
    };

    println!("  上游列表");
    for u in &cfg.upstreams {
        let mark = if active.as_deref() == Some(u.name.as_str()) {
            "*"
        } else {
            " "
        };
        if !u.enabled {
            println!("   {} {:<12} {:<24} 已禁用", mark, u.name, u.addr);
            continue;
        }
        let h = health.get(&u.name).cloned().unwrap_or_default();
        let state = if h.http {
            format!("OK        {:>3}ms", h.ms.unwrap_or(0))
        } else if h.tcp {
            "TCP only".to_string()
        } else {
            "DOWN".to_string()
        };
        println!("   {} {:<12} {:<24} {}", mark, u.name, u.addr, state);
    }
    0
}

fn cmd_use(target: &str) -> i32 {
    let mut cfg = config::load_config();
    if target == "direct" {
        cfg.mode = "direct".to_string();
        let _ = config::save_config(&cfg);
        util::signal_daemon(libc::SIGHUP);
        println!("已切换为 direct：所有请求直接连目标，不经过任何上游");
        return 0;
    }
    if !config::has_upstreams(&cfg) {
        println!("还没有配置任何上游。先 pswitch add <名字> <host:port>");
        return 1;
    }
    if target == "auto" {
        cfg.mode = "auto".to_string();
        let _ = config::save_config(&cfg);
        util::signal_daemon(libc::SIGHUP);
        println!("已切换为 auto：按顺序自动选择第一个可用的上游");
        return 0;
    }
    let Some(u) = config::find_upstream(&cfg, target).cloned() else {
        let names = config::enabled_upstreams(&cfg)
            .iter()
            .map(|x| x.name.clone())
            .collect::<Vec<_>>()
            .join(", ");
        let names = if names.is_empty() {
            "无（都被禁用了）".to_string()
        } else {
            names
        };
        println!("没有这个上游: {}\n可选: {}, auto, direct", target, names);
        return 1;
    };
    if !u.enabled {
        println!("{} 已被禁用，先 pswitch enable {}", u.name, u.name);
        return 1;
    }
    cfg.mode = "manual".to_string();
    cfg.active = Some(u.name.clone());
    let _ = config::save_config(&cfg);
    util::signal_daemon(libc::SIGHUP);
    println!("已切换: {} -> {}", u.name, u.addr);
    0
}

fn cmd_list() -> i32 {
    let cfg = config::load_config();
    if !config::has_upstreams(&cfg) {
        println!("还没有配置任何上游。用 pswitch add <名字> <host:port> 添加。");
        return 0;
    }
    let active = config::read_state().active;
    for (i, u) in cfg.upstreams.iter().enumerate() {
        let mark = if active.as_deref() == Some(u.name.as_str()) {
            "*"
        } else {
            " "
        };
        let tag = if u.enabled { "" } else { "  已禁用" };
        println!(" {} {}. {:<12} {}{}", mark, i + 1, u.name, u.addr, tag);
    }
    0
}

fn cmd_add(name: &str, addr: &str) -> i32 {
    let mut cfg = config::load_config();
    if let Err(e) = util::split_hostport(addr) {
        println!("{}", e);
        return 1;
    }
    if config::find_upstream(&cfg, name).is_some() {
        println!("名字已存在: {}", name);
        return 1;
    }
    cfg.upstreams.push(Upstream {
        name: name.to_string(),
        addr: addr.to_string(),
        enabled: true,
    });
    if cfg.active.as_deref().is_none_or(|s| s.is_empty()) {
        cfg.active = Some(name.to_string());
    }
    let _ = config::save_config(&cfg);
    util::signal_daemon(libc::SIGHUP);
    println!("已添加: {} -> {}", name, addr);
    if cfg.upstreams.len() == 1 {
        println!("现在可以启动了: pswitch start");
    }
    0
}

fn cmd_remove(name: &str) -> i32 {
    let mut cfg = config::load_config();
    let before = cfg.upstreams.len();
    cfg.upstreams.retain(|u| u.name != name);
    if cfg.upstreams.len() == before {
        println!("没有这个上游: {}", name);
        return 1;
    }
    if cfg.active.as_deref() == Some(name) {
        cfg.mode = "auto".to_string();
        let enabled = config::enabled_upstreams(&cfg);
        cfg.active = enabled
            .first()
            .map(|u| u.name.clone())
            .or_else(|| cfg.upstreams.first().map(|u| u.name.clone()));
    }
    let _ = config::save_config(&cfg);
    util::signal_daemon(libc::SIGHUP);
    println!("已删除: {}", name);
    0
}

fn cmd_priority(name: Option<&str>, pos: Option<usize>) -> i32 {
    let mut cfg = config::load_config();
    if cfg.upstreams.is_empty() {
        println!("还没有配置任何上游。用 pswitch add <名字> <host:port> 添加。");
        return 0;
    }
    let Some(name) = name else {
        println!("优先级顺序（auto 从上到下取第一个可用的，禁用的跳过）：");
        for (i, u) in cfg.upstreams.iter().enumerate() {
            let tag = if u.enabled { "" } else { "  已禁用" };
            println!(" {}. {:<12} {:<24}{}", i + 1, u.name, u.addr, tag);
        }
        return 0;
    };

    let Some(cur) = cfg.upstreams.iter().position(|u| u.name == name) else {
        let names = cfg
            .upstreams
            .iter()
            .map(|x| x.name.clone())
            .collect::<Vec<_>>()
            .join(", ");
        println!("没有这个上游: {}\n可选: {}", name, names);
        return 1;
    };
    let Some(pos) = pos else {
        println!(
            "{} 当前优先级 {}/{}",
            cfg.upstreams[cur].name,
            cur + 1,
            cfg.upstreams.len()
        );
        return 0;
    };
    if pos < 1 || pos > cfg.upstreams.len() {
        println!("位置要在 1..{} 之间", cfg.upstreams.len());
        return 1;
    }
    if pos - 1 == cur {
        println!("{} 已经在第 {} 位", cfg.upstreams[cur].name, pos);
        return 0;
    }
    let u = cfg.upstreams.remove(cur);
    let moved_name = u.name.clone();
    let still_disabled = !u.enabled;
    cfg.upstreams.insert(pos - 1, u);
    let _ = config::save_config(&cfg);
    util::signal_daemon(libc::SIGHUP);
    let order = cfg
        .upstreams
        .iter()
        .map(|x| x.name.clone())
        .collect::<Vec<_>>()
        .join(" > ");
    println!("已把 {} 排到第 {} 位: {}", moved_name, pos, order);
    if still_disabled {
        println!(
            "注意：它当前是禁用状态，顺序不参与选路，先 pswitch enable {}",
            moved_name
        );
    }
    0
}

fn set_enabled(name: &str, enabled: bool) -> i32 {
    let mut cfg = config::load_config();
    let Some(idx) = cfg.upstreams.iter().position(|u| u.name == name) else {
        let names = cfg
            .upstreams
            .iter()
            .map(|x| x.name.clone())
            .collect::<Vec<_>>();
        let names = if names.is_empty() {
            "无".to_string()
        } else {
            names.join(", ")
        };
        println!("没有这个上游: {}\n可选: {}", name, names);
        return 1;
    };
    if cfg.upstreams[idx].enabled == enabled {
        println!(
            "{} 已经是{}状态",
            cfg.upstreams[idx].name,
            if enabled { "启用" } else { "禁用" }
        );
        return 0;
    }
    cfg.upstreams[idx].enabled = enabled;
    let addr = cfg.upstreams[idx].addr.clone();
    let u_name = cfg.upstreams[idx].name.clone();
    let _ = config::save_config(&cfg);
    util::signal_daemon(libc::SIGHUP);

    if enabled {
        println!("已启用: {} -> {}", u_name, addr);
        return 0;
    }
    println!(
        "已禁用: {} -> {}（配置保留，不参与 use / auto / 故障转移）",
        u_name, addr
    );
    if config::enabled_upstreams(&cfg).is_empty() {
        if cfg.is_direct() {
            println!("警告：所有上游都已禁用；direct 模式不受影响，切回 auto/manual 前需启用一个。");
        } else {
            println!("警告：所有上游都已禁用，转发会全部失败。启用一个: pswitch enable <名字>");
        }
    } else if cfg.is_manual() && cfg.active.as_deref() == Some(u_name.as_str()) {
        println!("注意：它正是当前 manual 固定的上游，守护进程会暂时改用其它可用上游。");
    }
    0
}

// --------------------------------------------------------------------------
// LAN 监听 / 允许来源
// --------------------------------------------------------------------------

fn allow_text(entries: &[String]) -> String {
    if entries.is_empty() {
        "无（仅本机可连接）".to_string()
    } else {
        entries.join(", ")
    }
}

fn lan_mode(host: &str) -> &'static str {
    if util::is_loopback_host(host) {
        "仅本机"
    } else if host == "0.0.0.0" || host == "::" {
        "LAN 已开启"
    } else {
        "自定义地址"
    }
}

fn list_text(entries: &[String], empty: &str) -> String {
    if entries.is_empty() {
        empty.to_string()
    } else {
        entries.join(", ")
    }
}

fn print_list(entries: &[String], title: &str, empty: &str) -> i32 {
    if entries.is_empty() {
        println!("{}: {}", title, empty);
        return 0;
    }
    println!("{}:", title);
    for entry in entries {
        println!("  {}", entry);
    }
    0
}

fn cmd_lan(action: LanAction) -> i32 {
    let cfg = config::load_config();
    match action {
        LanAction::Status => lan_status(&cfg),
        LanAction::Allow { entries, clear } => lan_set_list(cfg, entries, clear, true),
        LanAction::Deny { entries, clear } => lan_set_list(cfg, entries, clear, false),
        LanAction::On { entries } => lan_on(cfg, entries),
        LanAction::Off => lan_off(cfg),
    }
}

fn lan_on(mut cfg: Config, entries: Vec<String>) -> i32 {
    let (host, port) = match util::split_hostport(&cfg.listen) {
        Ok(v) => v,
        Err(e) => {
            println!("{}", e);
            return 1;
        }
    };
    if !entries.is_empty() {
        match util::normalize_cidrs(&entries) {
            Ok(v) => cfg.allow_cidrs = v,
            Err(e) => {
                println!("{}", e);
                return 1;
            }
        }
    } else if cfg.allow_cidrs.is_empty() {
        println!("为安全起见，开启 LAN 监听前请指定允许来源，可给任意多个 IP 或网段，例如:");
        println!("  pswitch lan on 192.168.3.0/24");
        println!("  pswitch lan on 192.168.3.40 10.0.0.8");
        return 1;
    }

    let code = apply_listen(&cfg, &format!("0.0.0.0:{}", port));
    if code != 0 {
        return code;
    }
    if host == "0.0.0.0" {
        println!("LAN 监听已开启: 0.0.0.0:{}", port);
    } else {
        println!("已开启 LAN 监听: 0.0.0.0:{}", port);
    }
    println!(
        "允许来源: {}（本机始终允许，其余来源拒绝）",
        cfg.allow_cidrs.join(", ")
    );
    0
}

fn lan_off(cfg: Config) -> i32 {
    let (host, port) = match util::split_hostport(&cfg.listen) {
        Ok(v) => v,
        Err(e) => {
            println!("{}", e);
            return 1;
        }
    };
    if util::is_loopback_host(&host) {
        println!("当前已只监听本机: {}", cfg.listen);
        return 0;
    }
    let code = apply_listen(&cfg, &format!("127.0.0.1:{}", port));
    if code != 0 {
        return code;
    }
    println!("已关闭 LAN 监听: 127.0.0.1:{}（仅本机可连接）", port);
    0
}

fn lan_set_list(mut cfg: Config, entries: Vec<String>, clear: bool, is_allow: bool) -> i32 {
    if clear && !entries.is_empty() {
        println!("--clear 不能和 IP / 网段一起使用");
        return 2;
    }
    let (title, suffix, empty) = if is_allow {
        ("允许来源", "（本机始终允许）", "未配置（仅本机可连接）")
    } else {
        ("拒绝来源", "（优先级高于允许来源）", "未配置")
    };
    if !clear && entries.is_empty() {
        let current = if is_allow {
            &cfg.allow_cidrs
        } else {
            &cfg.deny_cidrs
        };
        return print_list(current, title, empty);
    }

    let normalized = if clear {
        Vec::new()
    } else {
        match util::normalize_cidrs(&entries) {
            Ok(v) => v,
            Err(e) => {
                println!("{}", e);
                return 1;
            }
        }
    };
    if is_allow {
        cfg.allow_cidrs = normalized.clone();
    } else {
        cfg.deny_cidrs = normalized.clone();
    }
    let _ = config::save_config(&cfg);
    util::signal_daemon(libc::SIGHUP);

    if normalized.is_empty() {
        println!("已清空{}", title);
    } else {
        println!("{}: {}{}", title, normalized.join(", "), suffix);
    }
    if let Ok((host, _)) = util::split_hostport(&cfg.listen) {
        if util::is_loopback_host(&host) {
            println!("当前只监听本机，这项设置会在 pswitch lan on 后生效");
        } else if is_allow && normalized.is_empty() {
            println!("注意：当前监听 LAN 地址，允许来源为空，只有本机能连接");
        }
    }
    0
}

fn lan_status(cfg: &Config) -> i32 {
    let host = match util::split_hostport(&cfg.listen) {
        Ok((host, _)) => host,
        Err(e) => {
            println!("{}", e);
            return 1;
        }
    };
    println!("pswitch lan");
    println!("  监听      {}  （{}）", cfg.listen, lan_mode(&host));
    println!("  允许来源  {}", allow_text(&cfg.allow_cidrs));
    println!("  拒绝来源  {}", list_text(&cfg.deny_cidrs, "无"));
    match util::daemon_running() {
        Some(pid) => println!("  守护进程  运行中 (pid {})", pid),
        None => println!("  守护进程  未运行"),
    }
    0
}

// apply_listen 写入配置；监听地址变化且守护进程在跑时重启以生效。
fn apply_listen(cfg: &Config, new_listen: &str) -> i32 {
    let old_listen = cfg.listen.clone();
    let mut next = cfg.clone();
    next.listen = new_listen.to_string();
    let _ = config::save_config(&next);
    if new_listen == old_listen {
        util::signal_daemon(libc::SIGHUP);
        return 0;
    }
    if util::daemon_running().is_some() {
        println!("监听地址已变更，正在重启守护进程…");
        cmd_stop();
        return cmd_start();
    }
    0
}

// --------------------------------------------------------------------------
// 其他命令
// --------------------------------------------------------------------------

/// `--` 只允许出现在 add/remove/set 的项列表里并被忽略。
fn no_proxy_rejects_separator(raw: &[String]) -> bool {
    if raw.first().map(String::as_str) != Some("no-proxy") {
        return false;
    }
    let rest = &raw[1..];
    let Some(first) = rest.first() else {
        return false;
    };
    if first == "--" {
        return true;
    }
    if first == "-h" || first == "--help" {
        return false;
    }
    matches!(first.as_str(), "list" | "clear") && rest[1..].iter().any(|a| a == "--")
}

const NO_PROXY_USAGE: &str = "用法: pswitch no-proxy [list]
      pswitch no-proxy add <项...>
      pswitch no-proxy remove <项...>
      pswitch no-proxy set <项...>
      pswitch no-proxy clear";

/// 把命令行参数拆成 no_proxy 项：支持逗号分隔，拒绝空白。
fn parse_no_proxy_entries(raw: &[String]) -> Result<Vec<String>, String> {
    let mut entries = Vec::new();
    for arg in raw {
        for part in arg.split(',') {
            let entry = part.trim();
            if entry.is_empty() {
                continue;
            }
            if entry.chars().any(char::is_whitespace) {
                return Err(format!("no_proxy 项不能包含空白: {:?}", entry));
            }
            if entry.starts_with('-') {
                return Err(format!("no_proxy 项不能以 - 开头: {:?}", entry));
            }
            entries.push(entry.to_string());
        }
    }
    Ok(config::normalize_no_proxy(entries.iter().map(String::as_str)))
}

/// 按大小写不敏感删除，返回保留项与被删除项。
fn remove_no_proxy(current: &[String], entries: &[String]) -> (Vec<String>, Vec<String>) {
    let keys: HashSet<String> = entries.iter().map(|e| e.to_lowercase()).collect();
    let mut kept = Vec::new();
    let mut removed = Vec::new();
    for entry in current {
        if keys.contains(&entry.to_lowercase()) {
            removed.push(entry.clone());
        } else {
            kept.push(entry.clone());
        }
    }
    (kept, removed)
}

fn print_no_proxy(items: &[String]) {
    let text = if items.is_empty() {
        "（空）".to_string()
    } else {
        items.join(", ")
    };
    println!("pswitch no_proxy: {}", text);
}

fn cmd_no_proxy(action: Option<NoProxyAction>) -> i32 {
    let (action, raw): (&str, Vec<String>) = match action.unwrap_or(NoProxyAction::List) {
        NoProxyAction::List => ("list", Vec::new()),
        NoProxyAction::Clear => ("clear", Vec::new()),
        NoProxyAction::Add { entries } => ("add", entries),
        NoProxyAction::Remove { entries } => ("remove", entries),
        NoProxyAction::Set { entries } => ("set", entries),
    };
    let entries = match parse_no_proxy_entries(&raw) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("{}", e);
            return 2;
        }
    };
    if matches!(action, "add" | "remove" | "set") && entries.is_empty() {
        eprintln!("{}", NO_PROXY_USAGE);
        return 2;
    }

    let mut cfg = config::load_config();
    let current = cfg.no_proxy.clone();
    if action == "list" {
        print_no_proxy(&current);
        return 0;
    }

    let current_keys: HashSet<String> = current.iter().map(|e| e.to_lowercase()).collect();
    let next = match action {
        "clear" => {
            println!("已清空 no_proxy");
            Vec::new()
        }
        "set" => {
            println!("已设置: {}", entries.join(", "));
            entries
        }
        "add" => {
            let added: Vec<String> = entries
                .iter()
                .filter(|e| !current_keys.contains(&e.to_lowercase()))
                .cloned()
                .collect();
            let existing: Vec<String> = entries
                .iter()
                .filter(|e| current_keys.contains(&e.to_lowercase()))
                .cloned()
                .collect();
            if !added.is_empty() {
                println!("已添加: {}", added.join(", "));
            }
            if !existing.is_empty() {
                println!("已存在: {}", existing.join(", "));
            }
            config::no_proxy_union(&current, &entries)
        }
        _ => {
            let (next, removed) = remove_no_proxy(&current, &entries);
            let missing: Vec<String> = entries
                .iter()
                .filter(|e| !current_keys.contains(&e.to_lowercase()))
                .cloned()
                .collect();
            if !removed.is_empty() {
                println!("已移除: {}", removed.join(", "));
            }
            if !missing.is_empty() {
                println!("未找到: {}", missing.join(", "));
            }
            next
        }
    };

    let changed = next != current;
    if changed {
        cfg.no_proxy = next.clone();
        if let Err(e) = config::save_config(&cfg) {
            println!("保存配置失败: {}", e);
            return 1;
        }
    } else {
        println!("配置未变化");
    }
    print_no_proxy(&next);
    if changed {
        println!("提示: 执行 pswitch system on 写入系统代理 bypass（删除项需确认或用 --bypass overwrite）");
    }
    0
}

fn cmd_env() -> i32 {
    let cfg = config::load_config();
    let (mut host, port) = match util::split_hostport(&cfg.listen) {
        Ok(v) => v,
        Err(e) => {
            println!("{}", e);
            return 1;
        }
    };
    if host == "0.0.0.0" || host == "::" {
        host = "127.0.0.1".to_string();
    }
    let addr = format!("{}:{}", host, port);
    let proxy = format!("http://{}", addr);
    let socks = format!("socks5://{}", addr);
    let no_proxy = config::no_proxy_join(&cfg.no_proxy);
    for line in [
        format!("export http_proxy=\"{}\"", proxy),
        format!("export https_proxy=\"{}\"", proxy),
        format!("export HTTP_PROXY=\"{}\"", proxy),
        format!("export HTTPS_PROXY=\"{}\"", proxy),
        format!("export all_proxy=\"{}\"", socks),
        format!("export ALL_PROXY=\"{}\"", socks),
        format!("export no_proxy=\"{}\"", no_proxy),
        format!("export NO_PROXY=\"{}\"", no_proxy),
    ] {
        println!("{}", line);
    }
    0
}

fn cmd_test(timeout: f64) -> i32 {
    let cfg = config::load_config();
    if !cfg.is_direct() && !require_upstreams(&cfg, "测试") {
        return 1;
    }
    let (mut host, port) = match util::split_hostport(&cfg.listen) {
        Ok(v) => v,
        Err(e) => {
            println!("{}", e);
            return 1;
        }
    };
    if host == "0.0.0.0" || host == "::" {
        host = "127.0.0.1".to_string();
    }
    let proxy_url = format!("http://{}:{}", host, port);
    let proxy = match ureq::Proxy::new(&proxy_url) {
        Ok(p) => p,
        Err(e) => {
            println!("FAIL 代理地址无效: {}", e);
            return 1;
        }
    };
    let agent = ureq::AgentBuilder::new()
        .proxy(proxy)
        .timeout(Duration::from_secs_f64(timeout.max(0.001)))
        .build();

    let mut ok_all = true;
    for url in [
        "http://connectivitycheck.gstatic.com/generate_204",
        "https://www.gstatic.com/generate_204",
    ] {
        let t0 = Instant::now();
        match agent.get(url).call() {
            Ok(resp) => println!(
                "OK   {}  {}  {}ms",
                url,
                resp.status(),
                t0.elapsed().as_millis()
            ),
            Err(e) => {
                ok_all = false;
                println!("FAIL {}  {}", url, e);
            }
        }
    }
    let st = config::read_state();
    if let Some(active) = st.active {
        println!(
            "实际出口: {} ({})",
            active,
            st.active_addr.unwrap_or_default()
        );
    }
    if ok_all {
        0
    } else {
        1
    }
}

fn cmd_logs(lines: usize) -> i32 {
    let path = config::log_path();
    let Ok(text) = std::fs::read_to_string(&path) else {
        println!("暂无日志: {}", path.display());
        return 0;
    };
    let all: Vec<&str> = text.lines().collect();
    let start = all.len().saturating_sub(lines);
    for line in &all[start..] {
        println!("{}", line);
    }
    println!(
        "\n(日志文件: {}，实时跟踪: tail -f {})",
        path.display(),
        path.display()
    );
    0
}

fn cmd_install() -> i32 {
    let cfg = config::load_config();
    if !cfg.is_direct() {
        if !require_upstreams(&cfg, "安装开机自启") {
            return 1;
        }
        if !require_enabled_upstreams(&cfg, "安装开机自启") {
            return 1;
        }
    }
    if !cfg!(target_os = "macos") {
        println!("仅支持 macOS 的 launchd");
        return 1;
    }
    if let Err(e) = launchd::write_plist() {
        println!("写入 plist 失败: {}", e);
        return 1;
    }
    let _ = launchd::bootout();
    match launchd::bootstrap() {
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr).to_string();
            if !out.status.success() && !stderr.contains("already bootstrapped") {
                println!("launchctl 失败: {}", stderr.trim());
                return 1;
            }
        }
        Err(e) => {
            println!("launchctl 失败: {}", e);
            return 1;
        }
    }
    let (host, port) = match util::split_hostport(&cfg.listen) {
        Ok(v) => v,
        Err(e) => {
            println!("{}", e);
            return 1;
        }
    };
    for _ in 0..100 {
        if let Some(pid) = util::daemon_running() {
            if util::port_open(&host, port, Duration::from_millis(400)) {
                println!(
                    "已安装开机自启并启动 (pid {})，监听 {}:{}",
                    pid, host, port
                );
                println!("plist: {}", launchd::plist_path().display());
                println!("停止并禁用: pswitch uninstall");
                return 0;
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    println!(
        "已安装开机自启: {}（进程尚未就绪，看日志 {}）",
        launchd::plist_path().display(),
        config::log_path().display()
    );
    println!("停止并禁用: pswitch uninstall");
    0
}

fn cmd_uninstall() -> i32 {
    let _ = launchd::bootout();
    launchd::remove_plist();
    cmd_stop();
    println!("已卸载开机自启");
    0
}

// --------------------------------------------------------------------------
// macOS 系统代理
// --------------------------------------------------------------------------

/// 把 system use 的参数解析成 host:port：上游名字优先，否则按 host:port 直接使用。
fn resolve_system_target(cfg: &Config, target: &str) -> Result<(String, u16), String> {
    if let Some(u) = cfg.upstreams.iter().find(|u| u.name == target) {
        if !u.enabled {
            return Err(format!("{} 已被禁用，先 pswitch enable {}", u.name, u.name));
        }
        return util::split_hostport(&u.addr);
    }
    match util::split_hostport(target) {
        Ok(v) => Ok(v),
        Err(_) => {
            let names = if cfg.upstreams.is_empty() {
                "无".to_string()
            } else {
                cfg.upstreams
                    .iter()
                    .map(|u| u.name.clone())
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            Err(format!(
                "没有这个上游也不是合法地址: {}\n可选: {}，或直接给 host:port",
                target, names
            ))
        }
    }
}

fn join_or_empty(items: &[String]) -> String {
    if items.is_empty() {
        "（空）".to_string()
    } else {
        items.join(", ")
    }
}

/// 对系统 bypass 与 pswitch 配置做差异处理，返回要写入系统的列表。
/// 返回 None 表示取消或无法继续。
fn resolve_bypass(cfg: &mut Config, svc: &str, mode: Option<BypassMode>) -> Option<Vec<String>> {
    let configured = cfg.no_proxy.clone();
    let Some(system_list) = system_proxy::system_bypass(svc) else {
        if matches!(mode, Some(BypassMode::Overwrite)) {
            println!("无法读取系统 bypass 列表，按 --bypass overwrite 用 pswitch 配置写入");
            return Some(configured);
        }
        println!("无法读取系统 bypass 列表，已中止（不会覆盖系统列表）；确认要覆盖可改用 --bypass overwrite");
        return None;
    };
    let extras = config::no_proxy_missing(&system_list, &configured);
    if extras.is_empty() {
        return Some(configured);
    }

    println!("系统 bypass 有 pswitch 未包含的项: {}", extras.join(", "));
    let do_merge = |cfg: &mut Config| -> Option<Vec<String>> {
        let merged = config::no_proxy_union(&configured, &system_list);
        cfg.no_proxy = merged.clone();
        if let Err(e) = config::save_config(cfg) {
            cfg.no_proxy = configured.clone();
            println!("保存配置失败: {}", e);
            return None;
        }
        println!("已并入 pswitch 配置: {}", join_or_empty(&merged));
        Some(merged)
    };
    match mode {
        Some(BypassMode::Merge) => return do_merge(cfg),
        Some(BypassMode::Overwrite) => {
            println!("按 pswitch 配置写入，系统独有项将被丢弃");
            return Some(configured);
        }
        None => {}
    }
    if !system_proxy::is_tty() {
        println!("非交互环境：请用 --bypass merge（并入配置）或 --bypass overwrite（丢弃系统项）");
        return None;
    }

    println!("  [m] 并入 pswitch 配置并应用");
    println!("  [o] 用 pswitch 配置覆盖系统（丢弃上述项）");
    println!("  [c] 取消");
    loop {
        use std::io::Write;
        print!("选择 [m/o/c]: ");
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        match std::io::stdin().read_line(&mut line) {
            Ok(0) | Err(_) => {
                println!();
                return None;
            }
            Ok(_) => {}
        }
        match line.trim().to_lowercase().as_str() {
            "m" | "merge" => return do_merge(cfg),
            "o" | "overwrite" => {
                println!("按 pswitch 配置写入，系统独有项将被丢弃");
                return Some(configured);
            }
            "c" | "cancel" | "" => {
                println!("已取消");
                return None;
            }
            _ => println!("请输入 m、o 或 c"),
        }
    }
}

fn cmd_system_bypass(cfg: &Config, merge: bool, overwrite: bool) -> i32 {
    let Some(svc) = system_proxy::active_network_service() else {
        println!("找不到当前活动的网络服务");
        return 1;
    };
    let configured = cfg.no_proxy.clone();
    let Some(system_list) = system_proxy::system_bypass(&svc) else {
        println!("无法读取系统 bypass 列表");
        return 1;
    };
    if merge {
        let mut next = cfg.clone();
        next.no_proxy = config::no_proxy_union(&configured, &system_list);
        if let Err(e) = config::save_config(&next) {
            println!("保存配置失败: {}", e);
            return 1;
        }
        println!(
            "pswitch no_proxy 已并入系统项: {}",
            join_or_empty(&next.no_proxy)
        );
        println!("执行 pswitch system on 让系统代理生效");
        return 0;
    }
    if overwrite {
        let mut next = cfg.clone();
        next.no_proxy = system_list.clone();
        if let Err(e) = config::save_config(&next) {
            println!("保存配置失败: {}", e);
            return 1;
        }
        println!(
            "pswitch no_proxy 已被系统列表覆盖: {}",
            join_or_empty(&next.no_proxy)
        );
        println!("执行 pswitch system on 让系统代理生效");
        return 0;
    }
    println!("pswitch no_proxy: {}", join_or_empty(&configured));
    println!("系统 bypass（{}）: {}", svc, join_or_empty(&system_list));
    let system_only = config::no_proxy_missing(&system_list, &configured);
    let pswitch_only = config::no_proxy_missing(&configured, &system_list);
    println!(
        "系统独有: {}",
        if system_only.is_empty() {
            "无".to_string()
        } else {
            system_only.join(", ")
        }
    );
    println!(
        "pswitch 独有: {}",
        if pswitch_only.is_empty() {
            "无".to_string()
        } else {
            pswitch_only.join(", ")
        }
    );
    0
}

fn cmd_system_use(cfg: &mut Config, target: &str, bypass: Option<BypassMode>) -> i32 {
    let (host, port) = match resolve_system_target(cfg, target) {
        Ok(v) => v,
        Err(msg) => {
            println!("{}", msg);
            return 1;
        }
    };
    let Some(svc) = system_proxy::active_network_service() else {
        println!("找不到当前活动的网络服务");
        return 1;
    };
    let Some(no_proxy) = resolve_bypass(cfg, &svc, bypass) else {
        return 1;
    };
    if let Err(e) = system_proxy::apply_system_proxy(&svc, &host, port, &no_proxy) {
        println!("{}", e);
        return 1;
    }
    if cfg.upstreams.iter().any(|u| u.name == target) {
        println!(
            "系统代理（{}）已直接指向上游 {} ({}:{})",
            svc, target, host, port
        );
    } else {
        println!("系统代理（{}）已直接指向 {}:{}", svc, host, port);
    }
    println!("注意：这不经过 pswitch，use / 故障转移都不生效；恢复本地端口: pswitch system on");
    0
}

fn cmd_system(action: SystemAction) -> i32 {
    let mut cfg = config::load_config();
    match &action {
        SystemAction::Bypass { merge, overwrite } => {
            if *merge && *overwrite {
                println!("--merge 与 --overwrite 只能选一个");
                return 2;
            }
            return cmd_system_bypass(&cfg, *merge, *overwrite);
        }
        SystemAction::Use { target, bypass } => {
            return cmd_system_use(&mut cfg, target, *bypass);
        }
        _ => {}
    }
    if !cfg.is_direct() && !require_upstreams(&cfg, "修改系统代理") {
        return 1;
    }
    let is_on = matches!(&action, SystemAction::On { .. });
    if is_on && util::daemon_running().is_none() {
        println!("守护进程未运行，先 pswitch start 或 pswitch install");
        return 1;
    }
    if is_on && !cfg.is_direct() && !require_enabled_upstreams(&cfg, "开启系统代理") {
        return 1;
    }
    let Some(svc) = system_proxy::active_network_service() else {
        println!("找不到当前活动的网络服务");
        return 1;
    };
    let (mut host, port) = match util::split_hostport(&cfg.listen) {
        Ok(v) => v,
        Err(e) => {
            println!("{}", e);
            return 1;
        }
    };
    if host == "0.0.0.0" {
        host = "127.0.0.1".to_string();
    }

    match action {
        SystemAction::On { bypass } => {
            let Some(no_proxy) = resolve_bypass(&mut cfg, &svc, bypass) else {
                return 1;
            };
            if let Err(e) = system_proxy::apply_system_proxy(&svc, &host, port, &no_proxy) {
                println!("{}", e);
                return 1;
            }
            println!("系统代理（{}）已指向 {}:{}", svc, host, port);
        }
        SystemAction::Off => {
            if let Err(e) = system_proxy::apply_commands(&system_proxy::off_commands(&svc)) {
                println!("{}", e);
                return 1;
            }
            println!("系统代理（{}）已关闭", svc);
        }
        SystemAction::Status => {
            for (kind, flag) in [
                ("HTTP", "-getwebproxy"),
                ("HTTPS", "-getsecurewebproxy"),
                ("SOCKS", "-getsocksfirewallproxy"),
            ] {
                let data = system_proxy::get_proxy(flag, &svc).unwrap_or_default();
                let get = |key: &str| {
                    data.iter()
                        .find(|(k, _)| k == key)
                        .map(|(_, v)| v.clone())
                        .unwrap_or_default()
                };
                let state = if get("Enabled") == "Yes" {
                    "开"
                } else {
                    "关"
                };
                println!("  {:<6}{}  {}:{}", kind, state, get("Server"), get("Port"));
            }
        }
        // 上面已经提前返回，这里只是为了穷尽匹配
        SystemAction::Use { .. } | SystemAction::Bypass { .. } => {}
    }
    0
}

#[cfg(test)]
mod no_proxy_tests {
    use super::*;

    #[test]
    fn parse_splits_trims_and_dedupes() {
        let got = parse_no_proxy_entries(&[
            "*.corp.example,10.0.0.0/8".to_string(),
            " localhost ".to_string(),
            "LOCALHOST".to_string(),
        ])
        .unwrap();
        assert_eq!(got, vec!["*.corp.example", "10.0.0.0/8", "localhost"]);
    }

    #[test]
    fn parse_rejects_inner_whitespace() {
        assert!(parse_no_proxy_entries(&["bad entry".to_string()]).is_err());
    }

    #[test]
    fn parse_rejects_leading_dash() {
        assert!(parse_no_proxy_entries(&["--help".to_string()]).is_err());
    }

    #[test]
    fn parse_skips_empty_parts() {
        let got = parse_no_proxy_entries(&[",,a,,".to_string(), " , ".to_string()]).unwrap();
        assert_eq!(got, vec!["a"]);
    }

    #[test]
    fn separator_rules() {
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(no_proxy_rejects_separator(&args(&["no-proxy", "--", "clear"])));
        assert!(no_proxy_rejects_separator(&args(&["no-proxy", "clear", "--"])));
        assert!(no_proxy_rejects_separator(&args(&["no-proxy", "list", "--"])));
        assert!(no_proxy_rejects_separator(&args(&["no-proxy", "--"])));
        assert!(!no_proxy_rejects_separator(&args(&["no-proxy", "add", "--", "a"])));
        assert!(!no_proxy_rejects_separator(&args(&["no-proxy", "--help"])));
        assert!(!no_proxy_rejects_separator(&args(&["system", "on"])));
    }

    #[test]
    fn remove_is_case_insensitive() {
        let (kept, removed) = remove_no_proxy(
            &[
                "127.0.0.1".to_string(),
                "localhost".to_string(),
                "*.corp.example".to_string(),
            ],
            &["LOCALHOST".to_string(), "missing".to_string()],
        );
        assert_eq!(kept, vec!["127.0.0.1", "*.corp.example"]);
        assert_eq!(removed, vec!["localhost"]);
    }
}

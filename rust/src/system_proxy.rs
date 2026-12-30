//! 系统代理指向：macOS 用 networksetup，Linux/GNOME 用 gsettings。

use std::process::Command;
#[cfg(target_os = "macos")]
use std::process::Output;

#[cfg(target_os = "macos")]
/// 当前默认路由对应的网络服务名（例如 "Wi-Fi"）。
pub fn active_network_service() -> Option<String> {
    let out = Command::new("route")
        .args(["-n", "get", "default"])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let iface = text.lines().find_map(|line| {
        line.split_once("interface:")
            .map(|(_, rest)| rest.trim().to_string())
    })?;
    if iface.is_empty() {
        return None;
    }

    let order = Command::new("networksetup")
        .arg("-listnetworkserviceorder")
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&order.stdout);
    let mut service: Option<String> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(name) = parse_service_line(trimmed) {
            service = Some(name);
            continue;
        }
        if let Some(current) = &service {
            if let Some(pos) = trimmed.find("Device:") {
                let dev = trimmed[pos + "Device:".len()..]
                    .split(')')
                    .next()
                    .unwrap_or("")
                    .trim();
                if dev == iface {
                    return Some(current.clone());
                }
            }
        }
    }
    None
}

/// 匹配 "(1) Wi-Fi" / "(*1) Wi-Fi" 这类服务行。
#[cfg(target_os = "macos")]
fn parse_service_line(line: &str) -> Option<String> {
    let rest = line.strip_prefix('(')?;
    let close = rest.find(')')?;
    let num = &rest[..close];
    let num = num.strip_prefix('*').unwrap_or(num);
    if num.is_empty() || !num.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let name = rest[close + 1..].trim();
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

#[cfg(target_os = "macos")]
pub fn networksetup(args: &[String]) -> std::io::Result<Output> {
    Command::new("networksetup").args(args).output()
}

/// 读取系统 bypass 列表；读取失败（含错误输出）返回 None。
#[cfg(target_os = "macos")]
pub fn system_bypass(svc: &str) -> Option<Vec<String>> {
    let out = networksetup(&["-getproxybypassdomains".to_string(), svc.to_string()]).ok()?;
    if !out.status.success() {
        return None;
    }
    // 无授权 / 非 GUI 会话时可能把错误写到 stderr，退出码仍为 0。
    if !String::from_utf8_lossy(&out.stderr).trim().is_empty() {
        return None;
    }
    parse_bypass(&String::from_utf8_lossy(&out.stdout))
}

#[cfg(target_os = "macos")]
pub fn parse_bypass(out: &str) -> Option<Vec<String>> {
    let mut entries = Vec::new();
    for line in out.lines() {
        let entry = line.trim();
        if entry.is_empty() {
            continue;
        }
        let low = entry.to_lowercase();
        // 空列表时输出 "There aren't any bypass domains set on ..."
        if low.starts_with("there ") && low.contains("bypass") {
            continue;
        }
        if !valid_bypass_entry(entry) {
            return None;
        }
        entries.push(entry);
    }
    Some(crate::config::normalize_no_proxy(entries))
}

#[cfg(target_os = "macos")]
fn valid_bypass_entry(entry: &str) -> bool {
    if entry.is_empty() || entry.chars().any(char::is_whitespace) {
        return false;
    }
    if entry
        .chars()
        .any(|c| matches!(c, '(' | ')' | '"' | '\'' | ',' | ';'))
    {
        return false;
    }
    !matches!(
        entry.to_lowercase().as_str(),
        "error" | "failed" | "null" | "none"
    )
}

pub fn is_tty() -> bool {
    use std::io::IsTerminal;
    std::io::stdin().is_terminal()
}

#[cfg(target_os = "macos")]
pub fn set_commands(svc: &str, host: &str, port: u16, no_proxy: &[String]) -> Vec<Vec<String>> {
    let p = port.to_string();
    let mut bypass = vec!["-setproxybypassdomains".to_string(), svc.to_string()];
    if no_proxy.is_empty() {
        // man networksetup：传 Empty 才会清空旧列表。
        bypass.push("Empty".to_string());
    } else {
        bypass.extend(no_proxy.iter().cloned());
    }
    vec![
        vec![
            "-setwebproxy".to_string(),
            svc.to_string(),
            host.to_string(),
            p.clone(),
        ],
        vec![
            "-setsecurewebproxy".to_string(),
            svc.to_string(),
            host.to_string(),
            p.clone(),
        ],
        vec![
            "-setsocksfirewallproxy".to_string(),
            svc.to_string(),
            host.to_string(),
            p.clone(),
        ],
        bypass,
    ]
}

/// 逐条执行 networksetup 命令，任一失败即返回错误。
#[cfg(target_os = "macos")]
pub fn apply_commands(commands: &[Vec<String>]) -> Result<(), String> {
    for args in commands {
        let out = networksetup(args)
            .map_err(|e| format!("networksetup {} 失败: {}", args.join(" "), e))?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let detail = if stderr.is_empty() {
                String::from_utf8_lossy(&out.stdout).trim().to_string()
            } else {
                stderr
            };
            return Err(if detail.is_empty() {
                format!("networksetup {} 失败", args.join(" "))
            } else {
                format!("networksetup {} 失败: {}", args.join(" "), detail)
            });
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
pub fn apply_system_proxy(
    svc: &str,
    host: &str,
    port: u16,
    no_proxy: &[String],
) -> Result<(), String> {
    apply_commands(&set_commands(svc, host, port, no_proxy))
}

#[cfg(target_os = "macos")]
pub fn off_commands(svc: &str) -> Vec<Vec<String>> {
    vec![
        vec![
            "-setwebproxystate".to_string(),
            svc.to_string(),
            "off".to_string(),
        ],
        vec![
            "-setsecurewebproxystate".to_string(),
            svc.to_string(),
            "off".to_string(),
        ],
        vec![
            "-setsocksfirewallproxystate".to_string(),
            svc.to_string(),
            "off".to_string(),
        ],
    ]
}

/// 读取某一类代理状态，返回 (key, value) 原始字符串。
#[cfg(target_os = "macos")]
pub fn get_proxy(flag: &str, svc: &str) -> Option<Vec<(String, String)>> {
    let out = networksetup(&[flag.to_string(), svc.to_string()]).ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    Some(
        text.lines()
            .filter_map(|line| {
                line.split_once(':')
                    .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
            })
            .collect(),
    )
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn parse_bypass_handles_empty_message() {
        assert_eq!(
            parse_bypass("There aren't any bypass domains set on Wi-Fi.\n"),
            Some(Vec::new())
        );
    }

    #[test]
    fn parse_bypass_trims_and_dedupes() {
        let got = parse_bypass("127.0.0.1\n\nlocalhost\n*.local\nLOCALHOST\n");
        assert_eq!(
            got,
            Some(vec![
                "127.0.0.1".to_string(),
                "localhost".to_string(),
                "*.local".to_string()
            ])
        );
    }

    #[test]
    fn parse_bypass_rejects_error_text() {
        assert_eq!(parse_bypass("AuthorizationCreate() failed: -60008\n"), None);
    }

    #[test]
    fn set_commands_clears_empty_bypass_with_empty_keyword() {
        let cmds = set_commands("Wi-Fi", "127.0.0.1", 17000, &[]);
        let bypass = cmds.last().expect("bypass command");
        assert_eq!(
            bypass,
            &vec![
                "-setproxybypassdomains".to_string(),
                "Wi-Fi".to_string(),
                "Empty".to_string()
            ]
        );
    }
}

// --------------------------------------------------------------------------
// Linux / GNOME（gsettings）
// --------------------------------------------------------------------------

#[cfg(target_os = "linux")]
const GNOME_PROXY_SCHEMA: &str = "org.gnome.system.proxy";

#[cfg(target_os = "linux")]
fn gsettings_command() -> Command {
    let mut cmd = Command::new("gsettings");
    // 从 ssh / systemd user 等非图形会话调用时可能没有 DBUS_SESSION_BUS_ADDRESS。
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
        let uid = unsafe { libc::getuid() };
        cmd.env(
            "DBUS_SESSION_BUS_ADDRESS",
            format!("unix:path=/run/user/{}/bus", uid),
        );
    }
    cmd
}

#[cfg(target_os = "linux")]
fn gsettings_get(schema: &str, key: &str) -> Option<String> {
    let out = gsettings_command()
        .args(["get", schema, key])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// GNOME gsettings 可用时返回展示用的服务标签。
#[cfg(target_os = "linux")]
pub fn active_network_service() -> Option<String> {
    gsettings_get(GNOME_PROXY_SCHEMA, "mode")?;
    Some("GNOME".to_string())
}

/// 把 GVariant 字符串数组（如 `['localhost', '127.0.0.0/8']`）解析成列表。
#[cfg(target_os = "linux")]
pub fn parse_gvariant_strings(out: &str) -> Option<Vec<String>> {
    let text = out.trim();
    let inner = text.strip_prefix("@as").unwrap_or(text).trim();
    let inner = inner.strip_prefix('[')?.strip_suffix(']')?;
    let mut items = Vec::new();
    let mut chars = inner.chars().peekable();
    loop {
        while matches!(chars.peek(), Some(c) if c.is_whitespace() || *c == ',') {
            chars.next();
        }
        if chars.peek().is_none() {
            break;
        }
        if chars.next()? != '\'' {
            return None;
        }
        let mut item = String::new();
        let mut closed = false;
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                item.push(chars.next()?);
            } else if ch == '\'' {
                closed = true;
                break;
            } else {
                item.push(ch);
            }
        }
        if !closed {
            return None;
        }
        items.push(item);
    }
    Some(crate::config::normalize_no_proxy(
        items.iter().map(|s| s.as_str()),
    ))
}

#[cfg(target_os = "linux")]
fn gvariant_string(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len() + 2);
    escaped.push('\'');
    for ch in value.chars() {
        if ch == '\\' || ch == '\'' {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped.push('\'');
    escaped
}

#[cfg(target_os = "linux")]
fn gvariant_string_array(items: &[String]) -> String {
    if items.is_empty() {
        return "@as []".to_string();
    }
    let joined = items
        .iter()
        .map(|s| gvariant_string(s))
        .collect::<Vec<_>>()
        .join(", ");
    format!("[{}]", joined)
}

#[cfg(target_os = "linux")]
pub fn system_bypass(_svc: &str) -> Option<Vec<String>> {
    let out = gsettings_get(GNOME_PROXY_SCHEMA, "ignore-hosts")?;
    parse_gvariant_strings(&out)
}

/// 生成 gsettings 命令参数列表（不含程序名）。
#[cfg(target_os = "linux")]
pub fn set_commands(_svc: &str, host: &str, port: u16, no_proxy: &[String]) -> Vec<Vec<String>> {
    let p = port.to_string();
    let bypass = gvariant_string_array(no_proxy);
    vec![
        vec![
            "set".into(),
            GNOME_PROXY_SCHEMA.into(),
            "mode".into(),
            "'manual'".into(),
        ],
        vec![
            "set".into(),
            "org.gnome.system.proxy.http".into(),
            "host".into(),
            gvariant_string(host),
        ],
        vec![
            "set".into(),
            "org.gnome.system.proxy.http".into(),
            "port".into(),
            p.clone(),
        ],
        vec![
            "set".into(),
            "org.gnome.system.proxy.https".into(),
            "host".into(),
            gvariant_string(host),
        ],
        vec![
            "set".into(),
            "org.gnome.system.proxy.https".into(),
            "port".into(),
            p.clone(),
        ],
        vec![
            "set".into(),
            "org.gnome.system.proxy.socks".into(),
            "host".into(),
            gvariant_string(host),
        ],
        vec![
            "set".into(),
            "org.gnome.system.proxy.socks".into(),
            "port".into(),
            p,
        ],
        vec![
            "set".into(),
            GNOME_PROXY_SCHEMA.into(),
            "ignore-hosts".into(),
            bypass,
        ],
    ]
}

/// 逐条执行 gsettings 命令，任一失败即返回错误。
#[cfg(target_os = "linux")]
pub fn apply_commands(commands: &[Vec<String>]) -> Result<(), String> {
    for args in commands {
        let out = gsettings_command()
            .args(args)
            .output()
            .map_err(|e| format!("gsettings {} 失败: {}", args.join(" "), e))?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let detail = if stderr.is_empty() {
                String::from_utf8_lossy(&out.stdout).trim().to_string()
            } else {
                stderr
            };
            return Err(if detail.is_empty() {
                format!("gsettings {} 失败", args.join(" "))
            } else {
                format!("gsettings {} 失败: {}", args.join(" "), detail)
            });
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub fn apply_system_proxy(
    svc: &str,
    host: &str,
    port: u16,
    no_proxy: &[String],
) -> Result<(), String> {
    apply_commands(&set_commands(svc, host, port, no_proxy))
}

#[cfg(target_os = "linux")]
pub fn off_commands(_svc: &str) -> Vec<Vec<String>> {
    vec![vec![
        "set".into(),
        GNOME_PROXY_SCHEMA.into(),
        "mode".into(),
        "'none'".into(),
    ]]
}

/// 读取某一类代理状态，兼容 cli.rs 传入的 macOS networksetup flag。
#[cfg(target_os = "linux")]
pub fn get_proxy(flag: &str, _svc: &str) -> Option<Vec<(String, String)>> {
    let schema = match flag {
        "-getwebproxy" => "org.gnome.system.proxy.http",
        "-getsecurewebproxy" => "org.gnome.system.proxy.https",
        "-getsocksfirewallproxy" => "org.gnome.system.proxy.socks",
        _ => return None,
    };
    let mode = gsettings_get(GNOME_PROXY_SCHEMA, "mode")?;
    let active = mode.trim_matches('\'') == "manual";
    let host = gsettings_get(schema, "host")?.trim_matches('\'').to_string();
    let port = gsettings_get(schema, "port")?;
    let enabled = active && !host.is_empty() && port != "0";
    Some(vec![
        (
            "Enabled".into(),
            if enabled { "Yes" } else { "No" }.into(),
        ),
        ("Server".into(), host),
        ("Port".into(), port),
    ])
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod unsupported {
    use super::*;

    pub fn active_network_service() -> Option<String> {
        None
    }
    pub fn system_bypass(_svc: &str) -> Option<Vec<String>> {
        None
    }
    pub fn set_commands(
        _svc: &str,
        _host: &str,
        _port: u16,
        _no_proxy: &[String],
    ) -> Vec<Vec<String>> {
        Vec::new()
    }
    pub fn apply_commands(_commands: &[Vec<String>]) -> Result<(), String> {
        Err("当前系统不支持修改系统代理（仅支持 macOS networksetup / Linux GNOME gsettings）".into())
    }
    pub fn apply_system_proxy(
        _svc: &str,
        _host: &str,
        _port: u16,
        _no_proxy: &[String],
    ) -> Result<(), String> {
        apply_commands(&[])
    }
    pub fn off_commands(_svc: &str) -> Vec<Vec<String>> {
        Vec::new()
    }
    pub fn get_proxy(_flag: &str, _svc: &str) -> Option<Vec<(String, String)>> {
        None
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub use unsupported::*;

#[cfg(all(test, target_os = "linux"))]
mod linux_tests {
    use super::*;

    #[test]
    fn parse_gvariant_strings_handles_empty_and_entries() {
        assert_eq!(parse_gvariant_strings("@as []"), Some(Vec::new()));
        assert_eq!(parse_gvariant_strings("[]"), Some(Vec::new()));
        assert_eq!(
            parse_gvariant_strings("['localhost', '127.0.0.0/8', '::1']"),
            Some(vec![
                "localhost".to_string(),
                "127.0.0.0/8".to_string(),
                "::1".to_string()
            ])
        );
    }

    #[test]
    fn parse_gvariant_strings_unescapes() {
        assert_eq!(
            parse_gvariant_strings(r"['a\'b', 'c\\d']"),
            Some(vec!["a'b".to_string(), r"c\d".to_string()])
        );
        assert_eq!(parse_gvariant_strings("['unterminated]"), None);
    }

    #[test]
    fn set_commands_sets_manual_proxy_and_bypass() {
        let cmds = set_commands(
            "GNOME",
            "127.0.0.1",
            17000,
            &["localhost".into(), "127.0.0.0/8".into()],
        );
        assert_eq!(cmds.len(), 8);
        assert_eq!(
            cmds[0],
            vec!["set", "org.gnome.system.proxy", "mode", "'manual'"]
        );
        assert_eq!(
            cmds[1],
            vec!["set", "org.gnome.system.proxy.http", "host", "'127.0.0.1'"]
        );
        assert_eq!(
            cmds.last().unwrap(),
            &vec![
                "set".to_string(),
                "org.gnome.system.proxy".into(),
                "ignore-hosts".into(),
                "['localhost', '127.0.0.0/8']".into(),
            ]
        );
        assert_eq!(
            set_commands("GNOME", "127.0.0.1", 17000, &[]).last().unwrap()[3],
            "@as []"
        );
    }
}

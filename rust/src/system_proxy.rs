//! macOS 系统代理指向（networksetup）。

use std::process::{Command, Output};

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

pub fn networksetup(args: &[String]) -> std::io::Result<Output> {
    Command::new("networksetup").args(args).output()
}

/// 读取系统 bypass 列表；读取失败（含错误输出）返回 None。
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

pub fn apply_system_proxy(
    svc: &str,
    host: &str,
    port: u16,
    no_proxy: &[String],
) -> Result<(), String> {
    apply_commands(&set_commands(svc, host, port, no_proxy))
}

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

#[cfg(test)]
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

//! Local control only: credentials remain in the login helper and UU backend.
mod broker;

use serde_json::{json, Value};
use std::{os::unix::process::CommandExt, path::Path, process::Command, time::Duration};

const HELP: &str = "uu-headless [ssh [--check] | terminal [--session ID] | list | kill ID...] [--device DEVICE]\n\n\
    ssh       通过 Windows SSH 到 Linux / SSH to Linux through Windows (default)\n\
    terminal  Windows PowerShell 终端 / Windows PowerShell terminal\n\
    list      列出现有会话 / List existing sessions\n\
    kill      结束指定会话 / End selected sessions\n\
    --check   检查 SSH 并输出 JSON / Check SSH and print JSON\n\
    Ctrl+]    断开并等待会话清理 / Disconnect and wait for session cleanup";

#[derive(Debug, PartialEq)]
enum Mode {
    Ssh(bool),

    Terminal(Option<u32>),

    List,

    Kill(Vec<u32>),
}

struct Options {
    mode: Mode,

    device: Option<String>,
}

/// Parse before reading configuration or starting a connection. Legacy terminal
/// flags remain accepted so existing Ghostty commands can become thin wrappers.
fn options(args: &[String]) -> Result<Options, String> {
    let mut words = Vec::new();
    let mut device = None;
    let mut index = 0;
    while index < args.len() {
        if args[index] == "--device" {
            index += 1;
            if device.is_some() || index == args.len() {
                return Err(HELP.into());
            }
            device = Some(args[index].clone());
        } else {
            words.push(args[index].as_str());
        }
        index += 1;
    }
    let mode = match words.as_slice() {
        [] | ["ssh"] => Mode::Ssh(false),
        ["--check"] | ["ssh", "--check"] => Mode::Ssh(true),
        ["terminal"] => Mode::Terminal(None),
        ["terminal", "--session", id] => Mode::Terminal(Some(session_id(id)?)),
        ["list"] | ["terminal", "--list"] => Mode::List,
        ["kill", ids @ ..] | ["terminal", "--kill", ids @ ..]
            if !ids.is_empty() && ids.len() <= 128 =>
        {
            Mode::Kill(
                ids.iter()
                    .map(|id| session_id(id))
                    .collect::<Result<_, _>>()?,
            )
        }
        _ => return Err(HELP.into()),
    };
    Ok(Options { mode, device })
}

fn session_id(value: &str) -> Result<u32, String> {
    value
        .parse::<u32>()
        .ok()
        .filter(|id| *id != 0)
        .ok_or_else(|| "会话 ID 无效 / Invalid terminal session ID".into())
}

fn configured_device(path: &Path) -> Result<String, String> {
    let bytes =
        std::fs::read(path).map_err(|_| "无法读取 config.json / Cannot read config.json")?;
    if bytes.len() > 65536 {
        return Err("配置过大 / Configuration is too large".into());
    }
    let config: Value =
        serde_json::from_slice(&bytes).map_err(|_| "config.json 格式无效 / Invalid config.json")?;
    config["uu_device_id"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| "缺少 uu_device_id / Missing uu_device_id".into())
}

fn run(root: &Path, options: Options) -> Result<(), String> {
    if !cfg!(target_os = "macos") {
        return Err("目前仅支持 macOS / This launcher currently supports macOS only".into());
    }
    let config = root.join("config.json");
    let device = match options.device {
        Some(device) => device,
        None => configured_device(&config)?,
    };
    if device.len() != 16
        || !device
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
    {
        return Err("UU 设备 ID 无效 / Invalid UU device ID".into());
    }
    let executable = root.join("bin/uuremote-viewer");
    if !executable.is_file() {
        return Err("请先构建 / Build first: python3 scripts/build.py".into());
    }
    let path = broker::ensure(root, &device)?;
    let mut command = Command::new(executable);
    match options.mode {
        Mode::List => {
            let reply = broker::request(&path, &json!("List"), Duration::from_secs(40))?;
            let rows = reply
                .get("Sessions")
                .and_then(Value::as_array)
                .ok_or("会话清单无效 / Invalid session-list reply")?;
            println!("{}", json!(rows));
            return Ok(());
        }
        Mode::Kill(ids) => {
            let reply = broker::request(&path, &json!({"Kill": ids}), Duration::from_secs(40))?;
            if reply.get("Killed") != Some(&json!(ids)) {
                return Err("结束会话未获确认 / Session termination was not acknowledged".into());
            }
            for id in ids {
                println!("{}", json!({"killed": id}));
            }
            return Ok(());
        }
        Mode::Terminal(session) => {
            command.arg("terminal-local").arg(path);
            if let Some(id) = session {
                command.arg(id.to_string());
            }
        }
        Mode::Ssh(check) => {
            command
                .arg("terminal-ssh-local")
                .arg(path)
                .arg(config)
                .arg(&device);
            if check {
                command.arg("--check");
            }
        }
    }
    // Replace the launcher rather than wrapping the terminal in another PTY.
    let _ = command.exec();
    Err("无法启动 Rust 终端 / Cannot start the Rust terminal".into())
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.iter().any(|value| value == "--help")
        || matches!(args.as_slice(), [value] if value == "help")
    {
        println!("{HELP}");
        return;
    }
    let result = options(&args).and_then(|options| {
        let check = matches!(options.mode, Mode::Ssh(true));
        let result = (|| {
            let executable = std::env::current_exe().map_err(|_| "Cannot locate uu-headless")?;
            let root = executable
                .parent()
                .and_then(Path::parent)
                .ok_or("Cannot locate project directory")?;
            run(root, options)
        })();
        // Successful exec replaces this process. Only setup failures return;
        // --check must still give automation a JSON result in that case.
        if check {
            if let Err(error) = &result {
                println!("{}", json!({"ok":false,"error":error}));
            }
        }
        result
    });
    if let Err(error) = result {
        eprintln!("UU terminal: {error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Invalid management commands fail before a broker or remote shell exists.
    #[test]
    fn reject_ambiguous_modes_and_invalid_session_ids() {
        for args in [
            vec!["kill"],
            vec!["kill", "0"],
            vec!["terminal", "--session", "4294967296"],
            vec!["terminal", "--check"],
            vec!["--device"],
            vec!["--device", "a", "--device", "b"],
            vec!["ssh", "extra"],
        ] {
            assert!(options(&args.into_iter().map(str::to_owned).collect::<Vec<_>>()).is_err());
        }
    }

    /// Old Windows flags and the new native spelling select the same operation.
    #[test]
    fn legacy_flags_preserve_the_selected_device_and_session() {
        let args = ["terminal", "--device", "synthetic", "--session", "7"].map(str::to_owned);
        let parsed = options(&args).unwrap();
        assert_eq!(parsed.mode, Mode::Terminal(Some(7)));
        assert_eq!(parsed.device.as_deref(), Some("synthetic"));
        assert_eq!(options(&["--check".into()]).unwrap().mode, Mode::Ssh(true));
    }
}

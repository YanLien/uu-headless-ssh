//! The public interface names a destination and an operation. Transport-specific
//! spellings remain accepted only to preserve previously installed scripts.
use std::path::PathBuf;

pub const HELP: &str = "uu — 通过 UU 连接远端终端 / Remote terminals over UU\n\n\
  uu devices [--json]                 查看 UU 设备 / Discover UU devices\n\
  uu targets [--json]                 查看命名目标 / Show configured destinations\n\
  uu connect [TARGET]                 连接目标终端 / Connect to a target\n\
  uu sessions [TARGET]                查看远端会话 / List remote sessions\n\
  uu attach TARGET SESSION            接入已有会话 / Attach to an existing session\n\
  uu close TARGET SESSION...          结束指定会话 / End selected sessions\n\
  uu disconnect [TARGET]             关闭空闲共享连接 / Close an idle shared connection\n\
  uu cleanup [TARGET]                补清确认归属的残留会话 / Recover owned orphaned sessions\n\
  uu cleanup [TARGET] --list         离线查看清理记录 / Inspect local cleanup records\n\
  uu cleanup TARGET --forget RECORD  忘记指定本地记录 / Forget a reviewed local record\n\
  uu check [TARGET]                   检查连接，返回 JSON / Check connection as JSON\n\n\
TARGET 可以是配置别名或 UU 设备 ID；省略时使用默认目标。\n\
TARGET is a configured alias or UU device ID; omitted targets use the default.\n\
全局选项 / Global options: --config PATH, --help, --version\n\
Ctrl+] 断开并等待本次会话清理 / Disconnect and wait for session cleanup.";

#[derive(Debug, PartialEq)]
pub enum Action {
    Connect,

    Sessions,

    Attach(u32),

    Close(Vec<u32>),

    Check,

    Disconnect,

    Devices,

    Targets,

    Cleanup(CleanupMode),

    /// Compatibility only: select the old Linux-through-Windows destination.
    LegacySsh(bool),
}

#[derive(Debug, PartialEq)]
pub enum CleanupMode {
    Recover,

    List,

    Forget(String),
}

#[derive(Debug)]
pub struct Options {
    pub action: Action,

    pub target: Option<String>,

    pub config: Option<PathBuf>,

    pub json: bool,

    pub legacy_device: Option<String>,

    pub legacy_terminal: bool,
}

fn session(value: &str) -> Result<u32, String> {
    value
        .parse::<u32>()
        .ok()
        .filter(|id| *id != 0)
        .ok_or_else(|| "会话 ID 无效 / Invalid session ID".into())
}

pub fn parse(args: &[String]) -> Result<Options, String> {
    let mut words = Vec::new();
    let (mut config, mut device, mut json) = (None, None, false);
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--config" | "--device" => {
                let flag = &args[index];
                index += 1;
                let value = args
                    .get(index)
                    .filter(|value| !value.starts_with('-'))
                    .ok_or(HELP)?;
                if flag == "--config" {
                    if config.replace(PathBuf::from(value)).is_some() {
                        return Err(HELP.into());
                    }
                } else if device.replace(value.to_owned()).is_some() {
                    return Err(HELP.into());
                }
            }
            "--json" => {
                if json {
                    return Err(HELP.into());
                }
                json = true;
            }
            _ => words.push(args[index].as_str()),
        }
        index += 1;
    }
    let (action, target) = match words.as_slice() {
        ["cleanup"] => (Action::Cleanup(CleanupMode::Recover), None),
        ["cleanup", "--list"] => (Action::Cleanup(CleanupMode::List), None),
        ["cleanup", target, "--list"] | ["cleanup", "--list", target] => {
            (Action::Cleanup(CleanupMode::List), Some((*target).into()))
        }
        ["cleanup", target, "--forget", record]
            if record.len() == 36 && record.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') =>
        {
            (
                Action::Cleanup(CleanupMode::Forget((*record).into())),
                Some((*target).into()),
            )
        }
        ["cleanup", target] => (
            Action::Cleanup(CleanupMode::Recover),
            Some((*target).into()),
        ),
        ["disconnect"] => (Action::Disconnect, None),
        ["disconnect", target] => (Action::Disconnect, Some((*target).into())),
        ["devices"] => (Action::Devices, None),
        ["targets"] => (Action::Targets, None),
        ["connect"] => (Action::Connect, None),
        ["connect", target] => (Action::Connect, Some((*target).to_owned())),
        ["sessions"] | ["list"] | ["terminal", "--list"] => (Action::Sessions, None),
        ["sessions", target] => (Action::Sessions, Some((*target).to_owned())),
        ["attach", target, id] => (Action::Attach(session(id)?), Some((*target).to_owned())),
        ["close", target, ids @ ..] if !ids.is_empty() && ids.len() <= 128 => (
            Action::Close(ids.iter().map(|id| session(id)).collect::<Result<_, _>>()?),
            Some((*target).to_owned()),
        ),
        ["check"] => (Action::Check, None),
        ["check", target] => (Action::Check, Some((*target).to_owned())),
        ["terminal"] => (Action::Connect, None),
        ["terminal", "--session", id] => (Action::Attach(session(id)?), None),
        ["kill", ids @ ..] | ["terminal", "--kill", ids @ ..]
            if !ids.is_empty() && ids.len() <= 128 =>
        {
            (
                Action::Close(ids.iter().map(|id| session(id)).collect::<Result<_, _>>()?),
                None,
            )
        }
        ["ssh"] => (Action::LegacySsh(false), None),
        ["ssh", "--check"] | ["--check"] => (Action::LegacySsh(true), None),
        _ => return Err(HELP.into()),
    };
    if target
        .as_ref()
        .is_some_and(|target| target.starts_with('-'))
        || device.is_some() && target.is_some()
        || device.is_some() && matches!(action, Action::Devices | Action::Targets)
        || json
            && !matches!(
                action,
                Action::Devices | Action::Targets | Action::Sessions | Action::Cleanup(_)
            )
    {
        return Err(HELP.into());
    }
    let legacy_terminal = words.first() == Some(&"terminal");
    json |= words.first() == Some(&"list");
    Ok(Options {
        action,
        target,
        config,
        json,
        legacy_device: device,
        legacy_terminal,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reject invalid operations before configuration, credentials, or UU IO.
    #[test]
    fn ambiguous_commands_and_invalid_sessions_are_rejected() {
        for args in [
            vec!["close", "pc"],
            vec!["attach", "pc", "0"],
            vec!["attach", "pc", "4294967296"],
            vec!["connect", "pc", "extra"],
            vec!["connect", "pc", "--device", "aaaaaaaaaaaaaaaa"],
            vec!["connect", "--json"],
            vec!["--config"],
            vec!["devices", "--json", "--json"],
            vec!["ssh", "--device", "a", "--device", "b"],
            vec!["cleanup", "pc", "--forget", "9"],
            vec!["cleanup", "pc", "--list", "extra"],
        ] {
            assert!(parse(&args.into_iter().map(str::to_owned).collect::<Vec<_>>()).is_err());
        }
    }

    /// New names and legacy scripts retain target/session selection semantics.
    #[test]
    fn named_targets_and_compatibility_arguments_are_preserved() {
        let options = parse(
            &["attach", "pc", "7", "--config", "/private/tmp/config.json"].map(str::to_owned),
        )
        .unwrap();
        assert_eq!(options.action, Action::Attach(7));
        assert_eq!(options.target.as_deref(), Some("pc"));
        let options = parse(
            &["terminal", "--device", "aaaaaaaaaaaaaaaa", "--session", "7"].map(str::to_owned),
        )
        .unwrap();
        assert_eq!(options.action, Action::Attach(7));
        assert_eq!(options.legacy_device.as_deref(), Some("aaaaaaaaaaaaaaaa"));
        assert_eq!(
            parse(&["--check".into()]).unwrap().action,
            Action::LegacySsh(true)
        );
    }

    /// Recovery, offline inspection and explicit local-record removal remain
    /// distinct actions, so inspection cannot accidentally start remote cleanup.
    #[test]
    fn cleanup_modes_preserve_offline_and_remote_selection() {
        let list = parse(&["cleanup", "pc", "--list", "--json"].map(str::to_owned)).unwrap();
        assert_eq!(list.action, Action::Cleanup(CleanupMode::List));
        assert_eq!(list.target.as_deref(), Some("pc"));
        assert!(list.json);
        assert_eq!(
            parse(&["cleanup".into()]).unwrap().action,
            Action::Cleanup(CleanupMode::Recover)
        );
        let record = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
        assert_eq!(
            parse(&["cleanup", "pc", "--forget", record].map(str::to_owned))
                .unwrap()
                .action,
            Action::Cleanup(CleanupMode::Forget(record.into()))
        );
    }
}

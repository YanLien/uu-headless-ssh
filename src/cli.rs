//! The public interface names a destination and an operation. Transport-specific
//! spellings remain accepted only to preserve previously installed scripts.
use std::path::PathBuf;

pub const HELP: &str = r#"uu — Remote terminals over UU

Usage: uu COMMAND [OPTIONS]

Connect
  login                              Sign in on this controller
  devices [--json]                   List devices on your UU account
  targets [--json]                   List configured aliases
  connect [TARGET] [--json]          Pick a device or connect directly
  shell [TARGET]                     Open or resume default/main
  check [TARGET]                     Check the terminal service (JSON)
  status [TARGET] [--json]           Inspect a local connection
  connections [--json]               Inspect all local connections
  disconnect [TARGET]                Stop an idle connection

Sessions and terminals
  session new [TARGET] NAME          Create a session group
  sessions [TARGET] [--json]         List groups and terminal counts
  session close [TARGET] NAME        Close a group and all its terminals
  terminal new SESSION [--name NAME] Create a terminal on the current device
  terminal new TARGET SESSION [NAME] Create a terminal on a specific device
  terminal list [TARGET] SESSION     List terminals in a group
  terminal attach [TARGET] SESSION NAME_OR_ID
  terminal close SESSION NAME_OR_ID
  terminal close TARGET SESSION NAME_OR_ID...

Run a command
  exec [TARGET] [OPTIONS] -- PROGRAM [ARGS...]
  exec [TARGET] [OPTIONS] --command SCRIPT
  exec [TARGET] [OPTIONS] --stdin
  Options: --cwd PATH, --shell auto|sh|powershell|pwsh|cmd,
           --timeout SECONDS, --output-limit BYTES, --json

Files
  ls TARGET REMOTE                   List a directory
  put TARGET LOCAL REMOTE            Upload a file
  get TARGET REMOTE LOCAL            Download a file
  rm TARGET REMOTE                   Delete a remote file
  Options: --timeout SECONDS, --json

Recovery
  cleanup [TARGET]                   Recover abandoned temporary terminals
  cleanup [TARGET] --list            Inspect local recovery records
  cleanup TARGET --forget RECORD     Remove one local record

TARGET is a configured alias or a UU device ID. Interactive connect opens
the device picker. Other commands prefer the current connection, then the
configured default or sole target. Press Ctrl+] to detach from a terminal.

Global options: --config PATH, --help, --version
Legacy new, attach, close, list and terminal commands address ungrouped terminals."#;

#[derive(Debug, PartialEq)]
pub enum Action {
    Connect,

    Shell,

    LegacyConnect,

    LegacySessions,

    Session(SessionOperation),

    Terminal(TerminalOperation),

    New,

    Sessions,

    Attach(u32),

    Close(Vec<u32>),

    Check,

    Status,

    Connections,

    Login,

    Disconnect,

    Devices,

    Targets,

    Cleanup(CleanupMode),

    Exec(ExecOptions),

    File(FileOptions),
}

#[derive(Debug, PartialEq)]
pub enum SessionOperation {
    New(String),

    Close(String),
}

#[derive(Debug, PartialEq)]
pub enum TerminalOperation {
    New {
        session: String,
        name: Option<String>,
    },

    List(String),

    Attach {
        session: String,
        terminal: String,
    },

    Close {
        session: String,
        terminals: Vec<String>,
    },
}

fn group(value: &str) -> Result<String, String> {
    if value.is_empty()
        || value.len() > 96
        || value == "."
        || value == ".."
        || !value
            .chars()
            .all(|c| c.is_alphanumeric() || "-_.".contains(c))
    {
        return Err("Invalid session name".into());
    }
    Ok(value.into())
}

fn terminal_name(value: &str) -> Result<String, String> {
    let name = group(value).map_err(|_| "Invalid terminal name".to_string())?;
    if name.starts_with('-') || name.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err("Terminal names cannot be numeric or start with -".into());
    }
    Ok(name)
}

fn terminal_selector(value: &str) -> Result<String, String> {
    if !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()) {
        terminal_id(value)?;
        Ok(value.into())
    } else {
        terminal_name(value)
    }
}

#[derive(Debug, PartialEq)]
pub enum FileKind {
    List,

    Remove,

    Put,

    Get,
}

#[derive(Debug, PartialEq)]
pub struct FileOptions {
    pub kind: FileKind,

    pub source: String,

    pub destination: Option<String>,

    pub timeout: u64,
}

#[derive(Debug, PartialEq)]
pub enum ExecInput {
    Stdin,

    Command(String),

    Argv(Vec<String>),
}

#[derive(Debug, PartialEq)]
pub struct ExecOptions {
    pub input: ExecInput,

    pub shell: String,

    pub timeout: u64,

    pub output_limit: usize,

    pub cwd: Option<String>,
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

fn terminal_id(value: &str) -> Result<u32, String> {
    value
        .parse::<u32>()
        .ok()
        .filter(|id| *id != 0)
        .ok_or_else(|| "Invalid terminal ID".into())
}

pub fn parse(args: &[String]) -> Result<Options, String> {
    let mut first = 0;
    while first < args.len() {
        match args[first].as_str() {
            "--config" | "--device" => first += 2,
            "--json" => first += 1,
            _ => break,
        }
    }
    if args.get(first).is_some_and(|word| word == "exec") {
        return parse_exec(args, first);
    }
    if args
        .get(first)
        .is_some_and(|word| ["ls", "put", "get", "rm"].contains(&word.as_str()))
    {
        return parse_file(args, first);
    }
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
        ["shell"] => (Action::Shell, None),
        ["shell", target] => (Action::Shell, Some((*target).into())),
        ["session", "new", name] => (Action::Session(SessionOperation::New(group(name)?)), None),
        ["session", "close", name] => {
            (Action::Session(SessionOperation::Close(group(name)?)), None)
        }
        ["terminal", "list", name] => (
            Action::Terminal(TerminalOperation::List(group(name)?)),
            None,
        ),
        ["terminal", "attach", session, id] => (
            Action::Terminal(TerminalOperation::Attach {
                session: group(session)?,
                terminal: terminal_selector(id)?,
            }),
            None,
        ),
        ["terminal", "close", session, id] => (
            Action::Terminal(TerminalOperation::Close {
                session: group(session)?,
                terminals: vec![terminal_selector(id)?],
            }),
            None,
        ),
        ["session", "new", target, name] => (
            Action::Session(SessionOperation::New(group(name)?)),
            Some((*target).into()),
        ),
        ["session", "list"] => (Action::Sessions, None),
        ["session", "list", target] => (Action::Sessions, Some((*target).into())),
        ["session", "close", target, name] => (
            Action::Session(SessionOperation::Close(group(name)?)),
            Some((*target).into()),
        ),
        ["terminal", "new", session] => (
            Action::Terminal(TerminalOperation::New {
                session: group(session)?,
                name: None,
            }),
            None,
        ),
        ["terminal", "new", session, "--name", name] => (
            Action::Terminal(TerminalOperation::New {
                session: group(session)?,
                name: Some(terminal_name(name)?),
            }),
            None,
        ),
        ["terminal", "new", target, session] => (
            Action::Terminal(TerminalOperation::New {
                session: group(session)?,
                name: None,
            }),
            Some((*target).into()),
        ),
        ["terminal", "new", target, session, name] => (
            Action::Terminal(TerminalOperation::New {
                session: group(session)?,
                name: Some(terminal_name(name)?),
            }),
            Some((*target).into()),
        ),
        ["terminal", "list", target, name] => (
            Action::Terminal(TerminalOperation::List(group(name)?)),
            Some((*target).into()),
        ),
        ["terminal", "attach", target, name, id] => (
            Action::Terminal(TerminalOperation::Attach {
                session: group(name)?,
                terminal: terminal_selector(id)?,
            }),
            Some((*target).into()),
        ),
        ["terminal", "close", target, name, ids @ ..] if !ids.is_empty() && ids.len() <= 128 => (
            Action::Terminal(TerminalOperation::Close {
                session: group(name)?,
                terminals: ids
                    .iter()
                    .map(|id| terminal_selector(id))
                    .collect::<Result<_, _>>()?,
            }),
            Some((*target).into()),
        ),
        ["new"] => (Action::New, None),
        ["new", target] => (Action::New, Some((*target).to_owned())),
        ["connect"] => (Action::Connect, None),
        ["connect", target] => (Action::Connect, Some((*target).to_owned())),
        ["sessions"] => (Action::Sessions, None),
        ["list"] | ["terminal", "--list"] => (Action::LegacySessions, None),
        ["sessions", target] => (Action::Sessions, Some((*target).to_owned())),
        ["attach", target, id] => (Action::Attach(terminal_id(id)?), Some((*target).to_owned())),
        ["close", target, ids @ ..] if !ids.is_empty() && ids.len() <= 128 => (
            Action::Close(
                ids.iter()
                    .map(|id| terminal_id(id))
                    .collect::<Result<_, _>>()?,
            ),
            Some((*target).to_owned()),
        ),
        ["status"] => (Action::Status, None),
        ["status", target] => (Action::Status, Some((*target).into())),
        ["login"] => (Action::Login, None),
        ["connections"] => (Action::Connections, None),
        ["check"] => (Action::Check, None),
        ["check", target] => (Action::Check, Some((*target).to_owned())),
        ["terminal"] => (Action::LegacyConnect, None),
        ["terminal", "--session", id] => (Action::Attach(terminal_id(id)?), None),
        ["kill", ids @ ..] | ["terminal", "--kill", ids @ ..]
            if !ids.is_empty() && ids.len() <= 128 =>
        {
            (
                Action::Close(
                    ids.iter()
                        .map(|id| terminal_id(id))
                        .collect::<Result<_, _>>()?,
                ),
                None,
            )
        }
        ["--check"] => (Action::Check, None),
        ["ssh", ..] => {
            return Err("SSH gateway entry removed; connect directly with uu connect TARGET".into())
        }
        _ => return Err(HELP.into()),
    };
    if target
        .as_ref()
        .is_some_and(|target| target.starts_with('-'))
        || device.is_some() && target.is_some()
        || device.is_some()
            && matches!(
                action,
                Action::Devices | Action::Targets | Action::Connections
            )
        || json
            && !matches!(
                action,
                Action::Devices
                    | Action::Targets
                    | Action::New
                    | Action::Sessions
                    | Action::LegacySessions
                    | Action::Connect
                    | Action::Session(_)
                    | Action::Terminal(
                        TerminalOperation::New { .. }
                            | TerminalOperation::List(_)
                            | TerminalOperation::Close { .. }
                    )
                    | Action::Cleanup(_)
                    | Action::Status
                    | Action::Connections
            )
    {
        return Err(HELP.into());
    }
    if action == Action::Login && (config.is_some() || device.is_some() || json) {
        return Err("Login does not use target config or JSON output; select local credential storage with UU_HEADLESS_AUTH_CONFIG".into());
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

/// File commands require an explicit destination target. `--` protects paths
/// beginning with dashes from interpretation as launcher options.
fn parse_file(args: &[String], command_index: usize) -> Result<Options, String> {
    let mut config = None;
    let mut json = false;
    let mut timeout = None;
    let mut words = Vec::new();
    let mut index = 0;
    while index < args.len() {
        if index == command_index {
            index += 1;
            continue;
        }
        match args[index].as_str() {
            "--" => {
                words.extend_from_slice(&args[index + 1..]);
                break;
            }
            "--json" => {
                if json {
                    return Err(HELP.into());
                }
                json = true;
            }
            "--config" | "--timeout" => {
                let flag = &args[index];
                index += 1;
                let value = args.get(index).ok_or(HELP)?.clone();
                let duplicate = if flag == "--config" {
                    config.replace(PathBuf::from(value)).is_some()
                } else {
                    timeout.replace(value).is_some()
                };
                if duplicate {
                    return Err(HELP.into());
                }
            }
            value if !value.starts_with('-') => words.push(value.into()),
            _ => return Err(HELP.into()),
        }
        index += 1;
    }
    let kind = match args[command_index].as_str() {
        "ls" => FileKind::List,
        "rm" => FileKind::Remove,
        "put" => FileKind::Put,
        _ => FileKind::Get,
    };
    let expected = if matches!(kind, FileKind::List | FileKind::Remove) {
        2
    } else {
        3
    };
    if words.len() != expected
        || words
            .iter()
            .any(|value| value.is_empty() || value.len() > 32768 || value.contains('\0'))
    {
        return Err(HELP.into());
    }
    let timeout = timeout
        .map_or(Ok(300), |value| value.parse::<u64>())
        .map_err(|_| "Invalid file timeout")?;
    if !(1..=86400).contains(&timeout) {
        return Err("Invalid file timeout".into());
    }
    Ok(Options {
        action: Action::File(FileOptions {
            kind,
            source: words[1].clone(),
            destination: words.get(2).cloned(),
            timeout,
        }),
        target: Some(words[0].clone()),
        config,
        json,
        legacy_device: None,
        legacy_terminal: false,
    })
}

/// Values and the literal tail after `--` are not local help requests.
pub fn wants_help(args: &[String]) -> bool {
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--" => return false,
            "--help" => return true,
            "--config" | "--device" | "--command" | "--shell" | "--timeout" | "--output-limit"
            | "--cwd" | "--forget" => index += 2,
            _ => index += 1,
        }
    }
    false
}

/// Exec owns its options and the literal argv after `--`; command arguments
/// named --help/--config must never be reinterpreted as local global options.
fn parse_exec(args: &[String], command_index: usize) -> Result<Options, String> {
    let mut options = Options {
        action: Action::Exec(ExecOptions {
            input: ExecInput::Stdin,
            shell: "auto".into(),
            timeout: 60,
            output_limit: 1024 * 1024,
            cwd: None,
        }),
        target: None,
        config: None,
        json: false,
        legacy_device: None,
        legacy_terminal: false,
    };
    let mut shell = None;
    let mut timeout = None;
    let mut limit = None;
    let mut cwd = None;
    let mut input = None;
    let mut index = 0;
    while index < args.len() {
        if index == command_index {
            index += 1;
            continue;
        }
        let word = &args[index];
        if word == "--" {
            if input.is_some() || index + 1 == args.len() {
                return Err(HELP.into());
            }
            input = Some(ExecInput::Argv(args[index + 1..].to_vec()));
            break;
        }
        match word.as_str() {
            "--json" => {
                if options.json {
                    return Err(HELP.into());
                }
                options.json = true;
            }
            "--stdin" => {
                if input.replace(ExecInput::Stdin).is_some() {
                    return Err(HELP.into());
                }
            }
            "--config" | "--command" | "--shell" | "--timeout" | "--output-limit" | "--cwd" => {
                index += 1;
                let value = args.get(index).ok_or(HELP)?.clone();
                let duplicate = match word.as_str() {
                    "--config" => options.config.replace(PathBuf::from(value)).is_some(),
                    "--command" => input.replace(ExecInput::Command(value)).is_some(),
                    "--shell" => shell.replace(value).is_some(),
                    "--timeout" => timeout.replace(value).is_some(),
                    "--output-limit" => limit.replace(value).is_some(),
                    "--cwd" => cwd.replace(value).is_some(),
                    _ => unreachable!(),
                };
                if duplicate {
                    return Err(HELP.into());
                }
            }
            value if !value.starts_with('-') && options.target.is_none() => {
                options.target = Some(value.into())
            }
            _ => return Err(HELP.into()),
        }
        index += 1;
    }
    let shell = shell.unwrap_or_else(|| "auto".into());
    if !["auto", "sh", "powershell", "pwsh", "cmd"].contains(&shell.as_str()) {
        return Err("Invalid execution shell".into());
    }
    let timeout = timeout
        .map_or(Ok(60), |value| value.parse::<u64>())
        .map_err(|_| "Invalid execution timeout")?;
    let output_limit = limit
        .map_or(Ok(1024 * 1024), |value| value.parse::<usize>())
        .map_err(|_| "Invalid output limit")?;
    if !(1..=86400).contains(&timeout) || !(1024..=16 * 1024 * 1024).contains(&output_limit) {
        return Err("Timeout or output limit is out of range".into());
    }
    let input = input.unwrap_or(ExecInput::Stdin);
    let bytes = match &input {
        ExecInput::Stdin => 0,
        ExecInput::Command(value) => value.len(),
        ExecInput::Argv(values) => values.iter().map(String::len).sum(),
    };
    if bytes > 16384 {
        return Err("Script arguments are too large; use --stdin".into());
    }
    options.action = Action::Exec(ExecOptions {
        input,
        shell,
        timeout,
        output_limit,
        cwd,
    });
    Ok(options)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Device-less controls retain both selectors without treating the group as a target.
    #[test]
    fn current_device_shell_and_terminal_operations() {
        for args in [
            vec!["shell"],
            vec!["terminal", "new", "dev", "--name", "main"],
            vec!["terminal", "attach", "dev", "main"],
            vec!["terminal", "close", "dev", "main"],
            vec!["session", "close", "dev"],
        ] {
            let words = args.into_iter().map(str::to_owned).collect::<Vec<_>>();
            assert!(parse(&words).unwrap().target.is_none());
        }
    }

    /// Reject invalid operations before configuration, credentials, or UU IO.
    #[test]
    fn ambiguous_commands_and_invalid_sessions_are_rejected() {
        for args in [
            vec!["close", "pc"],
            vec!["attach", "pc", "0"],
            vec!["attach", "pc", "4294967296"],
            vec!["connect", "pc", "extra"],
            vec!["connect", "pc", "--device", "aaaaaaaaaaaaaaaa"],
            vec!["terminal", "attach", "pc", "dev", "7", "--json"],
            vec!["--config"],
            vec!["devices", "--json", "--json"],
            vec!["ssh", "--device", "a", "--device", "b"],
            vec!["cleanup", "pc", "--forget", "9"],
            vec!["cleanup", "pc", "--list", "extra"],
        ] {
            assert!(parse(&args.into_iter().map(str::to_owned).collect::<Vec<_>>()).is_err());
        }
    }

    /// Names select a logical session independently of target and terminal id.
    #[test]
    fn session_and_terminal_layers_keep_their_own_selectors() {
        let options = parse(&["session", "new", "pc", "dev", "--json"].map(str::to_owned)).unwrap();
        assert_eq!(options.target.as_deref(), Some("pc"));
        assert_eq!(
            options.action,
            Action::Session(SessionOperation::New("dev".into()))
        );
        let options =
            parse(&["terminal", "attach", "pc", "dev", "2147483650"].map(str::to_owned)).unwrap();
        assert_eq!(
            options.action,
            Action::Terminal(TerminalOperation::Attach {
                session: "dev".into(),
                terminal: "2147483650".into()
            })
        );
        let options = parse(&["connect", "pc", "--json"].map(str::to_owned)).unwrap();
        assert_eq!(options.action, Action::Connect);
        assert!(options.json);
        for words in [
            vec!["session", "new", "pc", "../dev"],
            vec!["terminal", "new"],
            vec!["terminal", "close", "pc", "dev", "0"],
        ] {
            assert!(parse(
                &words
                    .iter()
                    .map(|word| word.to_string())
                    .collect::<Vec<_>>()
            )
            .is_err());
        }
    }

    /// Explicit names and numeric ids select terminals at the same position.
    #[test]
    fn terminal_names_and_ids_are_unambiguous() {
        let options = parse(&["terminal", "new", "pc", "dev", "api"].map(str::to_owned)).unwrap();
        assert_eq!(
            options.action,
            Action::Terminal(TerminalOperation::New {
                session: "dev".into(),
                name: Some("api".into())
            })
        );
        let options =
            parse(&["terminal", "attach", "pc", "dev", "api"].map(str::to_owned)).unwrap();
        assert_eq!(
            options.action,
            Action::Terminal(TerminalOperation::Attach {
                session: "dev".into(),
                terminal: "api".into()
            })
        );
        for words in [
            vec!["terminal", "new", "pc", "dev", "123"],
            vec!["terminal", "attach", "pc", "dev", "0"],
            vec!["terminal", "attach", "pc", "dev", "4294967296"],
        ] {
            assert!(parse(
                &words
                    .iter()
                    .map(|word| word.to_string())
                    .collect::<Vec<_>>()
            )
            .is_err());
        }
    }

    /// Persistent creation selects a target without requiring a local TTY.
    #[test]
    fn persistent_session_creation_accepts_default_or_named_target() {
        for args in [vec!["new"], vec!["new", "pc", "--json"]] {
            let options =
                parse(&args.iter().map(|word| word.to_string()).collect::<Vec<_>>()).unwrap();
            assert_eq!(options.action, Action::New);
            assert_eq!(options.json, args.contains(&"--json"));
        }
        for args in [vec!["new", "pc", "extra"], vec!["new", "--json", "--json"]] {
            assert!(parse(&args.iter().map(|word| word.to_string()).collect::<Vec<_>>()).is_err());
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
        assert_eq!(parse(&["--check".into()]).unwrap().action, Action::Check);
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

    /// Login selects local authentication storage, never a target route file.
    #[test]
    fn login_does_not_accept_routing_or_captured_json_options() {
        assert_eq!(parse(&["login".into()]).unwrap().action, Action::Login);
        for args in [
            vec!["login", "--json"],
            vec!["login", "--config", "route.json"],
            vec!["login", "pc"],
        ] {
            assert!(parse(&args.into_iter().map(str::to_owned).collect::<Vec<_>>()).is_err());
        }
        let options = parse(&["rm", "pc", "remote.bin", "--json"].map(str::to_owned)).unwrap();
        let Action::File(file) = options.action else {
            panic!()
        };
        assert_eq!(file.kind, FileKind::Remove);
        assert!(file.destination.is_none());
    }

    /// Positional file paths stay literal after `--`; target and timeout are
    /// validated before opening any connection or touching the remote filesystem.
    #[test]
    fn file_operations_preserve_paths_and_reject_ambiguous_requests() {
        let options =
            parse(&["put", "pc", "local file", "C:\\Temp\\雪.bin", "--json"].map(str::to_owned))
                .unwrap();
        assert_eq!(options.target.as_deref(), Some("pc"));
        let Action::File(file) = options.action else {
            panic!()
        };
        assert_eq!(file.kind, FileKind::Put);
        assert_eq!(file.destination.as_deref(), Some("C:\\Temp\\雪.bin"));
        let args = ["get", "--", "pc", "--help", "local"].map(str::to_owned);
        assert!(!wants_help(&args));
        assert!(parse(&args).is_ok());
        for words in [
            vec!["ls", "pc"],
            vec!["put", "pc", "one"],
            vec!["get", "pc", "a", "b", "--timeout", "0"],
            vec!["ls", "pc", "x", "--json", "--json"],
        ] {
            assert!(parse(&words.into_iter().map(str::to_owned).collect::<Vec<_>>()).is_err());
        }
    }

    /// Program arguments after `--` are literal, even when they look like the
    /// launcher's global flags. Script values also retain --help verbatim.
    #[test]
    fn exec_preserves_literal_argv_and_script_values() {
        let words = [
            "--config",
            "route.json",
            "exec",
            "pc",
            "--json",
            "--timeout",
            "9",
            "--",
            "program",
            "--help",
            "--config",
            "literal",
        ]
        .map(str::to_owned);
        assert!(!wants_help(&words));
        let options = parse(&words).unwrap();
        assert_eq!(options.target.as_deref(), Some("pc"));
        assert!(options.json);
        let Action::Exec(exec) = options.action else {
            panic!("missing exec action")
        };
        assert_eq!(exec.timeout, 9);
        assert_eq!(
            exec.input,
            ExecInput::Argv(vec![
                "program".into(),
                "--help".into(),
                "--config".into(),
                "literal".into()
            ])
        );
        let words = ["exec", "pc", "--command", "--help"].map(str::to_owned);
        assert!(!wants_help(&words));
        let Action::Exec(exec) = parse(&words).unwrap().action else {
            panic!()
        };
        assert_eq!(exec.input, ExecInput::Command("--help".into()));
        assert!(wants_help(&["exec", "--help"].map(str::to_owned)));
    }

    /// Defaults select piped input, with bounded execution/output; ambiguous
    /// input sources and invalid limits fail before any UU operation.
    #[test]
    fn exec_rejects_ambiguous_sources_and_unbounded_options() {
        let Action::Exec(exec) = parse(&["exec", "pc"].map(str::to_owned)).unwrap().action else {
            panic!()
        };
        assert_eq!(exec.input, ExecInput::Stdin);
        assert_eq!(exec.timeout, 60);
        for args in [
            vec!["exec", "pc", "--timeout", "0"],
            vec!["exec", "pc", "--timeout", "86401"],
            vec!["exec", "pc", "--command", "x", "--stdin"],
            vec!["exec", "pc", "--shell", "unsupported"],
            vec!["exec", "pc", "--"],
            vec!["exec", "pc", "--output-limit", "0"],
            vec!["exec", "pc", "--command", "x", "--", "program"],
        ] {
            assert!(parse(&args.into_iter().map(str::to_owned).collect::<Vec<_>>()).is_err());
        }
    }
}

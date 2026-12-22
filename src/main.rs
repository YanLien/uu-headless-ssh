//! User commands select a destination; route and UU lifecycle stay underneath.
mod broker;
mod catalog;
mod cli;
mod config;
mod platform;
mod process;
mod shell;

use cli::{Action, CleanupMode, ExecInput, FileKind, Options, SessionOperation, TerminalOperation};
use config::{Config, Connection};
use serde_json::{json, Value};
use std::{
    os::{fd::AsRawFd, unix::process::CommandExt},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

/// A legacy device flag remains a direct device selection. No command or alias
/// can turn this resolution into a connection through an intermediate host.
fn connection(config: &Config, options: &Options) -> Result<Connection, String> {
    if let Some(device) = &options.legacy_device {
        Config::default().resolve(Some(device))
    } else {
        if options.target.is_none()
            && !matches!(
                options.action,
                Action::Connect | Action::Cleanup(CleanupMode::Forget(_))
            )
        {
            if let Some(route) = config.current(&broker::connections()?)? {
                return Ok(route);
            }
        }
        config.resolve(options.target.as_deref())
    }
}

fn targets(config: &Config, json: bool) -> Result<(), String> {
    let rows = config.descriptions()?;
    if json {
        println!("{}", json!(rows));
        return Ok(());
    }
    println!("{:<18} {:<20} DEFAULT", "TARGET", "DEVICE ID");
    for row in rows {
        println!(
            "{:<18} {:<20} {}",
            catalog::display(&row["target"]),
            catalog::display(&row["device_id"]),
            if row["default"] == true { "yes" } else { "" },
        );
    }
    Ok(())
}

fn terminals(rows: &[Value], json: bool) {
    if json {
        println!("{}", json!(rows));
        return;
    }
    println!("{:<22} {:<14} {:<12} SHELL", "NAME", "TERMINAL ID", "STATE");
    for row in rows {
        println!(
            "{:<22} {:<14} {:<12} {}",
            catalog::display(&row["name"]),
            row.get("terminal_id").unwrap_or(&row["session_id"]),
            catalog::display(&row["state"]),
            catalog::display(&row["shell"])
        );
    }
}

fn session_groups(rows: &[Value], json_output: bool) {
    if json_output {
        println!("{}", json!(rows));
        return;
    }
    println!("{:<20} {:<38} TERMINALS", "SESSION", "ID");
    for row in rows {
        println!(
            "{:<20} {:<38} {}",
            catalog::display(&row["name"]),
            catalog::display(&row["id"]),
            row["terminal_count"]
        );
    }
}

/// Render metadata arguments as POSIX shell words for a copyable attach command.
fn shell_word(value: &str) -> String {
    if !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_./".contains(&byte))
    {
        return value.into();
    }
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn group_request(socket: &Path, request: Value) -> Result<Value, String> {
    broker::request(socket, &json!({"Group":request}), Duration::from_secs(100))?
        .get("GroupResult")
        .cloned()
        .ok_or_else(|| "后台未确认分组操作 / Group operation was not acknowledged".into())
}

fn run(root: &Path, config_path: &Path, options: Options) -> Result<(), String> {
    platform::supported()?;
    if options.action == Action::Login {
        if cfg!(target_os = "macos") {
            let devices = catalog::devices(root)?;
            println!(
                "{}",
                json!({"ok":true,"source":"existing_local_login","device_count":devices.as_array().map_or(0,Vec::len)})
            );
            return Ok(());
        }
        if unsafe { libc::isatty(0) } != 1 || unsafe { libc::isatty(1) } != 1 {
            return Err("请在自己的交互终端运行 uu login，登录码不可写入日志 / Run uu login in your own interactive terminal; login codes must not be captured in logs".into());
        }
        let lock = broker::login_lock()?;
        platform::ensure_connection_available()?;
        let fd = lock.as_raw_fd();
        let mut command = platform::first_login_command(root)?;
        command.env("UU_CONNECTION_LOCK_FD", fd.to_string());
        unsafe {
            command.pre_exec(move || {
                if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let _ = command.exec();
        return Err("无法启动登录 / Cannot start sign-in".into());
    }
    if options.action == Action::Connections {
        println!("{}", broker::connections()?);
        return Ok(());
    }
    if options.action == Action::Devices {
        catalog::print_devices(&catalog::devices(root)?, options.json);
        return Ok(());
    }
    let config = if options.legacy_device.is_some() {
        Config::default()
    } else {
        match Config::read(config_path) {
            Ok(config) => config,
            Err(_) if options.target.as_deref().is_some_and(config::valid_device) => {
                Config::default()
            }
            Err(error) => return Err(error),
        }
    };
    if options.action == Action::Targets {
        return targets(&config, options.json);
    }
    let interactive_connect = options.action == Action::Connect
        && options.target.is_none()
        && options.legacy_device.is_none()
        && !options.json
        && unsafe { libc::isatty(0) == 1 && libc::isatty(1) == 1 };
    let interactive_shell = options.action == Action::Shell;
    if interactive_shell && unsafe { libc::isatty(0) != 1 || libc::isatty(1) != 1 } {
        return Err("uu shell 需要交互终端 / uu shell requires a TTY".into());
    }
    let route = if interactive_connect {
        let Some(selected) = catalog::choose_device(root, &config)? else {
            return Ok(());
        };
        selected
    } else if interactive_shell
        && options.target.is_none()
        && options.legacy_device.is_none()
        && config.default.is_none()
    {
        match config.current(&broker::connections()?)? {
            Some(route) => route,
            None => {
                let Some(route) = catalog::choose_device(root, &config)? else {
                    return Ok(());
                };
                route
            }
        }
    } else {
        connection(&config, &options)?
    };
    if matches!(&options.action,Action::Exec(exec) if exec.input==ExecInput::Stdin)
        && unsafe { libc::isatty(0) } == 1
    {
        return Err("请通过 --command、-- PROGRAM 或管道提供执行内容 / Provide --command, -- PROGRAM or a piped script".into());
    }
    if let Action::Cleanup(mode @ (CleanupMode::List | CleanupMode::Forget(_))) = &options.action {
        let mut command = Command::new(root.join("bin/uuremote-viewer"));
        command
            .arg(if *mode == CleanupMode::List {
                "cleanup-records"
            } else {
                "cleanup-forget"
            })
            .arg(platform::state_directory()?)
            .arg(&route.device);
        if let CleanupMode::Forget(record) = mode {
            command.arg(record);
        }
        let mut inspect = || {
            crate::process::json_output(&mut command, Duration::from_secs(8))
            .map_err(|_| "清理记录操作失败，请检查目录权限、记录格式及记录 ID / Cleanup record operation failed; check permissions, record format and record ID".into())
        };
        let report = if matches!(mode, CleanupMode::Forget(_)) {
            broker::without_connection(&route.device, inspect)?
        } else {
            inspect()?
        };
        println!("{report}");
        return Ok(());
    }
    if options.action == Action::Status {
        let mut report = broker::status(&route.device)?;
        report["target"] = json!(route.name);
        report["device_id"] = json!(route.device);
        println!("{report}");
        return Ok(());
    }
    if options.action == Action::Disconnect {
        let mut report = broker::disconnect(&route.device)?;
        report["target"] = json!(route.name);
        println!("{report}");
        if report["cleanup_confirmed"] == false {
            return Err(format!(
                "会话清理未获确认 / Session cleanup unconfirmed: {}",
                report["pending_sessions"]
            ));
        }
        return Ok(());
    }
    let executable = root.join("bin/uuremote-viewer");
    if !executable.is_file() {
        return Err("请先构建 / Build first: python3 scripts/build.py".into());
    }
    let file_request = if let Action::File(file) = &options.action {
        let local_path = |value: &str, upload: bool| -> Result<PathBuf, String> {
            let path = std::env::current_dir()
                .map_err(|_| "Cannot resolve local directory")?
                .join(value);
            if upload {
                let path = path
                    .canonicalize()
                    .map_err(|_| "上传文件不存在 / Upload file does not exist")?;
                if !path.is_file() {
                    return Err("上传需要普通文件 / Upload requires a regular file".into());
                }
                Ok(path)
            } else {
                if std::fs::symlink_metadata(&path).is_ok() {
                    return Err("下载目标已存在 / Download destination already exists".into());
                }
                let parent = path
                    .parent()
                    .ok_or("Missing download directory")?
                    .canonicalize()
                    .map_err(|_| "下载目录不存在 / Download directory does not exist")?;
                if !parent.is_dir() {
                    return Err("Invalid download directory".into());
                }
                Ok(parent.join(path.file_name().ok_or("Invalid download name")?))
            }
        };
        let request = match file.kind {
            FileKind::Remove => json!({"operation":"remove_file","remote":file.source}),
            FileKind::List => json!({"operation":"list","remote":file.source}),
            FileKind::Put => {
                json!({"operation":"put","local":local_path(&file.source,true)?,"remote":file.destination})
            }
            FileKind::Get => {
                json!({"operation":"get","remote":file.source,"local":local_path(file.destination.as_deref().unwrap(),false)?})
            }
        };
        Some(
            json!({"request":request,"timeout_seconds":file.timeout,"target":route.name,"json":options.json}),
        )
    } else {
        None
    };
    let socket = broker::ensure(root, &route.device)?;
    match &options.action {
        Action::Connect => broker::require_feature(&socket, "connection_session")?,
        Action::Shell | Action::Sessions | Action::Session(_) | Action::Terminal(_) => {
            broker::require_feature(&socket, "session_groups")?
        }
        Action::New => broker::require_feature(&socket, "session_create")?,
        Action::Exec(_) => broker::require_feature(&socket, "exec")?,
        Action::File(file) => broker::require_feature(
            &socket,
            if file.kind == FileKind::Remove {
                "remove_file"
            } else {
                "files"
            },
        )?,
        _ => {}
    }
    let needs_names = match &options.action {
        Action::Terminal(TerminalOperation::New { name: Some(_), .. }) => true,
        Action::Terminal(TerminalOperation::Attach { terminal, .. }) => {
            terminal.parse::<u32>().is_err()
        }
        Action::Terminal(TerminalOperation::Close { terminals, .. }) => terminals
            .iter()
            .any(|terminal| terminal.parse::<u32>().is_err()),
        _ => false,
    };
    if needs_names {
        broker::require_feature(&socket, "terminal_names")?;
    }
    let mut command = Command::new(executable);
    match options.action {
        Action::File(_) => {
            command
                .arg("files-local")
                .arg(&socket)
                .env("UU_FILE_REQUEST", file_request.unwrap().to_string());
        }
        Action::Exec(exec) => {
            let (script, argv, stdin) = match exec.input {
                ExecInput::Stdin => (None, None, true),
                ExecInput::Command(script) => (Some(script), None, false),
                ExecInput::Argv(argv) => (None, Some(argv), false),
            };
            let request = json!({"version":1,"target":route.name,"shell":exec.shell,
                "timeout_seconds":exec.timeout,"output_limit":exec.output_limit,"cwd":exec.cwd,
                "script":script,"argv":argv,"stdin":stdin,"json":options.json});
            let payload =
                serde_json::to_string(&request).map_err(|_| "Cannot encode execution request")?;
            if payload.len() > 120000 {
                return Err(
                    "执行请求过大，请使用 --stdin / Execution request is too large; use --stdin"
                        .into(),
                );
            }
            command
                .arg("terminal-exec-local")
                .arg(&socket)
                .env("UU_EXEC_REQUEST", payload);
        }
        Action::New => {
            let reply = broker::request(&socket, &json!("Create"), Duration::from_secs(40))?;
            let id = reply["Created"]
                .as_u64()
                .and_then(|id| u32::try_from(id).ok())
                .filter(|id| *id != 0)
                .ok_or("新建终端未获确认 / Terminal creation was not acknowledged")?;
            if options.json {
                println!(
                    "{}",
                    json!({"ok":true,"target":route.name,"session_id":id,"persistent":true})
                );
            } else {
                println!("{}", id);
            }
            return Ok(());
        }
        Action::Connect => {
            let reply = broker::request(&socket, &json!("Connect"), Duration::from_secs(5))?;
            if reply != json!("Connected") {
                return Err("连接未获确认 / Connection was not acknowledged".into());
            }
            println!(
                "{}",
                json!({"connected":true,"target":route.name,"device_id":route.device})
            );
            return Ok(());
        }
        Action::Shell => {
            return shell::open(root, &route, &socket, None);
        }
        Action::Session(operation) => {
            let request = match operation {
                SessionOperation::New(name) => json!({"operation":"session_new","name":name}),
                SessionOperation::Close(name) => json!({"operation":"session_close","name":name}),
            };
            let mut reply = group_request(&socket, request)?;
            reply["target"] = json!(route.name);
            println!("{reply}");
            return Ok(());
        }
        Action::Sessions => {
            let reply = group_request(&socket, json!({"operation":"session_list"}))?;
            let rows = reply.as_array().ok_or("Invalid session-group list reply")?;
            session_groups(rows, options.json);
            return Ok(());
        }
        Action::Terminal(operation) => match operation {
            TerminalOperation::Attach { session, terminal } => {
                if unsafe { libc::isatty(0) == 1 && libc::isatty(1) == 1 }
                    && broker::require_feature(&socket, "verified_attach").is_ok()
                {
                    return shell::open(root, &route, &socket, Some((&session, &terminal)));
                }
                command
                    .arg("terminal-group-local")
                    .arg(&socket)
                    .arg(session)
                    .arg(terminal);
            }
            TerminalOperation::New { session, name } => {
                let mut request = json!({"operation":"terminal_new","name":session});
                if let Some(name) = &name {
                    request["terminal_name"] = json!(name);
                }
                let mut reply = group_request(&socket, request)?;
                let id = reply["terminal_id"]
                    .as_u64()
                    .and_then(|id| u32::try_from(id).ok())
                    .filter(|id| *id != 0)
                    .ok_or("新建终端未获确认 / Terminal creation was not acknowledged")?;
                if let Some(expected) = &name {
                    if reply["name"].as_str() != Some(expected) {
                        return Err("终端名称未获确认 / Terminal name was not acknowledged".into());
                    }
                }
                if options.json {
                    reply["target"] = json!(route.name);
                    println!("{reply}");
                } else {
                    let label = reply["name"]
                        .as_str()
                        .filter(|label| !label.is_empty() && !label.chars().any(char::is_control));
                    let numeric = id.to_string();
                    let selector = label.unwrap_or(&numeric);
                    let summary = format!(
                        "终端 / Terminal: {}   ID: {id}   Session: {session}",
                        label.unwrap_or("--")
                    );
                    let arguments = ["uu", "terminal", "attach", &route.name, &session, selector];
                    let hint = arguments
                        .iter()
                        .all(|argument| !argument.chars().any(char::is_control))
                        .then(|| {
                            format!(
                                "Attach: {}",
                                arguments
                                    .into_iter()
                                    .map(shell_word)
                                    .collect::<Vec<_>>()
                                    .join(" ")
                            )
                        });
                    if name.is_some() {
                        println!("{summary}");
                        if let Some(hint) = hint {
                            println!("{hint}");
                        }
                    } else {
                        // Keep ID-only stdout for scripts using the original spelling.
                        println!("{id}");
                        eprintln!("{summary}");
                        if let Some(hint) = hint {
                            eprintln!("{hint}");
                        }
                    }
                }
                return Ok(());
            }
            TerminalOperation::List(name) => {
                let reply =
                    group_request(&socket, json!({"operation":"terminal_list","name":name}))?;
                terminals(
                    reply.as_array().ok_or("Invalid terminal list reply")?,
                    options.json,
                );
                return Ok(());
            }
            TerminalOperation::Close { session, terminals } => {
                let numeric = terminals
                    .iter()
                    .map(|terminal| terminal.parse::<u32>())
                    .collect::<Result<Vec<_>, _>>();
                let request = match numeric {
                    Ok(ids) => json!({"operation":"terminal_close","name":session,"ids":ids}),
                    Err(_) => {
                        json!({"operation":"terminal_close_selected","name":session,"terminals":terminals})
                    }
                };
                let mut reply = group_request(&socket, request)?;
                reply["target"] = json!(route.name);
                println!("{reply}");
                return Ok(());
            }
        },
        Action::LegacySessions => {
            let reply = broker::request(&socket, &json!("List"), Duration::from_secs(40))?;
            let rows = reply["Sessions"]
                .as_array()
                .ok_or("Invalid legacy terminal-list reply")?;
            terminals(rows, options.json || options.legacy_terminal);
            return Ok(());
        }
        Action::Close(ids) => {
            let reply = broker::request(&socket, &json!({"Kill":ids}), Duration::from_secs(40))?;
            if reply.get("Killed") != Some(&json!(ids)) {
                return Err("结束终端未获确认 / Terminal termination was not acknowledged".into());
            }
            for id in ids {
                println!("{}", json!({"killed":id}));
            }
            return Ok(());
        }
        Action::Cleanup(CleanupMode::Recover) => {
            let reply = broker::request(&socket, &json!("Recover"), Duration::from_secs(40))?;
            let mut report = reply
                .get("Recovery")
                .cloned()
                .filter(|value| value["cleanup_confirmed"].is_boolean())
                .ok_or("后台不支持恢复清理 / Broker does not support cleanup recovery")?;
            report["target"] = json!(route.name);
            println!("{report}");
            if report["cleanup_confirmed"] != true {
                return Err("仍有待核对的清理记录，请查看 pending / Cleanup records still require review; inspect pending".into());
            }
            return Ok(());
        }
        Action::Attach(id) => {
            command
                .arg("terminal-local")
                .arg(&socket)
                .arg(id.to_string());
        }
        Action::Check => {
            let reply = broker::request(&socket, &json!("List"), Duration::from_secs(40))?;
            let rows = reply["Sessions"]
                .as_array()
                .ok_or("Invalid terminal-service reply")?;
            println!(
                "{}",
                json!({"ok":true,"target":route.name,"device_id":route.device,"route":"uu-terminal","kind":"terminal-service","session_count":rows.len()})
            );
            return Ok(());
        }
        Action::LegacyConnect => {
            command.arg("terminal-local").arg(&socket);
        }
        Action::Devices
        | Action::Targets
        | Action::Disconnect
        | Action::Cleanup(_)
        | Action::Status
        | Action::Connections
        | Action::Login => {
            unreachable!("handled before connection")
        }
    }
    // The foreground TTY survives exec. The launcher
    // adds no resident process or extra PTY between the user and the Rust client.
    let _ = command.exec();
    Err("无法启动终端客户端 / Cannot start terminal client".into())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || cli::wants_help(&args) || args.as_slice() == ["help"] {
        println!("{}", cli::HELP);
        return;
    }
    if args.as_slice() == ["--version"] {
        println!("uu {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let result = cli::parse(&args).and_then(|options| {
        let exec_json=options.json&&matches!(options.action,Action::Exec(_));
        let file_json=options.json&&matches!(options.action,Action::File(_));
        let create_json=options.json&&options.action==Action::New;
        let group_json=options.json&&matches!(options.action,Action::Connect|Action::Session(_)|Action::Terminal(_)|Action::Sessions);
        let exec_target=options.target.clone();
        let check = matches!(options.action, Action::Check);
        let result = (|| {
            let executable = std::env::current_exe()
                .and_then(|path| path.canonicalize())
                .map_err(|_| "Cannot locate uu executable")?;
            let root = executable
                .parent()
                .and_then(Path::parent)
                .ok_or("Cannot locate installation directory")?;
            let config = options
                .config
                .clone()
                .or_else(|| std::env::var_os("UU_HEADLESS_CONFIG").map(PathBuf::from))
                .unwrap_or_else(|| root.join("config.json"));
            run(root, &config, options)
        })();
        if file_json {
            if let Err(error)=&result {
                println!("{}",json!({"ok":false,"target":exec_target,"entries":null,"timed_out":false,"cancelled":false,"cleanup_confirmed":null,"error":error}));
            }
        }else if exec_json {
            if let Err(error)=&result {
                println!("{}",json!({"ok":false,"target":exec_target,"exit_code":null,"output":"", "output_kind":"merged_terminal",
                    "timed_out":false,"cancelled":false,"cleanup_confirmed":null,"error":error}));
            }
        }else if create_json {
            if let Err(error)=&result {
                println!("{}",json!({"ok":false,"target":exec_target,"session_id":null,"error":error}));
            }
        }else if group_json {
            if let Err(error)=&result {
                println!("{}",json!({"ok":false,"target":exec_target,"error":error}));
            }
        }else if check {
            if let Err(error) = &result {
                println!("{}", json!({"ok":false,"error":error}));
            }
        }
        result
    });
    if let Err(error) = result {
        eprintln!("uu: {error}");
        std::process::exit(1);
    }
}

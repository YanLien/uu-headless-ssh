//! One inherited flock per device prevents parallel launchers from evicting the
//! existing UU signal connection. No PID guessing, global kills, or login files.
use crate::process::{self, ChildGuard};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt},
            net::UnixStream,
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::{Child, Stdio},
    time::{Duration, Instant},
};

const MAX_FRAME: usize = 4 * 1024 * 1024 + 1024;

fn receive(connection: &mut impl Read) -> Result<Value, String> {
    let mut size = [0; 4];
    connection
        .read_exact(&mut size)
        .map_err(|_| "共享连接已结束 / Shared UU connection ended")?;
    let length = u32::from_be_bytes(size) as usize;
    if length > MAX_FRAME {
        return Err("本地响应过大 / Local response exceeds frame limit".into());
    }
    let mut bytes = vec![0; length];
    connection
        .read_exact(&mut bytes)
        .map_err(|_| "本地响应不完整 / Truncated local response")?;
    serde_json::from_slice(&bytes).map_err(|_| "本地响应格式无效 / Invalid local response".into())
}

pub(crate) fn request(path: &Path, message: &Value, timeout: Duration) -> Result<Value, String> {
    let mut socket = UnixStream::connect(path)
        .map_err(|_| "无法连接共享后台 / Cannot reach shared UU connection")?;
    socket
        .set_read_timeout(Some(timeout))
        .map_err(|_| "Cannot set IPC timeout")?;
    socket
        .set_write_timeout(Some(timeout))
        .map_err(|_| "Cannot set IPC timeout")?;
    let bytes = serde_json::to_vec(message).map_err(|_| "Invalid IPC request")?;
    if bytes.len() > MAX_FRAME {
        return Err("IPC request exceeds frame limit".into());
    }
    socket
        .write_all(&(bytes.len() as u32).to_be_bytes())
        .and_then(|_| socket.write_all(&bytes))
        .map_err(|_| "本地请求发送失败 / Cannot send local request")?;
    let reply = receive(&mut socket)?;
    if let Some(error) = reply.get("Failure").and_then(Value::as_str) {
        return Err(error.to_owned());
    }
    Ok(reply)
}

fn available(path: &Path) -> Result<bool, String> {
    match request(path, &json!("Ping"), Duration::from_millis(300)) {
        Ok(reply) if reply == json!({"Pong": 1}) => Ok(true),
        Ok(_) => Err("后台版本不兼容，请关闭本地终端并等待 10 秒 / Incompatible broker; close local clients and wait 10 seconds".into()),
        Err(_) => Ok(false),
    }
}

fn private_directory(path: &Path) -> Result<(), String> {
    match std::fs::DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err("无法创建后台目录 / Cannot create shared terminal directory".into()),
    }
    let metadata =
        std::fs::symlink_metadata(path).map_err(|_| "Cannot inspect shared terminal directory")?;
    if !metadata.is_dir()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o077 != 0
    {
        return Err("后台目录权限不安全 / Shared terminal directory is not private".into());
    }
    Ok(())
}

fn runtime_paths(device: &str) -> Result<(PathBuf, PathBuf), String> {
    let directory = crate::platform::runtime_directory();
    private_directory(&directory)?;
    let hash = format!("{:x}", Sha256::digest(device.as_bytes()));
    // Keep the existing socket namespace so migration reuses a running broker.
    Ok((
        directory.join(format!("{}.sock", &hash[..20])),
        directory.join(format!("{}.lock", &hash[..20])),
    ))
}

/// Closing this File releases only our reference. Explicit LOCK_UN would also
/// unlock the child's shared open-file description and allow a second broker.
fn private_lock(path: &Path) -> Result<File, String> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|_| "Cannot open shared terminal lock")?;
    let metadata = file
        .metadata()
        .map_err(|_| "Cannot inspect shared terminal lock")?;
    if !metadata.is_file()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o077 != 0
    {
        return Err("后台锁权限不安全 / Shared terminal lock is not private".into());
    }
    Ok(file)
}

/// Until the protocol supports multiple device peers on one signaling identity,
/// serialize them account-wide. Reusing the same device's broker stays allowed.
fn connection_lock(socket: &Path) -> Result<File, String> {
    let directory = socket.parent().ok_or("Missing connection directory")?;
    let lock = private_lock(&directory.join("connection.lock"))?;
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err("另一台设备正在使用 UU 连接；请先结束其本地终端 / Another device is using the UU connection; close its local clients first".into());
    }
    // Old brokers predate the account-wide lock. Detect a live owned socket
    // before starting a new identity, preserving those already-running sessions.
    for entry in
        std::fs::read_dir(directory).map_err(|_| "Cannot inspect existing UU connections")?
    {
        let entry = entry.map_err(|_| "Cannot inspect existing UU connections")?;
        let path = entry.path();
        let metadata =
            std::fs::symlink_metadata(&path).map_err(|_| "Cannot inspect existing UU socket")?;
        if path != socket
            && metadata.file_type().is_socket()
            && metadata.uid() == unsafe { libc::geteuid() }
            && path.extension().is_some_and(|value| value == "sock")
            && available(&path)?
        {
            return Err("另一台设备的共享后台仍在线 / Another device's shared UU connection is still active".into());
        }
    }
    Ok(lock)
}

/// Start a detached, compiled login helper and explicitly inherit only the lock
/// needed by the backend. All credentials stay in that child's environment.
fn spawn(root: &Path, device: &str, socket: &Path, lock: &File) -> Result<Child, String> {
    let identity_lock = connection_lock(socket)?;
    crate::platform::ensure_connection_available()?;
    let login = crate::platform::Login::discover(root)?;
    let fd = lock.as_raw_fd();
    let identity_fd = identity_lock.as_raw_fd();
    let mut command = login.command(&root.join("bin/uuremote-viewer"));
    command
        .args(["terminal-server", device])
        .arg(socket)
        .env("UU_HEADLESS_STATE_DIR", crate::platform::state_directory()?)
        .env("UU_TERMINAL_LOCK_FD", fd.to_string())
        .env("UU_CONNECTION_LOCK_FD", identity_fd.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    unsafe {
        command.pre_exec(move || {
            if libc::setsid() < 0
                || libc::fcntl(fd, libc::F_SETFD, 0) < 0
                || libc::fcntl(identity_fd, libc::F_SETFD, 0) < 0
            {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    command
        .spawn()
        .map_err(|_| "无法启动共享后台 / Cannot start shared UU connection".into())
}

pub(crate) fn ensure(root: &Path, device: &str) -> Result<PathBuf, String> {
    let (socket, lock) = runtime_paths(device)?;
    ensure_with(&socket, &lock, Duration::from_secs(65), |file| {
        spawn(root, device, &socket, file)
    })?;
    Ok(socket)
}

/// Reject a stale broker's unsupported operation before allocating resources.
/// Capability discovery uses only the already-established local connection.
pub(crate) fn require_feature(socket: &Path, feature: &str) -> Result<(), String> {
    let response = request(socket, &json!("Features"), Duration::from_secs(2));
    if response.is_ok_and(|value| value["Capabilities"][feature] == true) {
        Ok(())
    } else {
        Err("现有后台不支持此功能；请结束本地任务并断开空闲连接后重试 / The existing broker lacks this feature; finish local tasks and disconnect its idle connection before retrying".into())
    }
}

/// A fresh sign-in may replace account identity. Keep the account-wide lock
/// inherited until the login process exits, including its human confirmation.
pub(crate) fn login_lock() -> Result<File, String> {
    let directory = crate::platform::runtime_directory();
    private_directory(&directory)?;
    connection_lock(&directory.join("login-reservation"))
}

/// Inspection neither creates runtime paths/locks nor opens a UU connection.
pub(crate) fn status(device: &str) -> Result<Value, String> {
    let directory = crate::platform::runtime_directory();
    if !inspect_directory(&directory)? {
        return Ok(json!({"state":"stopped","local_clients":0}));
    }
    let hash = format!("{:x}", Sha256::digest(device.as_bytes()));
    inspect_connection(&directory, &hash[..20])
}

/// Enumerate only this user's recognized socket/lock names. Old lock files do
/// not count as live connections; no credentials or configured targets are read.
pub(crate) fn connections() -> Result<Value, String> {
    let directory = crate::platform::runtime_directory();
    if !inspect_directory(&directory)? {
        return Ok(json!({"connections":[],"active_count":0}));
    }
    enumerate_connections(&directory)
}

fn enumerate_connections(directory: &Path) -> Result<Value, String> {
    let mut names = std::collections::BTreeSet::new();
    for entry in std::fs::read_dir(directory).map_err(|_| "Cannot inspect connections")? {
        let entry = entry.map_err(|_| "Cannot inspect connection entry")?;
        let path = entry.path();
        if !matches!(
            path.extension().and_then(|s| s.to_str()),
            Some("sock" | "lock")
        ) {
            continue;
        }
        let Some(name) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if name.len() == 20 && name.bytes().all(|b| b.is_ascii_hexdigit()) {
            names.insert(name.to_owned());
        }
    }
    let mut rows = Vec::new();
    for name in names {
        // A broken endpoint must not hide the healthy brokers. Keep the
        // inspection failure visible without opening an untrusted socket.
        let row = inspect_connection(directory, &name).unwrap_or_else(|error| {
            json!({"connection_id":name,"state":"inspection_failed","diagnostic_error":error})
        });
        if row["state"] != "stopped" || row["stale_socket"] == true {
            rows.push(row);
        }
    }
    let active = rows
        .iter()
        .filter(|row| row["state"] == "connected")
        .count();
    Ok(json!({"connections":rows,"active_count":active}))
}

fn inspect_directory(directory: &Path) -> Result<bool, String> {
    let metadata = match std::fs::symlink_metadata(directory) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err("Cannot inspect connection directory".into()),
    };
    if !metadata.is_dir()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o077 != 0
    {
        return Err("连接目录权限不安全 / Connection directory is not private".into());
    }
    Ok(true)
}

fn inspect_connection(directory: &Path, name: &str) -> Result<Value, String> {
    let lock = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(directory.join(format!("{name}.lock")))
    {
        Ok(lock) => Some(lock),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => return Err("Cannot inspect connection lock".into()),
    };
    let held = if let Some(lock) = &lock {
        let metadata = lock.metadata().map_err(|_| "Cannot stat connection lock")?;
        if !metadata.is_file()
            || metadata.uid() != unsafe { libc::geteuid() }
            || metadata.mode() & 0o077 != 0
        {
            return Err("Connection lock is not private".into());
        }
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            // Release our probe before any IPC: its owner may be starting now.
            unsafe {
                libc::flock(lock.as_raw_fd(), libc::LOCK_UN);
            }
            false
        } else if matches!(
            std::io::Error::last_os_error().kind(),
            std::io::ErrorKind::WouldBlock
        ) {
            true
        } else {
            return Err("Cannot inspect connection lock state".into());
        }
    } else {
        false
    };
    let socket = directory.join(format!("{name}.sock"));
    let exists = match std::fs::symlink_metadata(&socket) {
        Ok(metadata) => {
            if !metadata.file_type().is_socket()
                || metadata.uid() != unsafe { libc::geteuid() }
                || metadata.mode() & 0o077 != 0
            {
                return Err("Connection socket is not private".into());
            }
            true
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(_) => return Err("Cannot inspect connection socket".into()),
    };
    let mut report = if exists {
        match request(&socket, &json!("Inspect"), Duration::from_secs(2)) {
            Ok(value) if value["Snapshot"].is_object() => value["Snapshot"].clone(),
            _ if held => {
                json!({"state":"running_status_unavailable","diagnostic_error":"broker_unresponsive_or_incompatible"})
            }
            _ => json!({"state":"stopped","stale_socket":true,"local_clients":0}),
        }
    } else if held {
        json!({"state":"starting_or_closing","local_clients":null})
    } else {
        json!({"state":"stopped","local_clients":0})
    };
    report["connection_id"] = json!(name);
    Ok(report)
}

/// Local record removal is explicit and runs only while this device's broker
/// is absent. Holding the same startup flock closes the check/startup race.
pub(crate) fn without_connection<T>(
    device: &str,
    operation: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    let (_, lock_path) = runtime_paths(device)?;
    let lock = private_lock(&lock_path)?;
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err("连接仍在运行，请先退出终端并断开连接 / Connection is running; close local terminals and disconnect first".into());
    }
    operation()
}

/// Stopping an absent broker is idempotent and never starts one. The per-device
/// lock confirms process exit after the IPC acknowledgement, not just socket EOF.
pub(crate) fn disconnect(device: &str) -> Result<Value, String> {
    let (socket, lock_path) = runtime_paths(device)?;
    let lock = private_lock(&lock_path)?;
    let acquired = || unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0;
    if !available(&socket)? {
        if !acquired() {
            return Err(
                "连接正在启动或关闭，请稍后重试 / Connection is starting or closing; retry shortly"
                    .into(),
            );
        }
        return Ok(json!({"disconnected":true,"already_stopped":true,"cleanup_confirmed":null}));
    }
    let reply = request(&socket, &json!("Disconnect"), Duration::from_secs(15))?;
    let response=reply.get("Disconnected").filter(|value|value["cleanup_confirmed"].is_boolean()&&value["pending_sessions"].is_array())
        .ok_or("后台不支持主动断开；关闭本地终端后等待自动退出 / Broker cannot disconnect explicitly; close local clients and wait for idle exit")?;
    let deadline = Instant::now() + Duration::from_secs(12);
    while !acquired() {
        if Instant::now() >= deadline {
            return Err(
                "等待共享连接退出超时 / Timed out waiting for shared connection exit".into(),
            );
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    let mut report = response.clone();
    report["disconnected"] = json!(true);
    report["already_stopped"] = json!(false);
    Ok(report)
}

fn ensure_with(
    socket: &Path,
    lock: &Path,
    timeout: Duration,
    spawn: impl FnOnce(&File) -> Result<Child, String>,
) -> Result<(), String> {
    if available(socket)? {
        return Ok(());
    }
    let deadline = Instant::now() + timeout;
    let lock = private_lock(lock)?;
    loop {
        if available(socket)? {
            return Ok(());
        }
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            break;
        }
        let error = std::io::Error::last_os_error();
        if !matches!(
            error.kind(),
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
        ) {
            return Err("无法锁定共享后台 / Cannot lock shared UU connection".into());
        }
        if Instant::now() >= deadline {
            return Err("等待共享后台超时 / Timed out waiting for shared UU connection".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    if available(socket)? {
        return Ok(());
    }
    // Join rejections are classified by the viewer. In particular, 2007
    // requires an updated client and cannot be fixed by spawning it again.
    let result = spawn(&lock).and_then(|child| wait_for_startup(socket, deadline, child));
    if result.is_err() {
        // The startup guard has reaped the failed broker. Another thread's
        // fork may still hold a duplicate until exec closes its descriptors.
        // Never unlock on success: the running broker inherits this lock.
        unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_UN) };
    }
    result
}

fn wait_for_startup(socket: &Path, deadline: Instant, child: Child) -> Result<(), String> {
    let mut child = ChildGuard(Some(child));
    let mut stderr = child
        .child()
        .stderr
        .take()
        .ok_or("Cannot read shared connection startup state")?;
    process::nonblocking(&stderr)?;
    let mut errors = Vec::new();
    loop {
        process::drain(&mut stderr, &mut errors, 32768);
        if available(socket)? {
            child.detach();
            return Ok(());
        }
        if child
            .child()
            .try_wait()
            .map_err(|_| "Cannot inspect shared connection startup")?
            .is_some()
        {
            process::drain(&mut stderr, &mut errors, 32768);
            return Err(String::from_utf8_lossy(&errors)
                .lines()
                .last()
                .unwrap_or("共享后台启动失败 / Shared UU connection startup failed")
                .to_owned());
        }
        if Instant::now() >= deadline {
            // Only this launcher's child is stopped; never target other clients.
            unsafe {
                libc::kill(child.child().id() as i32, libc::SIGTERM);
            }
            let grace = Instant::now() + Duration::from_secs(3);
            while Instant::now() < grace && child.child().try_wait().ok().flatten().is_none() {
                process::drain(&mut stderr, &mut errors, 32768);
                std::thread::sleep(Duration::from_millis(30));
            }
            let _ = child.child().kill();
            let _ = child.child().wait();
            return Err("启动共享后台超时 / Timed out starting shared UU connection".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};
    use std::process::Command;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    };

    /// Inspecting a stopped target leaves its runtime paths untouched; a held
    /// startup lock is reported without connecting to UU or creating a socket.
    #[test]
    fn local_inspection_preserves_stopped_and_starting_paths() {
        let directory = Directory::new();
        let name = "aaaaaaaaaaaaaaaaaaaa";
        assert_eq!(
            inspect_connection(&directory.0, name).unwrap()["state"],
            "stopped"
        );
        assert_eq!(std::fs::read_dir(&directory.0).unwrap().count(), 0);
        let lock = private_lock(&directory.0.join(format!("{name}.lock"))).unwrap();
        assert_eq!(
            unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
            0
        );
        assert_eq!(
            inspect_connection(&directory.0, name).unwrap()["state"],
            "starting_or_closing"
        );
        assert_eq!(std::fs::read_dir(&directory.0).unwrap().count(), 1);
    }

    /// A kernel IPC substitute returns status/capabilities only. No remote task
    /// can be created by either inspection or a rejected unsupported operation.
    #[test]
    fn local_inspection_reads_snapshot_and_rejects_missing_features() {
        let directory = Directory::new();
        let name = "bbbbbbbbbbbbbbbbbbbb";
        let path = directory.0.join(format!("{name}.sock"));
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let service = std::thread::spawn(move || {
            for (expected, response) in [
                (
                    json!("Inspect"),
                    json!({"Snapshot":{"state":"connected","local_clients":2}}),
                ),
                (json!("Features"), json!({"Capabilities":{"exec":false}})),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                assert_eq!(receive(&mut stream).unwrap(), expected);
                let bytes = serde_json::to_vec(&response).unwrap();
                stream
                    .write_all(&(bytes.len() as u32).to_be_bytes())
                    .unwrap();
                stream.write_all(&bytes).unwrap();
            }
        });
        let report = inspect_connection(&directory.0, name).unwrap();
        assert_eq!(report["local_clients"], 2);
        assert!(require_feature(&path, "exec").is_err());
        service.join().unwrap();
        assert_eq!(std::fs::read_dir(&directory.0).unwrap().count(), 1);
    }

    /// A malformed socket path is reported separately from the live peer.
    #[test]
    fn one_invalid_socket_does_not_hide_other_connections() {
        use std::os::unix::net::UnixListener;
        let directory = Directory::new();
        let invalid = directory.0.join("aaaaaaaaaaaaaaaaaaaa.sock");
        std::fs::write(&invalid, b"not a socket").unwrap();
        let valid = directory.0.join("bbbbbbbbbbbbbbbbbbbb.sock");
        let listener = UnixListener::bind(&valid).unwrap();
        std::fs::set_permissions(&valid, std::fs::Permissions::from_mode(0o600)).unwrap();
        let service = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            assert_eq!(receive(&mut stream).unwrap(), json!("Inspect"));
            let body = br#"{"Snapshot":{"state":"connected"}}"#;
            stream
                .write_all(&(body.len() as u32).to_be_bytes())
                .unwrap();
            stream.write_all(body).unwrap();
        });
        let report = enumerate_connections(&directory.0).unwrap();
        service.join().unwrap();
        assert_eq!(report["active_count"], 1);
        assert_eq!(report["connections"][0]["state"], "inspection_failed");
        assert_eq!(report["connections"][1]["state"], "connected");
        assert!(inspect_connection(&directory.0, "aaaaaaaaaaaaaaaaaaaa").is_err());
    }

    /// This test process can act as a Ping-only fake broker. It inherits the
    /// real flock and deliberately delays bind to expose competing launchers.
    #[test]
    #[ignore = "subprocess fixture; exercised by the startup tests"]
    fn broker_child() {
        let Ok(mode) = std::env::var("UU_HEADLESS_TEST_CHILD") else {
            return;
        };
        if mode == "failure" {
            eprintln!("synthetic startup failure");
            std::process::exit(3);
        }
        let fd: i32 = std::env::var("UU_TERMINAL_LOCK_FD")
            .unwrap()
            .parse()
            .unwrap();
        assert!(unsafe { libc::fcntl(fd, libc::F_GETFD) } >= 0);
        let path = PathBuf::from(std::env::var_os("UU_HEADLESS_TEST_SOCKET").unwrap());
        std::thread::sleep(Duration::from_millis(150));
        let _ = std::fs::remove_file(&path);
        let listener = std::os::unix::net::UnixListener::bind(path).unwrap();
        for connection in listener.incoming() {
            let mut connection = connection.unwrap();
            let message = receive(&mut connection).unwrap();
            let bytes = serde_json::to_vec(&json!({"Pong":1})).unwrap();
            connection
                .write_all(&(bytes.len() as u32).to_be_bytes())
                .unwrap();
            connection.write_all(&bytes).unwrap();
            if message == "Stop" {
                break;
            }
            assert_eq!(message, "Ping");
        }
        // Leave the socket behind to reproduce a crashed backend's stale path.
    }

    /// Own only children spawned by this fixture; never signal a PID after it
    /// has been reaped, even if an earlier test assertion failed.
    #[derive(Default)]
    struct Children(Mutex<Vec<u32>>);

    impl Children {
        fn spawn(&self, file: &File, path: &Path, failure: bool) -> Result<Child, String> {
            let fd = file.as_raw_fd();
            let mut command = Command::new(std::env::current_exe().unwrap());
            command
                .args([
                    "--ignored",
                    "--exact",
                    "broker::tests::broker_child",
                    "--nocapture",
                ])
                .env(
                    "UU_HEADLESS_TEST_CHILD",
                    if failure { "failure" } else { "serve" },
                )
                .env("UU_HEADLESS_TEST_SOCKET", path)
                .env("UU_TERMINAL_LOCK_FD", fd.to_string())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped());
            unsafe {
                command.pre_exec(move || {
                    if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            let child = command
                .spawn()
                .map_err(|_| "Cannot start synthetic broker")?;
            self.0.lock().unwrap().push(child.id());
            Ok(child)
        }

        fn stop(&self, socket: &Path) {
            let pid = self.0.lock().unwrap().remove(0);
            request(socket, &json!("Stop"), Duration::from_secs(1)).unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            while unsafe { libc::waitpid(pid as i32, std::ptr::null_mut(), libc::WNOHANG) } == 0 {
                assert!(Instant::now() < deadline, "synthetic broker failed to stop");
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }

    impl Drop for Children {
        fn drop(&mut self) {
            for pid in self.0.get_mut().unwrap().drain(..) {
                unsafe {
                    if libc::waitpid(pid as i32, std::ptr::null_mut(), libc::WNOHANG) == 0 {
                        libc::kill(pid as i32, libc::SIGKILL);
                        libc::waitpid(pid as i32, std::ptr::null_mut(), 0);
                    }
                }
            }
        }
    }

    /// An isolated user-owned directory. Tests use real local sockets and child
    /// processes, replacing the UU backend with the Ping-only fixture above.
    struct Directory(PathBuf);

    impl Directory {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let path = crate::platform::temporary_base().join(format!(
                "uu-native-test-{}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            private_directory(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A public directory or symlink must be rejected without chmod or removal.
    #[test]
    fn reject_unsafe_directory_and_lock_paths() {
        let directory = Directory::new();
        let public = directory.0.join("public");
        std::fs::create_dir(&public).unwrap();
        std::fs::set_permissions(&public, std::fs::Permissions::from_mode(0o755)).unwrap();
        let link = directory.0.join("link");
        symlink(&directory.0, &link).unwrap();
        assert!(private_directory(&public).is_err());
        assert!(private_directory(&link).is_err());
        assert_eq!(std::fs::metadata(&public).unwrap().mode() & 0o777, 0o755);

        let file = directory.0.join("lock");
        File::create(&file).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(private_lock(&file).is_err());
        assert!(private_lock(&link).is_err());
    }

    /// Reject truncated or oversized frames before accepting any JSON response.
    #[test]
    fn bounded_ipc_does_not_accept_partial_frames() {
        let cases = [
            ((MAX_FRAME + 1) as u32).to_be_bytes().to_vec(),
            [10_u32.to_be_bytes().as_slice(), b"{}"].concat(),
        ];
        for bytes in cases {
            assert!(receive(&mut bytes.as_slice()).is_err());
        }
    }

    /// Two launchers race against real child processes and Unix sockets. Only
    /// one child starts, retains the lock, and a later launch recovers its socket.
    #[test]
    fn concurrent_launchers_share_one_child_and_recover_stale_socket() {
        let directory = Directory::new();
        let socket = directory.0.join("terminal.sock");
        let lock = directory.0.join("terminal.lock");
        let children = Arc::new(Children::default());
        let started = Arc::new(AtomicUsize::new(0));
        std::thread::scope(|scope| {
            let mut tasks = Vec::new();
            for _ in 0..2 {
                tasks.push(scope.spawn(|| {
                    ensure_with(&socket, &lock, Duration::from_secs(5), |file| {
                        started.fetch_add(1, Ordering::SeqCst);
                        children.spawn(file, &socket, false)
                    })
                }));
            }
            for task in tasks {
                task.join().unwrap().unwrap();
            }
        });
        assert_eq!(started.load(Ordering::SeqCst), 1);
        let descriptor = private_lock(&lock).unwrap();
        assert_ne!(
            unsafe { libc::flock(descriptor.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
            0
        );
        children.stop(&socket);
        assert!(socket.exists());
        ensure_with(&socket, &lock, Duration::from_secs(5), |file| {
            children.spawn(file, &socket, false)
        })
        .unwrap();
        children.stop(&socket);
    }

    /// A child that fails before binding reports its bounded diagnostic and
    /// releases its inherited lock so another launcher can recover.
    #[test]
    fn failed_startup_reports_error_and_releases_lock() {
        let directory = Directory::new();
        let socket = directory.0.join("terminal.sock");
        let lock = directory.0.join("terminal.lock");
        let children = Children::default();
        // Model a concurrent fork retaining the same open file description
        // across this launcher's error path.
        let mut inherited = None;
        let error = ensure_with(&socket, &lock, Duration::from_secs(3), |file| {
            inherited = Some(file.try_clone().unwrap());
            children.spawn(file, &socket, true)
        })
        .unwrap_err();
        assert!(error.contains("synthetic startup failure"));
        let descriptor = private_lock(&lock).unwrap();
        assert_eq!(
            unsafe { libc::flock(descriptor.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
            0
        );
    }

    fn rejected_start(error: &str) -> Result<Child, String> {
        Command::new("/bin/sh")
            .args(["-c", "echo \"$1\" >&2; exit 2", "test", error])
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())
    }

    #[test]
    fn version_rejection_is_returned_once_in_both_languages() {
        for message in [
            "Connection request failed (error 2007)",
            "当前客户端版本较低，请更新到最新版后再试 (code 2007)",
            "Update uu-headless (error 2007)",
        ] {
            let directory = Directory::new();
            let mut calls = 0;
            let error = ensure_with(
                &directory.0.join("terminal.sock"),
                &directory.0.join("terminal.lock"),
                Duration::from_secs(2),
                |_| {
                    calls += 1;
                    rejected_start(message)
                },
            )
            .unwrap_err();
            assert_eq!(error, message);
            assert_eq!(calls, 1);
        }
    }

    /// A startup timeout stops and reaps only this invocation's child, releasing
    /// its inherited lock instead of leaving an unreachable background process.
    #[test]
    fn startup_timeout_stops_its_child_and_releases_lock() {
        let directory = Directory::new();
        let socket = directory.0.join("terminal.sock");
        let lock = directory.0.join("terminal.lock");
        let children = Children::default();
        let error = ensure_with(&socket, &lock, Duration::from_millis(40), |file| {
            children.spawn(file, &socket, false)
        })
        .unwrap_err();
        assert!(error.contains("Timed out starting"));
        let descriptor = private_lock(&lock).unwrap();
        assert_eq!(
            unsafe { libc::flock(descriptor.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
            0
        );
    }

    /// One inherited account lock excludes other devices after the launcher
    /// closes its descriptor, then releases when that broker child exits.
    #[test]
    fn inherited_connection_lock_prevents_cross_device_eviction() {
        let directory = Directory::new();
        let first = directory.0.join("first.sock");
        let second = directory.0.join("second.sock");
        let lock = connection_lock(&first).unwrap();
        let children = Children::default();
        let mut child = children.spawn(&lock, &first, false).unwrap();
        drop(lock);
        let deadline = Instant::now() + Duration::from_secs(3);
        while !available(&first).unwrap() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(connection_lock(&second).is_err());
        children.stop(&first);
        // Children::stop owns waitpid-based fixture cleanup; Child::wait may
        // therefore return ECHILD, but it must never leave a live child behind.
        let _ = child.wait();
        assert!(connection_lock(&second).is_ok());
    }

    /// A live legacy broker owns only its device lock. Its Ping socket must
    /// still prevent a new device from creating a competing signal identity.
    #[test]
    fn preexisting_legacy_socket_prevents_cross_device_startup() {
        let directory = Directory::new();
        let first = directory.0.join("first.sock");
        let children = Children::default();
        ensure_with(
            &first,
            &directory.0.join("first.lock"),
            Duration::from_secs(3),
            |file| children.spawn(file, &first, false),
        )
        .unwrap();
        assert!(connection_lock(&directory.0.join("second.sock")).is_err());
        children.stop(&first);
    }
}

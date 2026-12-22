//! Local platform policy stays separate from the target OS and UU protocol.
//! Login data is validated in memory and never copied into routing configuration.
use serde_json::Value;
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    process::Command,
};

/// An existing local login source, not the credentials themselves. Neither
/// variant contains tokens, passwords, or private keys and neither writes them.
pub enum Login {
    MacHelper(PathBuf),

    PrivateFile(PathBuf),
}

const AUTH_ENV: [&str; 7] = [
    "UU_USER_ID",
    "UU_DEVICE_ID",
    "UU_CLIENT_ID",
    "UU_SYSTEM_ID",
    "UU_TOKEN",
    "UU_CSRF",
    "UU_SIGN_KEY",
];

pub fn supported() -> Result<(), String> {
    if cfg!(any(target_os = "macos", target_os = "linux")) {
        Ok(())
    } else {
        Err("该控制端平台尚未实现 / This controller platform is not implemented yet".into())
    }
}

pub fn temporary_base() -> PathBuf {
    if cfg!(target_os = "macos") {
        PathBuf::from("/private/tmp")
    } else {
        PathBuf::from("/tmp")
    }
}

pub fn runtime_directory() -> PathBuf {
    temporary_base().join(format!("uu-headless-{}", unsafe { libc::geteuid() }))
}

/// Recovery records survive /tmp cleanup and reboot. Explicit overrides are
/// useful for isolated tests and machines with a separately managed state disk.
pub fn state_directory() -> Result<PathBuf, String> {
    let path = if let Some(path) = std::env::var_os("UU_HEADLESS_STATE_DIR") {
        PathBuf::from(path)
    } else if cfg!(target_os = "macos") {
        PathBuf::from(std::env::var_os("HOME").ok_or("Cannot locate local state directory")?)
            .join("Library/Application Support/uu-headless")
    } else if let Some(base) = std::env::var_os("XDG_STATE_HOME") {
        PathBuf::from(base).join("uu-headless")
    } else {
        PathBuf::from(std::env::var_os("HOME").ok_or("Cannot locate local state directory")?)
            .join(".local/state/uu-headless")
    };
    if !path.is_absolute() {
        return Err("状态目录必须使用绝对路径 / State directory must be absolute".into());
    }
    Ok(path)
}

fn linux_login_path() -> Result<PathBuf, String> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .ok_or("Cannot locate the local UU login directory")?;
    Ok(base.join("uuremote/config.json"))
}

/// First sign-in needs an empty/partial local identity file, so it must not use
/// Login::discover, whose credential validation intentionally rejects that case.
pub fn first_login_command(root: &Path) -> Result<Command, String> {
    let path = std::env::var_os("UU_HEADLESS_AUTH_CONFIG")
        .map(PathBuf::from)
        .map_or_else(linux_login_path, Ok)?;
    if !path.is_absolute() {
        return Err("登录文件需要绝对路径 / Login file requires an absolute path".into());
    }
    match std::fs::symlink_metadata(&path) {
        Ok(metadata) => {
            use std::os::unix::fs::MetadataExt;
            if !metadata.is_file()
                || metadata.uid() != unsafe { libc::geteuid() }
                || metadata.mode() & 0o077 != 0
            {
                return Err("登录文件必须是当前用户的私有普通文件 / Login file must be a private regular file owned by the current user".into());
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err("无法检查登录文件 / Cannot inspect login file".into()),
    }
    let mut command = Command::new(root.join("bin/uuremote-viewer"));
    for key in AUTH_ENV {
        command.env_remove(key);
    }
    command
        .args(["login", "--no-gui"])
        .env("UU_CONFIG", path)
        .env("UU_LOGIN_WINDOW", "0")
        .env("RUST_LOG", "off")
        .env_remove("UU_BASE_URL")
        .env_remove("UU_LOGIN_QR_PNG")
        .env_remove("UU_TERMINAL_DIAGNOSTICS");
    Ok(command)
}

impl Login {
    /// An explicit auth file works on either supported Unix controller. macOS
    /// otherwise reuses the official login; Linux reuses its native UU config.
    pub fn discover(root: &Path) -> Result<Self, String> {
        if let Some(path) = std::env::var_os("UU_HEADLESS_AUTH_CONFIG") {
            return Self::private_file(PathBuf::from(path));
        }
        if cfg!(target_os = "macos") {
            let path = root.join("bin/uu-headless-login");
            if !path.is_file() {
                return Err(
                    "请构建 macOS 登录辅助程序 / Build the macOS login helper first".into(),
                );
            }
            Ok(Self::MacHelper(path))
        } else {
            Self::private_file(linux_login_path()?)
        }
    }

    /// Require a regular, private, current-user-owned file. Errors contain only
    /// field names and fixed diagnostics, including malformed JSON/type errors.
    fn private_file(path: PathBuf) -> Result<Self, String> {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        let file = std::fs::OpenOptions::new()
            .read(true)
            // Nonblocking open lets us reject a FIFO before waiting for a writer.
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&path)
            .map_err(|_| "无法读取本机 UU 登录文件 / Cannot read the local UU login file")?;
        let metadata = file
            .metadata()
            .map_err(|_| "Cannot inspect local UU login file")?;
        if !metadata.is_file()
            || metadata.uid() != unsafe { libc::geteuid() }
            || metadata.mode() & 0o077 != 0
        {
            return Err("UU 登录文件必须属于当前用户且权限为 600 / UU login file must be private and owned by the current user (mode 600)".into());
        }
        validate_login(file)?;
        Ok(Self::PrivateFile(path))
    }

    pub fn command(&self, backend: &Path) -> Command {
        let mut command = match self {
            Self::MacHelper(helper) => {
                let mut command = Command::new(helper);
                command.arg(backend);
                command
            }
            Self::PrivateFile(path) => {
                let mut command = Command::new(backend);
                // Prevent inherited credentials from a different account from
                // overriding the explicitly selected login file in the backend.
                for key in AUTH_ENV {
                    command.env_remove(key);
                }
                command.env("UU_CONFIG", path).env("UU_LOGIN_WINDOW", "0");
                command
            }
        };
        // The updated viewer supports custom servers. Never redirect a
        // controller login through an inherited shell setting.
        command.env_remove("UU_BASE_URL").env("RUST_LOG", "warn");
        command
    }
}

fn validate_login(file: File) -> Result<(), String> {
    let mut bytes = Vec::new();
    file.take(65537)
        .read_to_end(&mut bytes)
        .map_err(|_| "Cannot read local UU login data")?;
    if bytes.len() > 65536 {
        return Err("Local UU login file exceeds limit".into());
    }
    let value: Value = serde_json::from_slice(&bytes)
        .map_err(|_| "UU 登录文件格式无效 / Invalid local UU login file")?;
    for key in ["user_id", "device_id", "client_id", "token", "csrf"] {
        if !value
            .get(key)
            .and_then(Value::as_str)
            .is_some_and(|value| !value.is_empty())
        {
            return Err(format!(
                "UU 登录文件缺少字段 / Local UU login file is missing field: {key}"
            ));
        }
    }
    // system_id is allowed to be absent/empty, matching the macOS login reader.
    if value
        .get("system_id")
        .is_some_and(|value| !value.is_string())
    {
        return Err("Invalid system_id type in local UU login file".into());
    }
    Ok(())
}

pub fn ensure_connection_available() -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let mut command = Command::new("/Applications/UURemote.app/Contents/Helpers/uuyc-cli");
        command.args(["device", "status", "--json"]);
        let response = crate::process::json_output(&mut command, std::time::Duration::from_secs(8))
            .map_err(|_| "无法查询官方 UU 状态，请确认 UU 主程序已在后台运行；仅守护进程运行不足以完成检查 / Cannot query official UU state; ensure the main application is running in the background, not only its daemon".to_owned())?;
        if response["success"] != true {
            return Err("Cannot confirm official UU connection state".into());
        }
        match response["data"]["hasActiveConnections"].as_bool() {
            Some(false)=>Ok(()),
            Some(true)=>Err("官方 UU 正在远控，未启动独立连接 / Official UU has an active remote connection; a separate connection was not started".into()),
            None=>Err("Cannot confirm official UU connection state".into()),
        }
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        // Read names only, never command lines or process environments. Another
        // native host/viewer may be using the same login identity without our lock.
        for entry in
            std::fs::read_dir("/proc").map_err(|_| "Cannot confirm existing UU processes")?
        {
            let entry = entry.map_err(|_| "Cannot inspect existing UU processes")?;
            if !entry
                .file_name()
                .to_string_lossy()
                .bytes()
                .all(|b| b.is_ascii_digit())
            {
                continue;
            }
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            if metadata.uid() != unsafe { libc::geteuid() } {
                continue;
            }
            let Ok(name) = std::fs::read_to_string(entry.path().join("comm")) else {
                continue;
            };
            // Both native process names fit Linux comm's 15-byte limit.
            if matches!(name.trim(), "uuremote-server" | "uuremote-viewer") {
                return Err("另一个 UU 主机或控制端正在运行，请先结束其连接 / Another UU host or viewer is running; close that connection first".into());
            }
        }
        Ok(())
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    Err("Unsupported controller platform".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, OpenOptionsExt};

    /// Synthetic login data exercises validation and command construction only;
    /// it never contacts UU or reads the developer's real login preferences.
    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let path = temporary_base().join(format!(
                "uu-login-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn write(&self, bytes: &[u8], mode: u32) -> PathBuf {
            use std::io::Write;
            let path = self.0.join("auth.json");
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(mode)
                .open(&path)
                .unwrap();
            file.write_all(bytes).unwrap();
            path
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// File-provider commands select one credential source, clear inherited
    /// account fields, and never embed the token in arguments or environment.
    #[test]
    fn private_login_is_reused_without_forwarding_secret_values() {
        let fixture = Fixture::new();
        let path=fixture.write(br#"{"user_id":"test","device_id":"aaaaaaaaaaaaaaaa","client_id":"synthetic","token":"SENTINEL_SECRET","csrf":"synthetic","system_id":""}"#,0o600);
        let login = Login::private_file(path.clone()).unwrap();
        let command = login.command(Path::new("backend"));
        assert!(command.get_args().next().is_none());
        assert!(command
            .get_envs()
            .any(|(key, value)| key == "UU_CONFIG" && value == Some(path.as_os_str())));
        assert!(command
            .get_envs()
            .any(|(key, value)| key == "UU_TOKEN" && value.is_none()));
        assert!(!format!("{command:?}").contains("SENTINEL_SECRET"));
    }

    /// A public file and symlink are refused before any network process starts.
    #[test]
    fn unsafe_login_files_are_rejected_without_modifying_them() {
        let fixture = Fixture::new();
        let path = fixture.write(b"{}", 0o644);
        assert!(Login::private_file(path.clone()).is_err());
        let link = fixture.0.join("link.json");
        symlink(&path, &link).unwrap();
        assert!(Login::private_file(link.clone()).is_err());
        assert!(link.is_symlink());
    }

    /// A login path that is a FIFO must fail promptly without needing a writer;
    /// bound the assertion so this regression cannot hang the entire test run.
    #[test]
    fn non_regular_login_path_never_blocks_discovery() {
        use std::{ffi::CString, os::unix::ffi::OsStrExt, sync::mpsc, time::Duration};
        let fixture = Fixture::new();
        let fifo = fixture.0.join("login.pipe");
        let name = CString::new(fifo.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);

        let (send, receive) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let _ = send.send(Login::private_file(fifo).is_err());
        });
        assert_eq!(receive.recv_timeout(Duration::from_secs(2)), Ok(true));
        worker.join().unwrap();
    }

    /// Invalid input remains redacted, even when a secret occupies the wrong
    /// JSON type and serde would normally include the supplied value in errors.
    #[test]
    fn malformed_login_errors_do_not_echo_contents() {
        for bytes in [
            b"SENTINEL_SECRET".as_slice(),
            br#"{"token":"SENTINEL_SECRET"}"#,
        ] {
            let fixture = Fixture::new();
            let path = fixture.write(bytes, 0o600);
            let error = Login::private_file(path).err().unwrap();
            assert!(!error.contains("SENTINEL_SECRET"));
        }
    }
}

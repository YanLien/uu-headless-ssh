//! Capture bounded machine-readable child output without logging payloads.
use serde_json::Value;
use std::{
    io::Read,
    os::fd::AsRawFd,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

/// Own a newly spawned process until startup succeeds. Error paths reap only
/// this child, even when inspecting its output fails before the normal loop.
pub struct ChildGuard(pub Option<Child>);

impl ChildGuard {
    pub fn child(&mut self) -> &mut Child {
        self.0.as_mut().expect("owned child")
    }

    pub fn detach(&mut self) {
        self.0.take();
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

pub fn nonblocking(file: &impl AsRawFd) -> Result<(), String> {
    let fd = file.as_raw_fd();
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err("Cannot read background process state".into());
    }
    Ok(())
}

/// Limit work per call as well as retained bytes, so noisy children cannot
/// prevent the caller from checking deadlines and process termination.
pub fn drain(reader: &mut impl Read, retained: &mut Vec<u8>, limit: usize) {
    let mut buffer = [0; 4096];
    for _ in 0..64 {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => {
                retained.extend_from_slice(&buffer[..n.min(limit.saturating_sub(retained.len()))])
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
}

pub fn json_output(command: &mut Command, timeout: Duration) -> Result<Value, String> {
    let mut child = ChildGuard(Some(
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "无法启动设备查询 / Cannot start device query")?,
    ));
    let mut stdout = child
        .child()
        .stdout
        .take()
        .ok_or("Cannot read device query")?;
    nonblocking(&stdout)?;
    let deadline = Instant::now() + timeout;
    let mut bytes = Vec::new();
    loop {
        drain(&mut stdout, &mut bytes, 1024 * 1024 + 1);
        if bytes.len() > 1024 * 1024 {
            return Err("设备响应过大 / Device response exceeds limit".into());
        }
        if let Some(status) = child
            .child()
            .try_wait()
            .map_err(|_| "Cannot inspect device query")?
        {
            drain(&mut stdout, &mut bytes, 1024 * 1024 + 1);
            if !status.success() {
                return Err("设备查询失败；请确认 UU 登录与服务状态 / Device query failed; check UU login and service state".into());
            }
            return serde_json::from_slice(&bytes)
                .map_err(|_| "设备查询响应无效 / Invalid device query response".into());
        }
        if Instant::now() >= deadline {
            return Err("设备查询超时 / Device query timed out".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

//! Managed shells resume only their original persistent terminal after transport loss.
use crate::{broker, config::Connection, group_request};
use serde_json::{json, Value};
use std::{path::Path, process::Command, time::Duration};

const LOST_CONNECTION: i32 = 75;

fn find<'a>(rows: &'a Value, name: &str) -> Result<Option<&'a Value>, String> {
    Ok(rows
        .as_array()
        .ok_or("Invalid group inventory")?
        .iter()
        .find(|row| row["name"] == name))
}

fn identity(socket: &Path, requested: Option<(&str, &str)>) -> Result<Value, String> {
    let Some((group, selector)) = requested else {
        broker::require_feature(socket, "ensure_shell")?;
        let reply = broker::request(socket, &json!("EnsureShell"), Duration::from_secs(100))?;
        let identity = &reply["GroupResult"];
        if !identity["group_id"].is_string()
            || !identity["terminal_id"]
                .as_u64()
                .is_some_and(|id| (1..=u64::from(u32::MAX)).contains(&id))
            || !identity["created_at_ms"]
                .as_u64()
                .is_some_and(|stamp| stamp > 0)
        {
            return Err("Invalid shell identity".into());
        }
        return Ok(identity.clone());
    };
    let sessions = group_request(socket, json!({"operation":"session_list"}))?;
    let group_id = &find(&sessions, group)?.ok_or("找不到会话 / Session not found")?["id"];
    let rows = group_request(socket, json!({"operation":"terminal_list","name":group}))?;
    let member = if let Ok(id) = selector.parse::<u32>() {
        rows.as_array()
            .ok_or("Invalid terminal inventory")?
            .iter()
            .find(|row| row["terminal_id"] == id)
    } else {
        find(&rows, selector)?
    }
    .filter(|row| row["state"] != "exited")
    .ok_or("终端已结束或不存在 / Terminal ended or missing")?;
    let id = member["terminal_id"]
        .as_u64()
        .filter(|id| *id > 0 && *id <= u32::MAX.into())
        .ok_or("Invalid terminal id")?;
    let stamp = member["created_at_ms"]
        .as_u64()
        .filter(|n| *n > 0)
        .ok_or("Missing terminal timestamp")?;
    if !group_id.is_string() {
        return Err("终端身份已变化 / Terminal identity changed".into());
    }
    Ok(json!({"group_id":group_id,"terminal_id":id,"created_at_ms":stamp}))
}

/// All phases share the retry budget. A replacement broker can disappear
/// between its first Ping and the capability or pin acknowledgement.
fn reconnect(root: &Path, device: &str, pinned: bool) -> Result<(), String> {
    let socket = broker::ensure(root, device)?;
    broker::require_feature(&socket, "verified_attach")?;
    if pinned
        && broker::request(&socket, &json!("Connect"), Duration::from_secs(5))?
            != json!("Connected")
    {
        return Err("Connection not acknowledged".into());
    }
    Ok(())
}

pub fn open(
    root: &Path,
    route: &Connection,
    socket: &Path,
    requested: Option<(&str, &str)>,
) -> Result<(), String> {
    broker::require_feature(socket, "verified_attach")?;
    let pinned = broker::status(&route.device)?["explicit_connection"] == true;
    let expected = identity(socket, requested)?;
    let group = requested.map_or("default", |(name, _)| name);
    let id = expected["terminal_id"].to_string();
    eprintln!("{} / {group} / {id}    Ctrl+] 分离", route.name);
    let mut retries = 0;
    loop {
        let started = std::time::Instant::now();
        let status = Command::new(root.join("bin/uuremote-viewer"))
            .arg("terminal-group-local")
            .arg(socket)
            .args([group, &id])
            .env("UU_EXPECTED_TERMINAL", expected.to_string())
            .status()
            .map_err(|e| e.to_string())?;
        if status.code() != Some(LOST_CONNECTION) {
            return if status.success() {
                Ok(())
            } else {
                Err("终端接入已结束 / Terminal attachment ended".into())
            };
        }
        if started.elapsed() >= Duration::from_secs(30) {
            retries = 0;
        }
        loop {
            if retries >= 3 {
                return Err(format!(
                    "连接中断，请重新接入 / Reattach with uu terminal attach {} {group} {id}",
                    route.device
                ));
            }
            eprintln!("正在重连 / Reconnecting ({}/3) …", retries + 1);
            std::thread::sleep(Duration::from_secs(1 << retries));
            retries += 1;
            match reconnect(root, &route.device, pinned) {
                Ok(()) => break,
                Err(error) if error.contains("2007") => return Err(error),
                Err(error) => eprintln!("{error}"),
            }
        }
    }
}

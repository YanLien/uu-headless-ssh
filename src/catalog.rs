//! Device discovery is a read-only REST query. It never joins a signaling room
//! or allocates a terminal, including while an official remote session is active.
use serde_json::Value;
use std::{path::Path, process::Command, time::Duration};

pub fn devices(root: &Path) -> Result<Value, String> {
    let mut command = Command::new(root.join("bin/uu-headless-login"));
    command
        .arg(root.join("bin/uuremote-viewer"))
        .arg("device-list-json");
    let value = crate::process::json_output(&mut command, Duration::from_secs(20))?;
    if !value.is_array() {
        return Err("设备列表响应无效 / Invalid device list response".into());
    }
    Ok(value)
}

/// Names are intentional display output; strip control characters before writing
/// them into the user's terminal. Full device/account objects are never printed.
pub fn display(value: &Value) -> String {
    value
        .as_str()
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_control())
        .take(100)
        .collect()
}

pub fn print_devices(value: &Value, json: bool) {
    if json {
        println!("{value}");
        return;
    }
    println!("{:<18} {:<8} NAME", "DEVICE ID", "ONLINE");
    for row in value.as_array().into_iter().flatten() {
        let online = match row["online"].as_bool() {
            Some(true) => "yes",
            Some(false) => "no",
            None => "unknown",
        };
        println!(
            "{:<18} {:<8} {}",
            display(&row["id"]),
            online,
            display(&row["name"])
        );
    }
}

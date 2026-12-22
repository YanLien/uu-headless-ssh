//! Device discovery is a read-only REST query. It never joins a signaling room
//! or allocates a terminal, including while an official remote session is active.
use crate::config::{valid_device, Config, Connection};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    io::{self, BufRead, Write},
    path::Path,
    time::Duration,
};

pub fn devices(root: &Path) -> Result<Value, String> {
    let login = crate::platform::Login::discover(root)?;
    let mut command = login.command(&root.join("bin/uuremote-viewer"));
    command.arg("device-list-json");
    let value = crate::process::json_output(&mut command, Duration::from_secs(20))?;
    if !value.is_array() {
        return Err("Invalid device list response".into());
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

fn online_status(row: &Value) -> &'static str {
    match row["online"].as_bool() {
        Some(true) => "yes",
        Some(false) => "no",
        None => "unknown",
    }
}

pub fn print_devices(value: &Value, json: bool) {
    if json {
        println!("{value}");
        return;
    }
    println!("{:<18} {:<8} NAME", "DEVICE ID", "ONLINE");
    for row in value.as_array().into_iter().flatten() {
        let online = online_status(row);
        println!(
            "{:<18} {:<8} {}",
            display(&row["id"]),
            online,
            display(&row["name"])
        );
    }
}

/// Disable line buffering while the picker owns the TTY. Ctrl+C is handled
/// as input so the original settings are restored before returning.
struct PickerMode(libc::termios);

impl PickerMode {
    fn enter() -> io::Result<Self> {
        let mut saved = unsafe { std::mem::zeroed() };
        if unsafe { libc::tcgetattr(0, &mut saved) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let mut mode = saved;
        mode.c_lflag &= !(libc::ICANON | libc::ECHO | libc::ISIG | libc::IEXTEN);
        mode.c_cc[libc::VMIN] = 1;
        mode.c_cc[libc::VTIME] = 0;
        if unsafe { libc::tcsetattr(0, libc::TCSANOW, &mode) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(saved))
    }
}

impl Drop for PickerMode {
    fn drop(&mut self) {
        unsafe { libc::tcsetattr(0, libc::TCSANOW, &self.0) };
    }
}

enum Choice {
    Refresh,

    Cancel,

    Connect(Connection),
}

pub fn choose_device(root: &Path, config: &Config) -> Result<Option<Connection>, String> {
    loop {
        let rows = match devices(root) {
            Ok(rows) => rows,
            Err(error) if config.targets.is_empty() => return Err(error),
            Err(_) => {
                eprintln!("Device discovery failed. Showing configured targets only.");
                Value::Null
            }
        };
        let choice = {
            let _mode = PickerMode::enter().map_err(|e| e.to_string())?;
            let mut output = io::stdout().lock();
            write!(output, "\x1b[?1049h").map_err(|e| e.to_string())?;
            let result = select(config, &rows, io::stdin().lock(), &mut output);
            let _ = write!(output, "\x1b[?1049l").and_then(|_| output.flush());
            result.map_err(|e| e.to_string())?
        };
        match choice {
            Choice::Connect(device) => return Ok(Some(device)),
            Choice::Cancel => return Ok(None),
            Choice::Refresh => continue,
        }
    }
}

/// Keep the selected ID bound to the displayed snapshot, including when the
/// account has duplicate display names or several aliases for the same device.
fn select(
    config: &Config,
    rows: &Value,
    input: impl BufRead,
    mut output: impl Write,
) -> io::Result<Choice> {
    let mut devices = BTreeMap::new();
    for row in rows.as_array().into_iter().flatten() {
        if let Some(id) = row["id"].as_str().filter(|id| valid_device(id)) {
            devices.insert(id, row);
        }
    }
    for target in config.targets.values() {
        devices.entry(&target.device_id).or_insert(&Value::Null);
    }
    let mut choices = Vec::new();
    let mut default = None;
    for (id, row) in devices {
        if row["current"] == true {
            continue;
        }
        let aliases: Vec<_> = config
            .targets
            .iter()
            .filter(|(_, target)| target.device_id == id)
            .map(|(name, _)| name.as_str())
            .collect();
        let preferred = config
            .default
            .as_deref()
            .filter(|name| aliases.contains(name));
        if preferred.is_some() {
            default = Some(choices.len());
        }
        let state = online_status(row);
        let name = display(&row["name"]);
        let label = [aliases.join(", "), name]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" / ");
        choices.push((
            Connection {
                name: preferred
                    .or_else(|| aliases.first().copied())
                    .unwrap_or(id)
                    .to_owned(),
                device: id.to_owned(),
            },
            state,
            label,
        ));
    }
    let mut search = None::<String>;
    let mut digits = String::new();
    let mut cursor = default.unwrap_or(0);
    let mut keys = input.bytes();
    loop {
        let query = search.as_deref().unwrap_or("").to_lowercase();
        let visible: Vec<_> = choices
            .iter()
            .filter(|(route, _, label)| {
                label.to_lowercase().contains(&query) || route.device.contains(&query)
            })
            .collect();
        cursor = cursor.min(visible.len().saturating_sub(1));
        let selected = if digits.is_empty() {
            Some(cursor)
        } else {
            digits
                .parse::<usize>()
                .ok()
                .and_then(|number| number.checked_sub(1))
        };
        write!(output, "\x1b[H\x1b[2J")?;
        writeln!(output, "    #  DEVICE ID         ONLINE   ALIAS / NAME")?;
        let first = selected
            .unwrap_or(0)
            .min(visible.len().saturating_sub(1))
            .saturating_sub(9);
        for (index, (route, state, label)) in visible.iter().enumerate().skip(first).take(10) {
            let marker = if Some(index) == selected { "❯" } else { " " };
            let star = if config.default.as_ref() == Some(&route.name) {
                "*"
            } else {
                " "
            };
            writeln!(
                output,
                "{marker}{star}{:>3}  {}  {state:<8} {label}",
                index + 1,
                route.device
            )?;
        }
        if visible.is_empty() {
            writeln!(output, "No matches")?;
        }
        if let Some(text) = &search {
            write!(output, "/ {text}   ↑↓ Select  Enter Connect  Ctrl+U Clear")?;
        } else {
            write!(
                output,
                "↑↓ or number  Enter Connect  / Search  R Refresh  Q Quit  {digits}"
            )?;
        }
        output.flush()?;
        let Some(key) = keys.next().transpose()? else {
            return Ok(Choice::Cancel);
        };
        match key {
            3 | 4 => return Ok(Choice::Cancel),
            b'\n' | b'\r' => {
                if let Some((route, _, _)) = selected.and_then(|i| visible.get(i)) {
                    return Ok(Choice::Connect((*route).clone()));
                }
                digits.clear();
            }
            27 => {
                if matches!(keys.next().transpose()?, Some(b'[' | b'O')) {
                    digits.clear();
                    match keys.next().transpose()? {
                        Some(b'A') => cursor = cursor.saturating_sub(1),
                        Some(b'B') => cursor = cursor.saturating_add(1),
                        _ => {}
                    }
                }
            }
            21 => {
                search = None;
                digits.clear();
                cursor = 0;
            }
            8 | 127 => {
                if let Some(text) = &mut search {
                    if text.pop().is_none() {
                        search = None;
                    }
                } else {
                    digits.pop();
                }
                cursor = 0;
            }
            _ if search.is_some() => {
                let mut bytes = vec![key];
                while bytes.len() < 4
                    && std::str::from_utf8(&bytes).is_err_and(|e| e.error_len().is_none())
                {
                    let Some(next) = keys.next().transpose()? else {
                        return Ok(Choice::Cancel);
                    };
                    bytes.push(next);
                }
                if let Ok(text) = std::str::from_utf8(&bytes) {
                    if let Some(query) = &mut search {
                        if query.len() < 256 && !text.chars().any(char::is_control) {
                            query.push_str(text);
                            cursor = 0;
                        }
                    }
                }
            }
            b'/' => {
                search = Some(String::new());
                digits.clear();
                cursor = 0;
            }
            b'q' | b'Q' => return Ok(Choice::Cancel),
            b'r' | b'R' => return Ok(Choice::Refresh),
            b'0'..=b'9' if digits.len() < 8 => digits.push(char::from(key)),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A device can have several aliases, including a non-first default.
    #[test]
    fn picker_merges_aliases_and_accepts_the_default_even_without_discovery() {
        let config: Config = serde_json::from_value(json!({
            "version": 2,
            "default": "work",
            "targets": {
                "desk": {"device_id": "aaaaaaaaaaaaaaaa"},
                "work": {"device_id": "aaaaaaaaaaaaaaaa"}
            }
        }))
        .unwrap();
        let mut menu = Vec::new();
        let Choice::Connect(choice) = select(&config, &Value::Null, &b"\n"[..], &mut menu).unwrap()
        else {
            panic!("expected connection")
        };
        assert_eq!(choice.name, "work");
        let text = String::from_utf8(menu).unwrap();
        assert_eq!(text.matches("aaaaaaaaaaaaaaaa").count(), 1);
        assert!(text.contains("desk, work"));
        assert!(text.contains("❯*  1"));
    }

    /// Identical labels, a local controller and invalid input cannot change
    /// which ID the displayed row selects. EOF and q both cancel cleanly.
    #[test]
    fn picker_selects_by_number_and_skips_the_controller() {
        let rows = json!([
            {"id":"aaaaaaaaaaaaaaaa","current":true},
            {"id":"bbbbbbbbbbbbbbbb","name":"lab","online":false},
            {"id":"cccccccccccccccc","name":"lab","online":true}
        ]);
        let config = Config::default();
        let mut menu = Vec::new();
        let Choice::Connect(choice) =
            select(&config, &rows, &b"0\n99\n2\n"[..], &mut menu).unwrap()
        else {
            panic!("expected connection")
        };
        assert_eq!(choice.device, "cccccccccccccccc");
        assert!(!String::from_utf8(menu)
            .unwrap()
            .contains("aaaaaaaaaaaaaaaa"));
        for input in ["", "q\n"] {
            assert!(matches!(
                select(&config, &rows, input.as_bytes(), io::sink()).unwrap(),
                Choice::Cancel
            ));
        }
    }

    #[test]
    fn arrow_search_and_refresh_use_the_displayed_inventory() {
        let rows = json!([
            {"id":"aaaaaaaaaaaaaaaa","name":"office"},
            {"id":"bbbbbbbbbbbbbbbb","name":"工作站"}
        ]);
        for keys in ["\x1b[B\n", "/工作\n", "2\n"] {
            let Choice::Connect(route) =
                select(&Config::default(), &rows, keys.as_bytes(), io::sink()).unwrap()
            else {
                panic!("expected selection")
            };
            assert_eq!(route.device, "bbbbbbbbbbbbbbbb");
        }
        assert!(matches!(
            select(&Config::default(), &rows, &b"r"[..], io::sink()).unwrap(),
            Choice::Refresh
        ));
    }
}

//! Each destination names one UU device. Configuration never starts a network
//! connection and cannot describe an SSH gateway or a second target hop.
use serde::Deserialize;
use serde_json::{json, Value};
use std::{collections::BTreeMap, io::Read, path::Path};

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub version: u32,

    pub default: Option<String>,

    pub targets: BTreeMap<String, Target>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub device_id: String,
}

#[derive(Clone)]
pub struct Connection {
    pub name: String,

    /// The destination itself, never the identity of an intermediate device.
    pub device: String,
}

pub fn valid_device(value: &str) -> bool {
    value.len() == 16
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

impl Connection {
    pub fn description(&self) -> Value {
        json!({"target":self.name,"device_id":self.device})
    }
}

impl Config {
    /// Missing configuration permits discovery and raw device IDs. The old
    /// flat format retains its UU device only; obsolete SSH fields add no target.
    pub fn read(path: &Path) -> Result<Self, String> {
        let file = match std::fs::File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default())
            }
            Err(_) => return Err("无法读取连接配置 / Cannot read connection configuration".into()),
        };
        let mut bytes = Vec::new();
        file.take(65537)
            .read_to_end(&mut bytes)
            .map_err(|_| "Cannot read connection configuration")?;
        if bytes.len() > 65536 {
            return Err("连接配置过大 / Connection configuration exceeds limit".into());
        }
        let value = serde_json::from_slice(&bytes)
            .map_err(|_| "连接配置格式无效 / Invalid connection configuration")?;
        Self::parse(value)
    }

    fn parse(value: Value) -> Result<Self, String> {
        let mut config = if value.get("targets").is_some() || value.get("version").is_some() {
            if value["targets"].as_object().is_some_and(|targets| {
                targets
                    .values()
                    .any(|target| target.get("via").is_some() || target.get("ssh").is_some())
            }) {
                return Err("仅支持直接 UU 目标，请移除 via/ssh 并填写该设备自己的 device_id / Only direct UU targets are supported; replace via/ssh with that device's own device_id".into());
            }
            let config: Self = serde_json::from_value(value)
                .map_err(|_| "目标配置格式无效 / Invalid target configuration")?;
            if config.version != 2 {
                return Err(
                    "连接配置版本不支持 / Unsupported connection configuration version".into(),
                );
            }
            config
        } else {
            let device = value["uu_device_id"]
                .as_str()
                .ok_or("缺少 targets 配置 / Missing target configuration")?;
            // Keep the historical alias for scripts using the old flat format.
            Self {
                version: 2,
                default: Some("windows".into()),
                targets: BTreeMap::from([(
                    "windows".into(),
                    Target {
                        device_id: device.into(),
                    },
                )]),
            }
        };
        config.validate()?;
        if config.default.is_none() && config.targets.len() == 1 {
            config.default = config.targets.keys().next().cloned();
        }
        Ok(config)
    }

    fn validate(&self) -> Result<(), String> {
        if self
            .default
            .as_ref()
            .is_some_and(|name| !self.targets.contains_key(name))
        {
            return Err("默认目标未配置 / Default target is not configured".into());
        }
        for (name, target) in &self.targets {
            if name.is_empty()
                || name.starts_with('-')
                || name.len() > 64
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
            {
                return Err("目标别名无效 / Invalid target alias".into());
            }
            if !valid_device(&target.device_id) {
                return Err(
                    "目标需要自己的有效 UU 设备 ID / A target requires its own valid UU device ID"
                        .into(),
                );
            }
        }
        Ok(())
    }

    pub fn resolve(&self, name: Option<&str>) -> Result<Connection, String> {
        let Some(name) = name.or(self.default.as_deref()) else {
            if self.targets.is_empty() {
                return Err("用 uu devices 查看设备 ID，再指定目标 / Run uu devices and specify a device ID".into());
            }
            let choices = self.targets.keys().cloned().collect::<Vec<_>>().join(", ");
            return Err(format!(
                "请指定目标或配置 default / Specify a target or configure default ({choices})"
            ));
        };
        if let Some(target) = self.targets.get(name) {
            return Ok(Connection {
                name: name.into(),
                device: target.device_id.clone(),
            });
        }
        if valid_device(name) {
            return Ok(Connection {
                name: name.into(),
                device: name.into(),
            });
        }
        Err("未找到目标；用 uu devices 查询该设备自己的 UU ID，或用 uu targets 查看别名 / Unknown target; find its own UU ID with uu devices or inspect aliases with uu targets".into())
    }

    /// Only an explicitly held connection can override the configured default.
    /// A transient exec or file transfer must never redirect another command.
    pub fn current(&self, snapshot: &Value) -> Result<Option<Connection>, String> {
        let rows = snapshot["connections"]
            .as_array()
            .ok_or("Invalid connection inventory")?;
        let mut pinned = rows
            .iter()
            .filter(|row| row["state"] == "connected" && row["explicit_connection"] == true);
        let Some(row) = pinned.next() else {
            if rows.iter().any(|row| {
                matches!(
                    row["state"].as_str(),
                    Some(
                        "inspection_failed" | "running_status_unavailable" | "starting_or_closing"
                    )
                )
            }) {
                return Err("当前连接状态不明确，请指定目标 / Cannot confirm current connection; specify a target".into());
            }
            return Ok(None);
        };
        if pinned.next().is_some() {
            return Err(
                "多个活动连接，请指定目标 / Specify a device for multiple connections".into(),
            );
        }
        let id = row["device_id"]
            .as_str()
            .filter(|id| valid_device(id))
            .ok_or("无法确认当前设备 / Cannot identify current device")?;
        let alias = self
            .targets
            .iter()
            .find(|(_, target)| target.device_id == id);
        Ok(Some(Connection {
            name: alias.map_or(id, |(name, _)| name).to_owned(),
            device: id.to_owned(),
        }))
    }

    pub fn descriptions(&self) -> Result<Vec<Value>, String> {
        self.targets
            .keys()
            .map(|name| {
                self.resolve(Some(name)).map(|target| {
                    let mut row = target.description();
                    row["default"] = json!(self.default.as_ref() == Some(name));
                    row
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Synthetic device IDs stand in for two independently reachable UU hosts.
    fn fixture() -> Value {
        json!({"version":2,"default":"pc","targets":{
            "pc":{"device_id":"aaaaaaaaaaaaaaaa"},
            "linux":{"device_id":"bbbbbbbbbbbbbbbb"}}})
    }

    /// Only pinned connections override defaults. Never guess between devices.
    #[test]
    fn active_device_excludes_implicit_and_ambiguous_connections() {
        let config = Config::parse(fixture()).unwrap();
        let active =
            json!({"device_id":"bbbbbbbbbbbbbbbb","state":"connected","explicit_connection":true});
        let implicit =
            json!({"device_id":"aaaaaaaaaaaaaaaa","state":"connected","explicit_connection":false});
        assert!(config
            .current(&json!({"connections":[implicit]}))
            .unwrap()
            .is_none());
        let route = config
            .current(&json!({"connections":[implicit,active]}))
            .unwrap()
            .unwrap();
        assert_eq!(route.name, "linux");
        let failed = json!({"state":"inspection_failed"});
        assert!(config.current(&json!({"connections":[failed]})).is_err());
        let route = config
            .current(&json!({"connections":[failed,active]}))
            .unwrap()
            .unwrap();
        assert_eq!(route.device, "bbbbbbbbbbbbbbbb");
        assert!(config
            .current(&json!({"connections":[active,active]}))
            .is_err());
    }

    /// Every alias resolves to its own device; a raw ID needs no alias config.
    #[test]
    fn named_destinations_resolve_to_their_own_uu_device() {
        let config = Config::parse(fixture()).unwrap();
        assert_eq!(config.resolve(None).unwrap().device, "aaaaaaaaaaaaaaaa");
        assert_eq!(
            config.resolve(Some("linux")).unwrap().device,
            "bbbbbbbbbbbbbbbb"
        );
        assert_eq!(
            Config::default()
                .resolve(Some("cccccccccccccccc"))
                .unwrap()
                .device,
            "cccccccccccccccc"
        );
        assert!(config
            .descriptions()
            .unwrap()
            .iter()
            .all(|row| row.get("via").is_none()));
    }

    /// Obsolete flat SSH fields, including malformed values, cannot create a
    /// second target or redirect the direct Windows connection after migration.
    #[test]
    fn legacy_configuration_retains_only_the_direct_device() {
        let config=Config::parse(json!({"uu_device_id":"aaaaaaaaaaaaaaaa","ssh_host":"host;exit","ssh_user":"test","ssh_port":0})).unwrap();
        assert_eq!(config.resolve(None).unwrap().device, "aaaaaaaaaaaaaaaa");
        assert_eq!(config.targets.len(), 1);
        assert!(config.resolve(Some("linux-via-windows")).is_err());
        assert!(config.resolve(Some("linux")).is_err());
    }

    /// Reject gateway fields and missing/invalid IDs before connecting. A saved
    /// password cannot turn target configuration into a different login source.
    #[test]
    fn indirect_or_invalid_targets_fail_before_connection() {
        for target in [
            json!({"via":"pc","ssh":{"host":"host","user":"test"}}),
            json!({"device_id":"bbbbbbbbbbbbbbbb","via":"pc"}),
            json!({"device_id":"bbbbbbbbbbbbbbbb","ssh":null}),
            json!({"device_id":"bbbbbbbbbbbbbbbb","password":"never-accepted"}),
            json!({"device_id":"192.0.2.10"}),
            json!({}),
        ] {
            let mut value = fixture();
            value["targets"]["linux"] = target;
            assert!(Config::parse(value).is_err());
        }
        let mut future = fixture();
        future["version"] = json!(99);
        assert!(Config::parse(future).is_err());
    }
}

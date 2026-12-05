//! Named destinations separate user intent from the connection route. Loading
//! and resolving configuration never starts UU, SSH, or a remote terminal.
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
    pub device_id: Option<String>,

    pub via: Option<String>,

    pub ssh: Option<Ssh>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ssh {
    pub host: String,

    pub user: String,

    #[serde(default = "ssh_port")]
    pub port: u16,
}

fn ssh_port() -> u16 {
    22
}

#[derive(Clone)]
pub struct Connection {
    pub name: String,

    /// The only UU device contacted, also when the destination is behind it.
    pub device: String,

    pub via: Option<String>,

    pub ssh: Option<Ssh>,
}

pub fn valid_device(value: &str) -> bool {
    value.len() == 16
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

impl Ssh {
    fn validate(&self) -> Result<(), String> {
        let atom = |value: &str, colon: bool| {
            !value.is_empty()
                && !value.starts_with('-')
                && value.len() <= 255
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b) || colon && b == b':')
        };
        if self.port == 0 || !atom(&self.host, true) || !atom(&self.user, false) {
            return Err("SSH 目标配置无效 / Invalid SSH destination configuration".into());
        }
        Ok(())
    }
}

impl Connection {
    /// Only route parameters cross this anonymous pipe. No login token, private
    /// key, password, or terminal data is included in the backend configuration.
    pub fn backend_route(&self) -> Option<Value> {
        self.ssh.as_ref().map(|ssh| {
            json!({
                "target": self.name,
                "uu_device_id": self.device, "ssh_host": ssh.host,
                "ssh_user": ssh.user, "ssh_port": ssh.port,
            })
        })
    }

    pub fn description(&self) -> Value {
        json!({"target":self.name,"device_id":self.device,"via":self.via,
            "route":if self.ssh.is_some(){"uu-terminal-ssh"}else{"uu-terminal"}})
    }
}

impl Config {
    /// Missing configuration is valid for discovery and direct device IDs. Old
    /// flat configuration becomes two in-memory targets without rewriting it.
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
        let value: Value = serde_json::from_slice(&bytes)
            .map_err(|_| "连接配置格式无效 / Invalid connection configuration")?;
        Self::parse(value)
    }

    fn parse(value: Value) -> Result<Self, String> {
        let config = if value.get("targets").is_some() || value.get("version").is_some() {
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
            let mut targets = BTreeMap::from([(
                "windows".into(),
                Target {
                    device_id: Some(device.into()),
                    via: None,
                    ssh: None,
                },
            )]);
            if value.get("ssh_host").is_some()
                || value.get("ssh_user").is_some()
                || value.get("ssh_port").is_some()
            {
                let ssh = Ssh {
                    host: value["ssh_host"].as_str().ok_or("Missing SSH host")?.into(),
                    user: value["ssh_user"].as_str().ok_or("Missing SSH user")?.into(),
                    port: value
                        .get("ssh_port")
                        .map(|port| port.as_u64().and_then(|port| u16::try_from(port).ok()))
                        .unwrap_or(Some(22))
                        .ok_or("Invalid SSH port")?,
                };
                targets.insert(
                    "linux-via-windows".into(),
                    Target {
                        device_id: None,
                        via: Some("windows".into()),
                        ssh: Some(ssh),
                    },
                );
            }
            Self {
                version: 2,
                default: Some("windows".into()),
                targets,
            }
        };
        config.validate()?;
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
            match (&target.device_id, &target.via, &target.ssh) {
                (Some(device), None, None) if valid_device(device) => {},
                (None, Some(gateway), Some(ssh)) => {
                    ssh.validate()?;
                    if !self.targets.get(gateway).is_some_and(|target| target.device_id.as_ref().is_some_and(|device|valid_device(device)) && target.via.is_none() && target.ssh.is_none()) {
                        return Err("跳板必须指向直接 UU 目标 / Gateway must name a direct UU target".into());
                    }
                }
                _ => return Err("目标必须选择直接 UU 或经跳板连接 / Target must select a direct UU device or gateway route".into()),
            }
        }
        Ok(())
    }

    pub fn resolve(&self, name: Option<&str>) -> Result<Connection, String> {
        let name = name
            .or(self.default.as_deref())
            .ok_or("请指定目标：uu connect NAME / Specify a target: uu connect NAME")?;
        if let Some(target) = self.targets.get(name) {
            let device = match (&target.device_id, &target.via) {
                (Some(device), None) => device.clone(),
                (None, Some(gateway)) => self.targets[gateway]
                    .device_id
                    .clone()
                    .ok_or("Invalid gateway")?,
                _ => return Err("Invalid target route".into()),
            };
            return Ok(Connection {
                name: name.into(),
                device,
                via: target.via.clone(),
                ssh: target.ssh.clone(),
            });
        }
        if valid_device(name) {
            return Ok(Connection {
                name: name.into(),
                device: name.into(),
                via: None,
                ssh: None,
            });
        }
        Err("未找到目标；用 uu targets 查看配置 / Unknown target; use uu targets to view configured destinations".into())
    }

    pub fn descriptions(&self) -> Result<Vec<Value>, String> {
        self.targets
            .keys()
            .map(|name| {
                self.resolve(Some(name)).map(|route| {
                    let mut row = route.description();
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

    /// Synthetic UUIDs and reserved addresses only; no network or user config.
    fn fixture() -> Value {
        json!({"version":2,"default":"pc","targets":{
            "pc":{"device_id":"aaaaaaaaaaaaaaaa"},
            "linux-via-windows":{"via":"pc","ssh":{"host":"192.0.2.10","user":"test"}},
            "linux":{"device_id":"bbbbbbbbbbbbbbbb"}}})
    }

    /// The endpoint name selects its route; a Linux alias never silently makes
    /// a local direct SSH connection that would bypass its configured UU gateway.
    #[test]
    fn named_destinations_resolve_to_the_correct_uu_device() {
        let config = Config::parse(fixture()).unwrap();
        assert_eq!(config.resolve(None).unwrap().device, "aaaaaaaaaaaaaaaa");
        let route = config.resolve(Some("linux-via-windows")).unwrap();
        assert_eq!(route.device, "aaaaaaaaaaaaaaaa");
        assert_eq!(route.via.as_deref(), Some("pc"));
        assert_eq!(route.backend_route().unwrap()["ssh_port"], 22);
        let linux = config.resolve(Some("linux")).unwrap();
        assert_eq!(linux.device, "bbbbbbbbbbbbbbbb");
        assert!(linux.backend_route().is_none());
        assert!(linux.via.is_none());
        assert_eq!(
            Config::default()
                .resolve(Some("cccccccccccccccc"))
                .unwrap()
                .device,
            "cccccccccccccccc"
        );
    }

    /// Keep the old user's Windows and Linux routes, with a direct UU default.
    #[test]
    fn legacy_configuration_is_adapted_without_losing_the_gateway() {
        let config = Config::parse(json!({"uu_device_id":"aaaaaaaaaaaaaaaa","ssh_host":"192.0.2.10","ssh_user":"test","ssh_port":2222})).unwrap();
        assert!(config.resolve(None).unwrap().ssh.is_none());
        assert_eq!(
            config
                .resolve(Some("linux-via-windows"))
                .unwrap()
                .ssh
                .unwrap()
                .port,
            2222
        );
        assert!(
            config.resolve(Some("linux")).is_err(),
            "an old SSH route must not impersonate a direct Linux UU device"
        );
    }

    /// Reject dangling/cyclic gateways, mixed routes, unknown keys, and shell
    /// syntax before opening a UU connection or allocating a remote terminal.
    #[test]
    fn invalid_routes_fail_before_connection() {
        for target in [
            json!({"via":"missing","ssh":{"host":"host","user":"test"}}),
            json!({"via":"linux-via-windows","ssh":{"host":"host","user":"test"}}),
            json!({"device_id":"bbbbbbbbbbbbbbbb","via":"pc","ssh":{"host":"host","user":"test"}}),
            json!({"via":"pc","ssh":{"host":"host;exit","user":"test"}}),
            json!({"device_id":"bbbbbbbbbbbbbbbb","password":"never-accepted"}),
        ] {
            let mut value = fixture();
            value["targets"]["linux-via-windows"] = target;
            assert!(Config::parse(value).is_err());
        }
        let mut future = fixture();
        future["version"] = json!(99);
        assert!(Config::parse(future).is_err());
    }
}

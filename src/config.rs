use std::{collections::BTreeMap, fs};

use serde::Deserialize;
use toml::{Table, Value};

use crate::{colors, store::Role};

/// The shipped file is the only place defaults are written down.
pub const DEFAULT: &str = include_str!("default_config.toml");
const PATH: &str = "data/config.toml";

#[derive(Clone, Deserialize)]
pub struct Config {
    pub accent: String,
    pub teams: Teams,
    pub nametags: Nametags,
    pub chat: Chat,
    pub roles: Roles,
    pub sounds: Sounds,
    messages: BTreeMap<String, String>,
    menu: BTreeMap<String, String>,
    items: BTreeMap<String, String>,
}

#[derive(Clone, Deserialize)]
pub struct Teams {
    pub max_members: usize,
    pub name_min_length: usize,
    pub name_max_length: usize,
    pub default_color: String,
    pub default_friendly_fire: bool,
    pub invite_expiry_seconds: u64,
    pub home_warmup_seconds: u32,
    pub cancel_home_on_move: bool,
}

#[derive(Clone, Deserialize)]
pub struct Nametags {
    pub enabled: bool,
    pub prefix: String,
    pub color_names: bool,
}

#[derive(Clone, Deserialize)]
pub struct Chat {
    pub format: String,
    pub spy_format: String,
}

#[derive(Clone, Deserialize)]
pub struct Roles {
    pub leader: String,
    pub officer: String,
    pub member: String,
    pub leader_icon: String,
    pub officer_icon: String,
    pub member_icon: String,
}

#[derive(Clone, Deserialize)]
pub struct Sounds {
    pub open: Sound,
    pub success: Sound,
    pub error: Sound,
    pub invite: Sound,
    pub countdown: Sound,
    pub teleport: Sound,
}

#[derive(Clone, Deserialize)]
pub struct Sound {
    pub name: String,
    pub volume: f32,
    pub pitch: f32,
}

impl Config {
    /// Reads the config, writing the default file on first start.
    pub fn load() -> Result<Self, String> {
        match fs::read_to_string(PATH) {
            Ok(text) => Self::parse(&text),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                fs::write(PATH, DEFAULT).map_err(|e| format!("cannot write config.toml: {e}"))?;
                Self::parse("")
            }
            Err(error) => Err(format!("cannot read config.toml: {error}")),
        }
    }

    /// Parses a user's file on top of the defaults.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut merged: Table = DEFAULT.parse().map_err(|e| format!("{e}"))?;
        merge(&mut merged, text.parse().map_err(|e| format!("{e}"))?);
        let config: Self = merged.try_into().map_err(|e| format!("{e}"))?;
        config.check()?;
        Ok(config)
    }

    fn check(&self) -> Result<(), String> {
        let teams = &self.teams;
        if !(1..=21).contains(&teams.max_members) {
            return Err("teams.max_members must be between 1 and 21".into());
        }
        if teams.name_min_length < 1
            || teams.name_max_length > 32
            || teams.name_min_length > teams.name_max_length
        {
            return Err("teams.name_min_length and name_max_length must be 1 to 32, min first".into());
        }
        if colors::find(&teams.default_color).is_none() {
            return Err(format!(
                "teams.default_color: {:?} is not a team colour",
                teams.default_color
            ));
        }
        let s = &self.sounds;
        for (name, sound) in [
            ("open", &s.open),
            ("success", &s.success),
            ("error", &s.error),
            ("invite", &s.invite),
            ("countdown", &s.countdown),
            ("teleport", &s.teleport),
        ] {
            // A client that gets a malformed id disconnects, so catch those here.
            let (namespace, path) = sound.name.split_once(':').unwrap_or(("minecraft", &sound.name));
            let ok = |text: &str| {
                text.bytes()
                    .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' | b'.' | b'/'))
            };
            if !sound.name.is_empty() && !(ok(namespace) && ok(path) && !namespace.contains('/')) {
                return Err(format!("sounds.{name}: {:?} is not a sound id", sound.name));
            }
        }
        Ok(())
    }

    /// A chat message. Unknown keys show as themselves, so a typo is easy to spot.
    pub fn msg<'a>(&'a self, key: &'a str) -> &'a str {
        self.messages.get(key).map_or(key, String::as_str)
    }

    /// A menu text.
    pub fn ui<'a>(&'a self, key: &'a str) -> &'a str {
        self.menu.get(key).map_or(key, String::as_str)
    }

    /// A menu item id, with `{dye}` filled in.
    pub fn item(&self, key: &str, dye: &str) -> String {
        self.items
            .get(key)
            .map_or("paper", String::as_str)
            .replace("{dye}", dye)
    }

    pub fn role(&self, role: Role) -> &str {
        match role {
            Role::Leader => &self.roles.leader,
            Role::Officer => &self.roles.officer,
            Role::Member => &self.roles.member,
        }
    }

    pub fn role_icon(&self, role: Role) -> &str {
        match role {
            Role::Leader => &self.roles.leader_icon,
            Role::Officer => &self.roles.officer_icon,
            Role::Member => &self.roles.member_icon,
        }
    }

    /// Item ids from `[items]`, before `{dye}` is filled in.
    pub fn item_templates(&self) -> impl Iterator<Item = &String> {
        self.items.values()
    }

    pub fn rules(&self) -> crate::store::Rules {
        crate::store::Rules {
            min_name: self.teams.name_min_length,
            max_name: self.teams.name_max_length,
            max_members: self.teams.max_members,
        }
    }
}

fn merge(base: &mut Table, over: Table) {
    for (key, value) in over {
        match (base.get_mut(&key), value) {
            (Some(Value::Table(base)), Value::Table(over)) => merge(base, over),
            (_, value) => {
                base.insert(key, value);
            }
        }
    }
}

pub fn parse_hex(text: &str) -> Option<(u8, u8, u8)> {
    let hex = text
        .strip_prefix('#')
        .filter(|hex| hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()))?;
    let value = u32::from_str_radix(hex, 16).ok()?;
    Some(((value >> 16) as u8, (value >> 8) as u8, value as u8))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_partial_file_keeps_the_other_defaults() {
        let config = Config::parse("[teams]\nmax_members = 4\n[messages]\njoined = \"hi\"").unwrap();
        assert_eq!(config.teams.max_members, 4);
        assert_eq!(config.teams.name_max_length, 16);
        assert_eq!(config.msg("joined"), "hi");
        assert!(config.msg("left").contains("{team}"));
    }

    #[test]
    fn mistakes_are_refused() {
        assert!(Config::parse("[teams]\nmax_members = 30").is_err());
        assert!(Config::parse("[teams]\ndefault_color = \"pink\"").is_err());
        assert!(Config::parse("[sounds.open]\nname = \"Bad Sound\"").is_err());
    }

    /// Every text the code asks for is in the shipped file.
    #[test]
    fn every_key_has_a_default() {
        let config = Config::parse("").unwrap();
        let sources = [
            include_str!("lib.rs"),
            include_str!("actions.rs"),
            include_str!("gui.rs"),
            include_str!("store.rs"),
        ];
        let find = |sources: &[&str], call: &str| -> Vec<String> {
            sources
                .iter()
                .flat_map(|source| source.split(call).skip(1))
                .filter_map(|rest| Some(rest[..rest.find('"')?].to_string()))
                .collect()
        };
        let keys = |call: &str| find(&sources, call);
        // The error messages, from `Error::key`
        let errors = find(&[include_str!("store.rs")], "=> \"");
        assert!(errors.len() > 10);
        for key in keys("msg(\"").into_iter().chain(errors) {
            assert!(config.messages.contains_key(&key), "[messages] has no {key}");
        }
        for key in keys("ui(\"") {
            assert!(config.menu.contains_key(&key), "[menu] has no {key}");
        }
        for key in keys("item(\"") {
            assert!(config.items.contains_key(&key), "[items] has no {key}");
        }
    }
}

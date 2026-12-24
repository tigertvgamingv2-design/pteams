//! Shows the team before members' names, using scoreboard teams. Each world has its own scoreboard,
//! so every change goes to all of them.
//!
//! A scoreboard team has the team's own name, so chat plugins that show the scoreboard team (such
//! as `{TEAMNAME}`) show it properly. Pumpkin does not save scoreboards, so the teams made since the
//! server started are remembered here.

use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex, MutexGuard, PoisonError},
};

use pumpkin_plugin_api::{
    Server, TeamSettings, TeamSettingsBuilder, common::NamedColor, text::TextComponent,
};

use crate::{cfg, colors, store::Team, text, v};

/// The scoreboard team made for each team, by team id.
static MADE: LazyLock<Mutex<HashMap<u32, String>>> = LazyLock::new(Default::default);

fn made() -> MutexGuard<'static, HashMap<u32, String>> {
    MADE.lock().unwrap_or_else(PoisonError::into_inner)
}

fn named(name: &str) -> NamedColor {
    match name {
        "black" => NamedColor::Black,
        "dark_blue" => NamedColor::DarkBlue,
        "dark_green" => NamedColor::DarkGreen,
        "dark_aqua" => NamedColor::DarkAqua,
        "dark_red" => NamedColor::DarkRed,
        "dark_purple" => NamedColor::DarkPurple,
        "gold" => NamedColor::Gold,
        "gray" => NamedColor::Gray,
        "dark_gray" => NamedColor::DarkGray,
        "blue" => NamedColor::Blue,
        "green" => NamedColor::Green,
        "aqua" => NamedColor::Aqua,
        "red" => NamedColor::Red,
        "light_purple" => NamedColor::LightPurple,
        "yellow" => NamedColor::Yellow,
        _ => NamedColor::White,
    }
}

fn settings(team: &Team) -> TeamSettings {
    let config = cfg();
    let color = colors::of(&team.color);
    let prefix = text(
        &config.nametags.prefix,
        &[("team", v(&team.name)), ("color", v(color.amp()))],
    );
    let name_color = if config.nametags.color_names {
        named(color.name)
    } else {
        NamedColor::White
    };
    TeamSettingsBuilder::new()
        .display_name(TextComponent::text(&team.name))
        .friendly_fire(team.friendly_fire)
        .color(name_color)
        .prefix(prefix)
        .build()
}

/// The team's name, unless someone made a scoreboard team by that name with `/team add`.
fn board_name(server: &Server, team: &Team) -> String {
    let ours = made().get(&team.id).cloned();
    let taken = ours.as_deref() != Some(team.name.as_str())
        && server
            .get_all_worlds()
            .iter()
            .any(|world| world.get_scoreboard().get_team(&team.name).is_some());
    if taken {
        format!("pt_{}", team.id)
    } else {
        team.name.clone()
    }
}

fn remove_board(server: &Server, name: &str) {
    for world in server.get_all_worlds() {
        let scoreboard = world.get_scoreboard();
        if scoreboard.get_team(name).is_some() {
            scoreboard.remove_team(name);
        }
    }
}

/// Creates or updates the team on every world, with exactly its members in it.
pub fn sync(server: &Server, team: &Team) {
    if !cfg().nametags.enabled {
        return;
    }
    let name = board_name(server, team);
    // A renamed team moves to a scoreboard team with the new name.
    let old = made().insert(team.id, name.clone());
    if let Some(old) = old.filter(|old| *old != name) {
        remove_board(server, &old);
    }
    for world in server.get_all_worlds() {
        let scoreboard = world.get_scoreboard();
        if scoreboard.get_team(&name).is_some() {
            scoreboard.update_team(&name, settings(team));
        } else {
            scoreboard.create_team(&name, settings(team));
        }
        let current = scoreboard.get_team_players(&name);
        for member in &team.members {
            if !current.contains(&member.name) {
                scoreboard.add_player_to_team(&name, &member.name);
            }
        }
        for player in current {
            if team.member_named(&player).is_none() {
                scoreboard.remove_player_from_team(&name, &player);
            }
        }
    }
}

pub fn forget_player(server: &Server, team: u32, player: &str) {
    let Some(name) = made().get(&team).cloned() else {
        return;
    };
    for world in server.get_all_worlds() {
        let scoreboard = world.get_scoreboard();
        if scoreboard.get_team(&name).is_some() {
            scoreboard.remove_player_from_team(&name, player);
        }
    }
}

pub fn remove(server: &Server, team: u32) {
    let name = made().remove(&team);
    if let Some(name) = name {
        remove_board(server, &name);
    }
}

/// Matches every world to the saved teams, or clears ours when name tags are off.
pub fn sync_all(server: &Server) {
    let teams: Vec<Team> = crate::store().teams.values().cloned().collect();
    let enabled = cfg().nametags.enabled;
    let gone: Vec<u32> = made()
        .keys()
        .filter(|id| !enabled || !teams.iter().any(|t| t.id == **id))
        .copied()
        .collect();
    for id in gone {
        remove(server, id);
    }
    for team in &teams {
        sync(server, team);
    }
}

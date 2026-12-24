//! What players do to teams, from a command or a menu click. Every step checks again whether the
//! player may do it, since menu clicks can be sent by a modified client.

use std::{future::Future, pin::Pin, time::Instant};

use pumpkin_plugin_api::{
    Player, Server, scheduler::schedule_delayed_task, text::TextComponent, uuid::Uuid,
};

use crate::{
    Invite, cfg, colors, component, date, deny,
    format::{Value, Values, render},
    msg, nametags,
    nbt::Nbt,
    online, pid, raw, session, sound,
    store::{self, Action, Error, Home, Left, PlayerId, Role, Team},
    tell, text, v,
};

type Vals = Vec<(&'static str, Value)>;

/// `{team}`, `{color}` and `{color_name}`
pub fn team_values(team: &Team) -> Vals {
    let color = colors::of(&team.color);
    vec![
        ("team", v(&team.name)),
        ("color", v(color.amp())),
        ("color_name", v(color.pretty())),
    ]
}

fn with(mut values: Vals, extra: Vals) -> Vals {
    values.extend(extra);
    values
}

/// Explains why something was refused.
pub fn fail(player: &Player, error: Error, extra: Values) {
    let config = cfg();
    let max = if error == Error::BadName {
        config.teams.name_max_length
    } else {
        config.teams.max_members
    };
    let mut values: Vec<(&str, Value)> = vec![
        ("min", v(config.teams.name_min_length)),
        ("max", v(max)),
    ];
    values.extend(extra.iter().cloned());
    deny(player, config.msg(error.key()), &values);
}

/// Tells every online member, except one if given.
fn notify(server: &Server, team: &Team, message: &str, values: Values, except: Option<&str>) {
    for member in &team.members {
        if Some(member.id.as_str()) == except {
            continue;
        }
        if let Some(player) = online(server, &member.id) {
            tell(&player, message, values);
        }
    }
}

/// Runs a change on the store and saves it if it worked.
fn change<T>(apply: impl FnOnce(&mut store::Store) -> Result<T, Error>) -> Result<T, Error> {
    let mut store = crate::store();
    let result = apply(&mut store);
    if result.is_ok() {
        store::save(&store);
    }
    result
}

fn my_team(player: &Player) -> Option<Team> {
    crate::store().team_of(&pid(player)).cloned()
}

/// The name a member of the player's team goes by.
fn name_of(player: &Player, member: &str) -> String {
    my_team(player)
        .and_then(|team| Some(team.member(member)?.name.clone()))
        .unwrap_or_default()
}

pub fn create(server: &Server, player: &Player, name: &str) {
    let config = cfg();
    let me = pid(player);
    let result = change(|store| {
        store
            .create(
                &me,
                &player.get_name(),
                name,
                &config.teams.default_color,
                config.teams.default_friendly_fire,
                &config.rules(),
                crate::now(),
            )
            .cloned()
    });
    match result {
        Ok(team) => {
            session().invites.remove(&me);
            tell(player, &msg("created"), &team_values(&team));
            sound(player, |s| &s.success);
            nametags::sync(server, &team);
        }
        Err(error) => fail(player, error, &[("team", raw(name))]),
    }
}

pub fn invite_named(server: &Server, player: &Player, name: &str) -> bool {
    match server.get_player_by_name(name) {
        Some(target) => invite(server, player, &target),
        None => {
            deny(player, &msg("player_not_found"), &[("player", raw(name))]);
            false
        }
    }
}

pub fn invite(server: &Server, player: &Player, target: &Player) -> bool {
    let config = cfg();
    let (me, them) = (pid(player), pid(target));
    let target_name = target.get_name();
    if me == them {
        fail(player, Error::CannotTargetSelf, &[]);
        return false;
    }
    let checked = {
        let store = crate::store();
        store.allowed(&me, Action::Invite).cloned().and_then(|team| {
            if store.team_of(&them).is_some() {
                Err(Error::TargetInTeam)
            } else if team.members.len() >= config.teams.max_members {
                Err(Error::TeamFull)
            } else {
                Ok(team)
            }
        })
    };
    let team = match checked {
        Ok(team) => team,
        Err(error) => {
            fail(player, error, &[("player", v(&target_name))]);
            return false;
        }
    };
    let is_new = {
        let mut session = session();
        let invites = session.invites_for(&them, config.teams.invite_expiry_seconds);
        let is_new = !invites.iter().any(|invite| invite.team == team.id);
        if is_new {
            invites.insert(
                0,
                Invite {
                    team: team.id,
                    inviter: player.get_name(),
                    at: Instant::now(),
                },
            );
        }
        is_new
    };
    if !is_new {
        deny(player, &msg("already_invited"), &[("player", v(&target_name))]);
        return false;
    }

    let minutes = config.teams.invite_expiry_seconds.div_ceil(60);
    tell(
        player,
        &msg("invite_sent"),
        &[("player", v(&target_name)), ("minutes", v(minutes))],
    );
    sound(player, |s| &s.success);
    let values = with(
        team_values(&team),
        vec![("actor", v(player.get_name())), ("player", v(&target_name))],
    );
    notify(server, &team, &msg("invite_team"), &values, Some(&me));

    let values = with(team_values(&team), vec![("player", v(player.get_name()))]);
    tell(target, &msg("invite_received"), &values);
    target.send_system_message(invite_buttons(&team), false);
    sound(target, |s| &s.invite);
    true
}

/// `[ACCEPT]  [DENY]`, which run the commands when clicked.
fn invite_buttons(team: &Team) -> TextComponent {
    let accent = cfg().accent.clone();
    let values = team_values(team);
    let button = |label: &str, hover: &str, command: String| {
        render(label, &accent, &values)
            .with(
                "click_event",
                Nbt::Compound(vec![
                    ("action", "run_command".into()),
                    ("command", command.into()),
                ]),
            )
            .with(
                "hover_event",
                Nbt::Compound(vec![
                    ("action", "show_text".into()),
                    ("value", render(hover, &accent, &values)),
                ]),
            )
    };
    let line = Nbt::Compound(vec![
        ("text", "".into()),
        (
            "extra",
            Nbt::List(vec![
                render(&msg("prefix"), &accent, &[]),
                button(
                    &msg("invite_accept_button"),
                    &msg("invite_accept_hover"),
                    format!("/pteams accept {}", team.name),
                ),
                Nbt::Compound(vec![("text", "  ".into())]),
                button(
                    &msg("invite_deny_button"),
                    &msg("invite_deny_hover"),
                    format!("/pteams deny {}", team.name),
                ),
            ]),
        ),
    ]);
    component(&line)
}

/// Finds the team an answer is for: the one named, or the newest invite.
fn invited_team(player: &Player, name: Option<&str>) -> Option<u32> {
    let me = pid(player);
    let wanted = match name {
        Some(name) => match crate::store().named(name).map(|t| t.id) {
            Some(id) => Some(id),
            None => {
                deny(player, &msg("team_not_found"), &[("team", raw(name))]);
                return None;
            }
        },
        None => None,
    };
    let expiry = cfg().teams.invite_expiry_seconds;
    let found = {
        let mut session = session();
        let invites = session.invites_for(&me, expiry);
        match wanted {
            Some(id) => invites.iter().any(|i| i.team == id).then_some(id),
            None => invites.first().map(|i| i.team),
        }
    };
    if found.is_none() {
        match name {
            Some(name) => deny(player, &msg("no_invite"), &[("team", raw(name))]),
            None => deny(player, &msg("no_invites"), &[]),
        }
    }
    found
}

pub fn accept(server: &Server, player: &Player, name: Option<&str>) -> bool {
    match invited_team(player, name) {
        Some(id) => accept_id(server, player, id),
        None => false,
    }
}

pub fn accept_id(server: &Server, player: &Player, id: u32) -> bool {
    let config = cfg();
    let me = pid(player);
    let invited = session()
        .invites_for(&me, config.teams.invite_expiry_seconds)
        .iter()
        .any(|i| i.team == id);
    let team_name = crate::store().teams.get(&id).map(|t| t.name.clone());
    let Some(team_name) = team_name.filter(|_| invited) else {
        // Expired, or the team is gone.
        forget_invite(&me, id);
        deny(player, &msg("no_invites"), &[]);
        return false;
    };
    let result = change(|store| {
        store
            .join(id, &me, &player.get_name(), &config.rules(), crate::now())
            .cloned()
    });
    match result {
        Ok(team) => {
            session().invites.remove(&me);
            tell(player, &msg("joined"), &team_values(&team));
            sound(player, |s| &s.success);
            let values = with(team_values(&team), vec![("player", v(player.get_name()))]);
            notify(server, &team, &msg("member_joined"), &values, Some(&me));
            nametags::sync(server, &team);
            true
        }
        Err(error) => {
            if error == Error::NoTeam {
                forget_invite(&me, id);
            }
            fail(player, error, &[("team", v(&team_name))]);
            false
        }
    }
}

fn forget_invite(player: &str, team: u32) {
    if let Some(invites) = session().invites.get_mut(player) {
        invites.retain(|i| i.team != team);
    }
}

pub fn deny_invite(server: &Server, player: &Player, name: Option<&str>) {
    if let Some(id) = invited_team(player, name) {
        deny_id(server, player, id);
    }
}

pub fn deny_id(server: &Server, player: &Player, id: u32) {
    let me = pid(player);
    forget_invite(&me, id);
    let Some(team) = crate::store().teams.get(&id).cloned() else {
        return;
    };
    tell(player, &msg("invite_denied"), &team_values(&team));
    let values = with(team_values(&team), vec![("player", v(player.get_name()))]);
    notify(server, &team, &msg("invite_denied_team"), &values, None);
}

pub fn leave(server: &Server, player: &Player) -> bool {
    let me = pid(player);
    match change(|store| store.leave(&me)) {
        Ok(left) => {
            session().chat.remove(&me);
            let name = player.get_name();
            match left {
                Left::Left(team) => {
                    tell(player, &msg("left"), &team_values(&team));
                    let values = with(team_values(&team), vec![("player", v(&name))]);
                    notify(server, &team, &msg("member_left"), &values, None);
                    nametags::forget_player(server, team.id, &name);
                }
                Left::Disbanded(team) => {
                    tell(player, &msg("left"), &team_values(&team));
                    forget_team(server, &team);
                }
            }
            true
        }
        Err(error) => {
            fail(player, error, &[]);
            false
        }
    }
}

pub fn disband(server: &Server, player: &Player) -> bool {
    let me = pid(player);
    let result = change(|store| {
        let id = store.allowed(&me, Action::Disband)?.id;
        store.disband(id).ok_or(Error::NotInTeam)
    });
    match result {
        Ok(team) => {
            disbanded(server, &team, &player.get_name());
            true
        }
        Err(error) => {
            fail(player, error, &[]);
            false
        }
    }
}

/// Tells the members of a team that is gone, and clears what pointed at it.
pub fn disbanded(server: &Server, team: &Team, actor: &str) {
    let values = with(team_values(team), vec![("actor", v(actor))]);
    notify(server, team, &msg("disbanded"), &values, None);
    forget_team(server, team);
}

/// Clears the name tags, chat toggles and invites of a team that is gone.
fn forget_team(server: &Server, team: &Team) {
    nametags::remove(server, team.id);
    let mut session = session();
    for member in &team.members {
        session.chat.remove(&member.id);
    }
    for invites in session.invites.values_mut() {
        invites.retain(|i| i.team != team.id);
    }
}

/// The id of a teammate, or None after telling the player why not.
pub fn member_named(player: &Player, name: &str) -> Option<PlayerId> {
    let found = match my_team(player) {
        None => Err(Error::NotInTeam),
        Some(team) => team
            .member_named(name)
            .map(|m| m.id.clone())
            .ok_or(Error::NotMember),
    };
    found
        .map_err(|error| fail(player, error, &[("player", raw(name))]))
        .ok()
}

pub fn kick(server: &Server, player: &Player, target: &str) -> bool {
    let me = pid(player);
    let target_name = name_of(player, target);
    match change(|store| store.kick(&me, target)) {
        Ok((team, member)) => {
            let values = with(
                team_values(&team),
                vec![("player", v(&member.name)), ("actor", v(player.get_name()))],
            );
            notify(server, &team, &msg("member_kicked"), &values, None);
            if let Some(kicked) = online(server, target) {
                deny(&kicked, &msg("kicked"), &team_values(&team));
            }
            session().chat.remove(target);
            nametags::forget_player(server, team.id, &member.name);
            true
        }
        Err(error) => {
            fail(player, error, &[("player", v(&target_name))]);
            false
        }
    }
}

/// Makes a member an officer, or an officer a member when `up` is false.
pub fn promote(server: &Server, player: &Player, target: &str, up: bool) -> bool {
    let me = pid(player);
    let target_name = name_of(player, target);
    let result = change(|store| {
        if up {
            store.promote(&me, target)
        } else {
            store.demote(&me, target)
        }
    });
    match result {
        Ok((team, member)) => {
            let config = cfg();
            let values = with(
                team_values(&team),
                vec![
                    ("player", v(&member.name)),
                    ("role", v(config.role(member.role))),
                ],
            );
            notify(server, &team, &msg("role_changed"), &values, None);
            if let Some(target) = online(server, target) {
                sound(&target, |s| &s.success);
            }
            true
        }
        Err(error) => {
            fail(player, error, &[("player", v(&target_name))]);
            false
        }
    }
}

pub fn transfer(server: &Server, player: &Player, target: &str) -> bool {
    let me = pid(player);
    let target_name = name_of(player, target);
    match change(|store| store.transfer(&me, target)) {
        Ok((team, member)) => {
            let values = with(team_values(&team), vec![("player", v(&member.name))]);
            notify(server, &team, &msg("transferred"), &values, None);
            true
        }
        Err(error) => {
            fail(player, error, &[("player", v(&target_name))]);
            false
        }
    }
}

/// Sets the team home where the player stands, or removes it when `set` is false.
pub fn set_home(server: &Server, player: &Player, set: bool) -> bool {
    let me = pid(player);
    let home = set.then(|| {
        let (x, y, z) = player.get_position();
        Home {
            world: player.get_world().get_id(),
            x,
            y,
            z,
            yaw: player.get_yaw(),
            pitch: player.get_pitch(),
        }
    });
    let had_home = my_team(player).is_some_and(|t| t.home.is_some());
    if !set && !had_home {
        deny(player, &msg("no_home"), &[]);
        return false;
    }
    match change(|store| store.set_home(&me, home)) {
        Ok(team) => {
            let message = msg(if set { "home_set" } else { "home_deleted" });
            let values = with(team_values(&team), vec![("actor", v(player.get_name()))]);
            notify(server, &team, &message, &values, None);
            sound(player, |s| &s.success);
            true
        }
        Err(error) => {
            fail(player, error, &[]);
            false
        }
    }
}

struct Trip {
    player: Uuid,
    pid: PlayerId,
    seconds_left: u32,
    start: (f64, f64, f64),
}

pub async fn home(player: &Player) {
    let me = pid(player);
    match my_team(player).map(|t| t.home.is_some()) {
        None => return fail(player, Error::NotInTeam, &[]),
        Some(false) => return deny(player, &msg("no_home"), &[]),
        Some(true) => {}
    }
    let seconds = if player.has_permission("pteams:bypass.warmup".into()).await {
        0
    } else {
        cfg().teams.home_warmup_seconds
    };
    if !session().warmups.insert(me.clone()) {
        return deny(player, &msg("home_pending"), &[]);
    }
    let trip = Trip {
        player: player.get_id(),
        pid: me,
        seconds_left: seconds,
        start: player.get_position(),
    };
    schedule_delayed_task(1, move |server| step(server, trip));
}

/// One second of the countdown. Boxed because it schedules itself.
fn step(server: Server, mut trip: Trip) -> Pin<Box<dyn Future<Output = ()>>> {
    Box::pin(async move {
        let Some(player) = server.get_player_by_uuid(trip.player) else {
            session().warmups.remove(&trip.pid);
            return;
        };
        if cfg().teams.cancel_home_on_move && moved(trip.start, player.get_position()) {
            session().warmups.remove(&trip.pid);
            return deny(&player, &msg("home_moved"), &[]);
        }
        if trip.seconds_left > 0 {
            let seconds = [("seconds", v(trip.seconds_left))];
            player.send_system_message(text(&msg("home_warmup"), &seconds), true);
            sound(&player, |s| &s.countdown);
            trip.seconds_left -= 1;
            schedule_delayed_task(20, move |server| step(server, trip));
            return;
        }
        session().warmups.remove(&trip.pid);
        arrive(&server, &player).await;
    })
}

fn moved(from: (f64, f64, f64), to: (f64, f64, f64)) -> bool {
    let (dx, dy, dz) = (from.0 - to.0, from.1 - to.1, from.2 - to.2);
    dx * dx + dy * dy + dz * dz > 0.5 * 0.5
}

async fn arrive(server: &Server, player: &Player) {
    // Read again: the home may have moved or gone during the countdown.
    let Some(team) = my_team(player) else {
        return fail(player, Error::NotInTeam, &[]);
    };
    let Some(home) = team.home else {
        return deny(player, &msg("no_home"), &[]);
    };
    let Some(world) = server.get_world_by_name(&home.world) else {
        return deny(player, &msg("home_world_missing"), &[]);
    };
    let target = (home.x, home.y, home.z);
    let (yaw, pitch) = (Some(home.yaw), Some(home.pitch));
    if player.get_world().get_id() == world.get_id() {
        player.teleport(target, yaw, pitch, world).await;
    } else {
        player.teleport_world(world, target, yaw, pitch).await;
    }
    tell(player, &msg("home_teleported"), &[]);
    sound(player, |s| &s.teleport);
}

pub fn toggle_chat(player: &Player) {
    let me = pid(player);
    if my_team(player).is_none() {
        return fail(player, Error::NotInTeam, &[]);
    }
    let on = {
        let mut session = session();
        if session.chat.remove(&me) {
            false
        } else {
            session.chat.insert(me);
            true
        }
    };
    tell(player, &msg(if on { "chat_on" } else { "chat_off" }), &[]);
    sound(player, |s| &s.success);
}

pub fn team_chat(server: &Server, player: &Player, message: &str) {
    let me = pid(player);
    let Some(team) = my_team(player) else {
        return fail(player, Error::NotInTeam, &[]);
    };
    let config = cfg();
    let role = team.role(&me).unwrap_or(Role::Member);
    let name = player.get_name();
    let values = with(
        team_values(&team),
        vec![
            ("player", v(&name)),
            ("role_icon", v(config.role_icon(role))),
            ("message", raw(message)),
        ],
    );
    let line = render(&config.chat.format, &config.accent, &values);
    for member in &team.members {
        if let Some(player) = online(server, &member.id) {
            player.send_system_message(component(&line), false);
        }
    }
    let spies: Vec<PlayerId> = session().spies.iter().cloned().collect();
    let spy_line = render(&config.chat.spy_format, &config.accent, &values);
    for spy in spies.iter().filter(|spy| team.member(spy).is_none()) {
        if let Some(player) = online(server, spy) {
            player.send_system_message(component(&spy_line), false);
        }
    }
    tracing::info!("[team {}] {name}: {message}", team.name);
}

pub fn toggle_friendly_fire(server: &Server, player: &Player) -> bool {
    let me = pid(player);
    match change(|store| store.toggle_friendly_fire(&me)) {
        Ok(team) => {
            let key = if team.friendly_fire {
                "friendly_fire_on"
            } else {
                "friendly_fire_off"
            };
            let values = with(team_values(&team), vec![("actor", v(player.get_name()))]);
            notify(server, &team, &msg(key), &values, None);
            sound(player, |s| &s.success);
            nametags::sync(server, &team);
            true
        }
        Err(error) => {
            fail(player, error, &[]);
            false
        }
    }
}

pub fn set_color(server: &Server, player: &Player, name: &str) -> bool {
    let Some(color) = colors::find(name) else {
        let names: Vec<_> = colors::COLORS.iter().map(|c| c.name).collect();
        deny(player, &msg("unknown_color"), &[("colors", raw(&names.join(", ")))]);
        return false;
    };
    let me = pid(player);
    match change(|store| store.set_color(&me, color.name)) {
        Ok(team) => {
            notify(server, &team, &msg("color_changed"), &team_values(&team), None);
            sound(player, |s| &s.success);
            nametags::sync(server, &team);
            true
        }
        Err(error) => {
            fail(player, error, &[]);
            false
        }
    }
}

pub fn rename(server: &Server, player: &Player, name: &str) {
    let me = pid(player);
    let rules = cfg().rules();
    match change(|store| store.rename(&me, name, &rules)) {
        Ok(team) => {
            notify(server, &team, &msg("renamed"), &team_values(&team), None);
            sound(player, |s| &s.success);
            nametags::sync(server, &team);
        }
        Err(error) => fail(player, error, &[("team", raw(name))]),
    }
}

fn prefixed(message: &str, values: Values) -> TextComponent {
    text(&format!("{}&r{message}", msg("prefix")), values)
}

/// About a team: the one named, or the asker's own.
pub fn info(server: &Server, me: Option<&str>, name: Option<String>) -> TextComponent {
    let team = {
        let store = crate::store();
        match &name {
            Some(name) => store.named(name).cloned(),
            None => me.and_then(|me| store.team_of(me).cloned()),
        }
    };
    let Some(team) = team else {
        return match name {
            Some(name) => prefixed(&msg("team_not_found"), &[("team", raw(&name))]),
            None => prefixed(&msg("not_in_team"), &[]),
        };
    };
    let config = cfg();
    let members = team.sorted_members();
    let is_online = |id: &str| online(server, id).is_some();
    let roster: Vec<String> = members
        .iter()
        .map(|m| {
            let color = if is_online(&m.id) { "&a" } else { "&7" };
            format!("{}{color}{}", config.role_icon(m.role), m.name)
        })
        .collect();
    let values = with(
        team_values(&team),
        vec![
            ("leader", v(team.leader().map_or("?", |m| &m.name))),
            ("count", v(team.members.len())),
            ("max", v(config.teams.max_members)),
            (
                "online",
                v(members.iter().filter(|m| is_online(&m.id)).count()),
            ),
            (
                "friendly_fire",
                v(msg(if team.friendly_fire { "state_on" } else { "state_off" })),
            ),
            (
                "home",
                v(msg(if team.home.is_some() { "home_yes" } else { "home_no" })),
            ),
            ("created", v(date(team.created))),
            ("roster", v(roster.join("&8, "))),
        ],
    );
    text(&msg("info"), &values)
}

/// Every team, the biggest first.
pub fn list() -> TextComponent {
    let mut teams: Vec<Team> = crate::store().teams.values().cloned().collect();
    if teams.is_empty() {
        return prefixed(&msg("list_empty"), &[]);
    }
    teams.sort_by(|a, b| b.members.len().cmp(&a.members.len()).then(a.name.cmp(&b.name)));
    let accent = cfg().accent.clone();
    let header = format!("{}&r{}", msg("prefix"), msg("list_header"));
    let mut parts = vec![render(&header, &accent, &[("count", v(teams.len()))])];
    let entry = msg("list_entry");
    for team in &teams {
        let values = with(
            team_values(team),
            vec![
                ("count", v(team.members.len())),
                ("leader", v(team.leader().map_or("?", |m| &m.name))),
            ],
        );
        parts.push(Nbt::Compound(vec![("text", "\n".into())]));
        parts.push(render(&entry, &accent, &values));
    }
    component(&Nbt::Compound(vec![
        ("text", "".into()),
        ("extra", Nbt::List(parts)),
    ]))
}

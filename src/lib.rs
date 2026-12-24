//! Teams for Pumpkin: `/pteams` opens a chest menu with the team's members, home, chat and settings.

mod actions;
mod colors;
mod config;
mod format;
mod gui;
mod nametags;
mod nbt;
mod store;

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use pumpkin_plugin_api::{
    Context, EventPriority, Player, Plugin, PluginMetadata, Result, Server,
    command::{
        Arg, ArgumentType, Command, CommandError, CommandNode, CommandSender, CommandSuggestion,
        CommandSuggestions, ConsumedArgs, StringType, SuggestionRequest,
    },
    commands::{CommandHandler, CommandSuggestionHandler},
    events::{
        EntityDamageByEntityEvent, EventHandler, EventRef, InventoryClickEvent, PlayerChatEvent,
        PlayerJoinEvent,
    },
    host::sounds::SoundCategory,
    permission::{Permission, PermissionDefault, PermissionLevel},
    permissions::FS_WRITE_DATA,
    register_plugin,
    scheduler::schedule_delayed_task,
    text::TextComponent,
    uuid::Uuid,
};

use config::{Config, Sound, Sounds};
use format::{Value, Values, render};
use nbt::Nbt;
use store::{PlayerId, Store};

static CONFIG: LazyLock<Mutex<Arc<Config>>> = LazyLock::new(|| {
    Mutex::new(Arc::new(
        Config::parse("").expect("the shipped config is valid"),
    ))
});
static STORE: LazyLock<Mutex<Store>> = LazyLock::new(|| Mutex::new(Store::default()));
static SESSION: LazyLock<Mutex<Session>> = LazyLock::new(|| Mutex::new(Session::default()));

/// What is not saved: it starts over with the server.
#[derive(Default)]
pub struct Session {
    /// Open invites by the invited player.
    pub invites: HashMap<PlayerId, Vec<Invite>>,
    /// Players whose chat goes to their team.
    pub chat: HashSet<PlayerId>,
    /// Admins who read every team's chat.
    pub spies: HashSet<PlayerId>,
    /// Players on their way to the team home.
    pub warmups: HashSet<PlayerId>,
}

pub struct Invite {
    pub team: u32,
    pub inviter: String,
    pub at: Instant,
}

impl Session {
    /// The player's invites that have not run out, newest first.
    pub fn invites_for(&mut self, player: &str, expiry: u64) -> &mut Vec<Invite> {
        // Asking creates an entry, so drop the empty ones from earlier questions.
        self.invites
            .retain(|id, list| id == player || !list.is_empty());
        let list = self.invites.entry(player.into()).or_default();
        list.retain(|invite| invite.at.elapsed().as_secs() < expiry);
        list
    }
}

/// The config can be read while the store is locked, but never the other way round.
pub fn cfg() -> Arc<Config> {
    Arc::clone(&CONFIG.lock().unwrap_or_else(PoisonError::into_inner))
}

/// Never hold this across an `.await`: callbacks overlap, and the second lock would deadlock.
pub fn store() -> MutexGuard<'static, Store> {
    STORE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Never hold this across an `.await`, nor while locking the store.
pub fn session() -> MutexGuard<'static, Session> {
    SESSION.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn pid(player: &Player) -> PlayerId {
    pid_of(player.get_id())
}

pub fn pid_of(id: Uuid) -> PlayerId {
    format!("{:016x}{:016x}", id.high, id.low)
}

pub fn uuid_of(pid: &str) -> Option<Uuid> {
    if pid.len() != 32 {
        return None;
    }
    Some(Uuid {
        high: u64::from_str_radix(pid.get(..16)?, 16).ok()?,
        low: u64::from_str_radix(pid.get(16..)?, 16).ok()?,
    })
}

pub fn online(server: &Server, pid: &str) -> Option<Player> {
    server.get_player_by_uuid(uuid_of(pid)?)
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Unix seconds as `2026-12-24`
pub fn date(unix: u64) -> String {
    // Howard Hinnant's days-to-civil
    let z = (unix / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// A value that is formatted along with the text around it.
pub fn v(text: impl ToString) -> Value {
    Value::Text(text.to_string())
}

/// A value shown exactly as typed, for text players write.
pub fn raw(text: &str) -> Value {
    Value::Part(vec![("text", text.into())])
}

/// A message from `[messages]`.
pub fn msg(key: &str) -> String {
    cfg().msg(key).to_string()
}

pub fn component(nbt: &Nbt) -> TextComponent {
    let json = nbt.to_json().to_string();
    TextComponent::from_json(&json).unwrap_or_else(|error| {
        tracing::warn!("could not build text {json}: {error}");
        TextComponent::text("")
    })
}

pub fn text(message: &str, values: Values) -> TextComponent {
    component(&render(message, &cfg().accent, values))
}

/// Sends a message with the prefix, unless the config has it turned off.
pub fn tell(player: &Player, message: &str, values: Values) {
    if !message.is_empty() {
        let prefix = msg("prefix");
        player.send_system_message(text(&format!("{prefix}&r{message}"), values), false);
    }
}

/// A refusal: the message and the error sound.
pub fn deny(player: &Player, message: &str, values: Values) {
    tell(player, message, values);
    sound(player, |s| &s.error);
}

pub fn sound(player: &Player, pick: fn(&Sounds) -> &Sound) {
    let config = cfg();
    let sound = pick(&config.sounds);
    if !sound.name.is_empty() {
        player.play_custom_sound(
            &sound.name,
            SoundCategory::Players,
            sound.volume,
            sound.pitch,
        );
    }
}

struct Teams;

impl Plugin for Teams {
    fn new() -> Self {
        Self
    }

    fn metadata(&self) -> PluginMetadata {
        PluginMetadata {
            name: env!("CARGO_PKG_NAME").into(),
            version: env!("CARGO_PKG_VERSION").into(),
            authors: Vec::new(),
            description: env!("CARGO_PKG_DESCRIPTION").into(),
            dependencies: Vec::new(),
            permissions: vec![FS_WRITE_DATA.into()],
        }
    }

    async fn on_load(&self, context: Context) -> Result<()> {
        match Config::load() {
            Ok(config) => *CONFIG.lock().unwrap_or_else(PoisonError::into_inner) = Arc::new(config),
            Err(error) => tracing::error!("{error}. Using the default settings"),
        }
        *store() = store::load();
        let unknown = gui::unknown_items().await;
        if !unknown.is_empty() {
            tracing::warn!("config.toml has unknown items: {}", unknown.join(", "));
        }

        let op = PermissionDefault::Op;
        for (node, description, default) in [
            ("pteams:use", "Use /pteams and /ptc", PermissionDefault::Allow),
            ("pteams:create", "Start a team", PermissionDefault::Allow),
            ("pteams:admin", "Use /pteamsadmin", op(PermissionLevel::Three)),
            (
                "pteams:bypass.warmup",
                "Teleport to the team home without waiting",
                op(PermissionLevel::Two),
            ),
        ] {
            context.register_permission(&Permission {
                node: node.into(),
                description: description.into(),
                default,
                children: Vec::new(),
            })?;
        }

        let word = |name: &str| {
            CommandNode::argument(name, &ArgumentType::String(StringType::SingleWord))
        };
        let message = || {
            CommandNode::argument("message", &ArgumentType::String(StringType::Greedy))
                .execute(Cmd::Chat)
        };
        // Quotable, because Bedrock names can have spaces: /pteams kick "Some Name"
        let on_player = |literal: &str, cmd: Cmd, suggest: Suggest| {
            let player = CommandNode::argument("player", &ArgumentType::String(StringType::Quotable));
            CommandNode::literal(literal).then(player.suggest(suggest).execute(cmd))
        };
        let friendly_fire = |literal: &str| CommandNode::literal(literal).execute(Cmd::FriendlyFire);

        let teams = Command::new(&["pteams".into()], "Open the team menu")
            .execute(Cmd::Menu)
            .then(CommandNode::literal("create").then(word("name").execute(Cmd::Create)))
            .then(on_player("invite", Cmd::Invite, Suggest::Online))
            .then(
                CommandNode::literal("accept")
                    .execute(Cmd::Accept)
                    .then(word("team").suggest(Suggest::Invites).execute(Cmd::Accept)),
            )
            .then(
                CommandNode::literal("deny")
                    .execute(Cmd::Deny)
                    .then(word("team").suggest(Suggest::Invites).execute(Cmd::Deny)),
            )
            .then(CommandNode::literal("leave").execute(Cmd::Leave))
            .then(CommandNode::literal("disband").execute(Cmd::Disband))
            .then(on_player("kick", Cmd::Kick, Suggest::Members))
            .then(on_player("promote", Cmd::Promote, Suggest::Members))
            .then(on_player("demote", Cmd::Demote, Suggest::Members))
            .then(on_player("transfer", Cmd::Transfer, Suggest::Members))
            .then(CommandNode::literal("home").execute(Cmd::Home))
            .then(CommandNode::literal("sethome").execute(Cmd::SetHome))
            .then(CommandNode::literal("delhome").execute(Cmd::DelHome))
            .then(CommandNode::literal("chat").execute(Cmd::Chat).then(message()))
            .then(friendly_fire("friendlyfire"))
            .then(friendly_fire("ff"))
            .then(friendly_fire("pvp"))
            .then(
                CommandNode::literal("color")
                    .execute(Cmd::Colors)
                    .then(word("color").suggest(Suggest::Colors).execute(Cmd::Color)),
            )
            .then(CommandNode::literal("rename").then(word("name").execute(Cmd::Rename)))
            .then(
                CommandNode::literal("info")
                    .execute(Cmd::Info)
                    .then(word("team").suggest(Suggest::Teams).execute(Cmd::Info)),
            )
            .then(CommandNode::literal("list").execute(Cmd::List))
            .then(CommandNode::literal("help").execute(Cmd::Help));
        context.register_command(teams, "pteams:use".into()).await;

        let chat = Command::new(&["ptc".into()], "Talk to your team, or toggle team chat")
            .execute(Cmd::Chat)
            .then(message());
        context.register_command(chat, "pteams:use".into()).await;

        let admin = Command::new(&["pteamsadmin".into()], "Manage teams")
            .execute(Admin::Help)
            .then(CommandNode::literal("reload").execute(Admin::Reload))
            .then(CommandNode::literal("spy").execute(Admin::Spy))
            .then(
                CommandNode::literal("disband")
                    .then(word("team").suggest(Suggest::Teams).execute(Admin::Disband)),
            );
        context.register_command(admin, "pteams:admin".into()).await;

        // Blocking, so the handlers can cancel. Pumpkin ignores the priority and runs blocking
        // handlers in the order plugins loaded, so a chat plugin that loaded first sees team
        // messages before this one does. The chat handler warns about that.
        context.register_event_handler::<PlayerChatEvent, _>(Events, EventPriority::Highest, true);
        context.register_event_handler::<EntityDamageByEntityEvent, _>(
            Events,
            EventPriority::Normal,
            true,
        );
        context.register_event_handler::<PlayerJoinEvent, _>(Events, EventPriority::Normal, false);
        // The chest window refuses to give up its items by itself, so nothing needs cancelling.
        context.register_event_handler::<InventoryClickEvent, _>(
            Events,
            EventPriority::Normal,
            false,
        );

        // The worlds may not be there yet while plugins load.
        schedule_delayed_task(1, |server| async move {
            nametags::sync_all(&server);
        });
        Ok(())
    }

    async fn on_unload(&self, _context: Context) -> Result<()> {
        store::save(&store());
        Ok(())
    }
}

register_plugin!(Teams);

fn needs_player(sender: &CommandSender) -> Result<Player, CommandError> {
    sender.as_player().ok_or_else(|| {
        CommandError::CommandFailed(text(&msg("players_only"), &[]))
    })
}

/// A typed argument, or None when the command was used without it.
fn arg(args: &ConsumedArgs, name: &str) -> Option<String> {
    match args.get_value(name) {
        Arg::Simple(value) | Arg::Msg(value) if !value.is_empty() => Some(value),
        _ => None,
    }
}

#[derive(Clone, Copy)]
enum Cmd {
    Menu,
    Create,
    Invite,
    Accept,
    Deny,
    Leave,
    Disband,
    Kick,
    Promote,
    Demote,
    Transfer,
    Home,
    SetHome,
    DelHome,
    Chat,
    FriendlyFire,
    Colors,
    Color,
    Rename,
    Info,
    List,
    Help,
}

impl CommandHandler for Cmd {
    async fn handle(
        &self,
        sender: CommandSender,
        server: Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        // These work from the console too.
        match self {
            Self::Info => {
                let me = sender.as_player().map(|p| pid(&p));
                sender.send_message(actions::info(&server, me.as_deref(), arg(&args, "team")));
                return Ok(1);
            }
            Self::List => {
                sender.send_message(actions::list());
                return Ok(1);
            }
            Self::Help => {
                sender.send_message(text(&msg("help"), &[]));
                return Ok(1);
            }
            _ => {}
        }
        let player = needs_player(&sender)?;
        let player = &player;
        let server = &server;
        let target = || arg(&args, "player").unwrap_or_default();
        match self {
            Self::Menu => gui::open_main(server, player).await,
            Self::Create => {
                if player.has_permission("pteams:create".into()).await {
                    actions::create(server, player, &arg(&args, "name").unwrap_or_default());
                } else {
                    return Err(CommandError::PermissionDenied);
                }
            }
            Self::Invite => {
                actions::invite_named(server, player, &target());
            }
            Self::Accept => {
                actions::accept(server, player, arg(&args, "team").as_deref());
            }
            Self::Deny => actions::deny_invite(server, player, arg(&args, "team").as_deref()),
            Self::Leave => {
                actions::leave(server, player);
            }
            Self::Disband => {
                actions::disband(server, player);
            }
            Self::Kick | Self::Promote | Self::Demote | Self::Transfer => {
                let name = target();
                let Some(member) = actions::member_named(player, &name) else {
                    return Ok(0);
                };
                match self {
                    Self::Kick => actions::kick(server, player, &member),
                    Self::Promote => actions::promote(server, player, &member, true),
                    Self::Demote => actions::promote(server, player, &member, false),
                    _ => actions::transfer(server, player, &member),
                };
            }
            Self::Home => actions::home(player).await,
            Self::SetHome => {
                actions::set_home(server, player, true);
            }
            Self::DelHome => {
                actions::set_home(server, player, false);
            }
            Self::Chat => match arg(&args, "message") {
                Some(message) => actions::team_chat(server, player, &message),
                None => actions::toggle_chat(player),
            },
            Self::FriendlyFire => {
                actions::toggle_friendly_fire(server, player);
            }
            Self::Colors => gui::open_colors(player).await,
            Self::Color => {
                actions::set_color(server, player, &arg(&args, "color").unwrap_or_default());
            }
            Self::Rename => actions::rename(server, player, &arg(&args, "name").unwrap_or_default()),
            Self::Info | Self::List | Self::Help => unreachable!("handled above"),
        }
        Ok(1)
    }
}

enum Admin {
    Help,
    Reload,
    Spy,
    Disband,
}

impl CommandHandler for Admin {
    async fn handle(
        &self,
        sender: CommandSender,
        server: Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        let prefixed = |message: &str, values: Values| {
            text(&format!("{}&r{message}", msg("prefix")), values)
        };
        match self {
            Self::Help => sender.send_message(prefixed(
                "&f/pteamsadmin reload&7, &f/pteamsadmin spy&7, &f/pteamsadmin disband <team>",
                &[],
            )),
            Self::Reload => match Config::load() {
                Ok(config) => {
                    *CONFIG.lock().unwrap_or_else(PoisonError::into_inner) = Arc::new(config);
                    nametags::sync_all(&server);
                    let mut reply = msg("reloaded");
                    let unknown = gui::unknown_items().await;
                    if !unknown.is_empty() {
                        reply += &format!(" &eUnknown items: {}", unknown.join(", "));
                    }
                    sender.send_message(prefixed(&reply, &[]));
                }
                Err(error) => {
                    sender.send_message(prefixed(&msg("reload_failed"), &[("error", raw(&error))]));
                }
            },
            Self::Spy => {
                let player = needs_player(&sender)?;
                let me = pid(&player);
                let on = {
                    let mut session = session();
                    if session.spies.remove(&me) {
                        false
                    } else {
                        session.spies.insert(me);
                        true
                    }
                };
                tell(&player, &msg(if on { "spy_on" } else { "spy_off" }), &[]);
            }
            Self::Disband => {
                let name = arg(&args, "team").unwrap_or_default();
                let team = {
                    let mut store = store();
                    let id = store.named(&name).map(|t| t.id);
                    let team = id.and_then(|id| store.disband(id));
                    if team.is_some() {
                        store::save(&store);
                    }
                    team
                };
                let Some(team) = team else {
                    sender.send_message(prefixed(&msg("team_not_found"), &[("team", raw(&name))]));
                    return Ok(0);
                };
                actions::disbanded(&server, &team, &sender.get_name());
                let color = colors::of(&team.color).amp();
                sender.send_message(prefixed(
                    &msg("admin_disbanded"),
                    &[("team", v(&team.name)), ("color", v(color))],
                ));
            }
        }
        Ok(1)
    }
}

#[derive(Clone, Copy)]
enum Suggest {
    /// Online players other than the sender
    Online,
    /// The sender's teammates
    Members,
    /// Teams that invited the sender
    Invites,
    Teams,
    Colors,
}

impl CommandSuggestionHandler for Suggest {
    async fn suggest(
        &self,
        sender: CommandSender,
        server: Server,
        request: SuggestionRequest,
    ) -> CommandSuggestions {
        let me = sender.as_player().map(|p| pid(&p)).unwrap_or_default();
        let names: Vec<String> = match self {
            // Only players who can be invited
            Self::Online => {
                let players: Vec<(PlayerId, String)> = server
                    .get_all_players()
                    .iter()
                    .map(|p| (pid(p), p.get_name()))
                    .collect();
                let store = store();
                players
                    .into_iter()
                    .filter(|(id, _)| *id != me && store.team_of(id).is_none())
                    .map(|(_, name)| name)
                    .collect()
            }
            Self::Members => store().team_of(&me).map_or_else(Vec::new, |team| {
                team.members
                    .iter()
                    .filter(|m| m.id != me)
                    .map(|m| m.name.clone())
                    .collect()
            }),
            Self::Invites => {
                let expiry = cfg().teams.invite_expiry_seconds;
                let ids: Vec<u32> = session()
                    .invites_for(&me, expiry)
                    .iter()
                    .map(|i| i.team)
                    .collect();
                let store = store();
                ids.iter()
                    .filter_map(|id| Some(store.teams.get(id)?.name.clone()))
                    .collect()
            }
            Self::Teams => store().teams.values().map(|t| t.name.clone()).collect(),
            Self::Colors => colors::COLORS.iter().map(|c| c.name.to_string()).collect(),
        };
        let typed = request.remaining.trim_start_matches('"').to_lowercase();
        let values = names
            .into_iter()
            .filter(|name| name.to_lowercase().starts_with(&typed))
            .map(|name| CommandSuggestion {
                // A name with a space only fits a quotable argument in quotes.
                value: if name.contains(' ') {
                    format!("\"{name}\"")
                } else {
                    name
                },
                tooltip: None,
            })
            .collect();
        CommandSuggestions {
            start: request.start,
            length: request.remaining.len() as u32,
            values,
        }
    }
}

struct Events;

impl EventHandler<PlayerChatEvent> for Events {
    async fn handle(&self, server: Server, event: EventRef<'_, PlayerChatEvent>) {
        let Ok(mut data) = event.get() else { return };
        let me = pid(&data.player);
        if !session().chat.contains(&me) {
            return;
        }
        if data.cancelled {
            // Another chat plugin ran first and has most likely sent the message to everyone.
            static WARNED: std::sync::Once = std::sync::Once::new();
            WARNED.call_once(|| {
                tracing::warn!(
                    "Another plugin handled chat before pteams, so messages sent with team chat \
                     turned on may have gone public. /ptc <message> always stays in the team."
                );
            });
            return;
        }
        if store().team_of(&me).is_none() {
            // Their team is gone, so their chat is public again.
            session().chat.remove(&me);
            return;
        }
        actions::team_chat(&server, &data.player, &data.message);
        data.cancelled = true;
        if let Err(error) = event.set(data) {
            tracing::warn!("could not keep a team message out of public chat: {error}");
        }
    }
}

impl EventHandler<EntityDamageByEntityEvent> for Events {
    async fn handle(&self, server: Server, event: EventRef<'_, EntityDamageByEntityEvent>) {
        let Ok(mut data) = event.get() else { return };
        // This runs for every hit on any mob, so skip the player lookups when nothing is protected.
        if data.cancelled || store().teams.values().all(|t| t.friendly_fire) {
            return;
        }
        // Entity ids are unique across worlds.
        let players = server.get_all_players();
        let by_entity =
            |id: i32| players.iter().find(|p| p.as_entity().get_id() as i32 == id).map(pid);
        let Some(victim) = by_entity(data.entity_id) else {
            return;
        };
        // An arrow's shooter, or the player who hit
        let attacker = match data.shooter_uuid {
            Some(shooter) => pid_of(shooter),
            None => match by_entity(data.damager_id) {
                Some(attacker) => attacker,
                None => return,
            },
        };
        if attacker == victim {
            return;
        }
        let protected = store()
            .team_of(&victim)
            .is_some_and(|team| !team.friendly_fire && team.member(&attacker).is_some());
        if protected {
            data.cancelled = true;
            if let Err(error) = event.set(data) {
                tracing::warn!("could not stop friendly fire: {error}");
            }
        }
    }
}

impl EventHandler<PlayerJoinEvent> for Events {
    async fn handle(&self, server: Server, event: EventRef<'_, PlayerJoinEvent>) {
        let Ok(data) = event.get() else { return };
        let name = data.player.get_name();
        let changed = {
            let mut store = store();
            let changed = store.rename_player(&pid(&data.player), &name);
            if let Some((id, _)) = &changed {
                store::save(&store);
                store.teams.get(id).cloned().map(|team| (team, changed))
            } else {
                None
            }
        };
        if let Some((team, Some((_, old)))) = changed {
            nametags::forget_player(&server, team.id, &old);
            nametags::sync(&server, &team);
        }
    }
}

impl EventHandler<InventoryClickEvent> for Events {
    async fn handle(&self, server: Server, event: EventRef<'_, InventoryClickEvent>) {
        let Ok(event) = event.get() else { return };
        let Some(id) = gui::clicked(&event).await else {
            return;
        };
        if let Some(click) = gui::Click::parse(&id)
            && event.player.has_permission("pteams:use".into()).await
        {
            gui::act(&server, &event.player, click, event.click_type).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(date(1_798_070_400), "2026-12-24");
        assert_eq!(date(951_782_400), "2000-02-29");
    }

    #[test]
    fn invites_expire_and_leave_nothing_behind() {
        let mut session = Session::default();
        let invite = |team, age| Invite {
            team,
            inviter: "Alice".into(),
            at: Instant::now() - std::time::Duration::from_secs(age),
        };
        session
            .invites
            .insert("bob".into(), vec![invite(1, 0), invite(2, 600)]);
        let teams: Vec<u32> = session.invites_for("bob", 300).iter().map(|i| i.team).collect();
        assert_eq!(teams, [1]);
        // Asking about players with no invites must not pile up empty entries.
        for n in 0..50 {
            session.invites_for(&format!("p{n}"), 300);
        }
        assert!(session.invites.len() <= 2);
    }

    #[test]
    fn ids_round_trip() {
        let id = Uuid {
            high: 0x0123_4567_89ab_cdef,
            low: 7,
        };
        let text = pid_of(id);
        assert_eq!(text, "0123456789abcdef0000000000000007");
        let back = uuid_of(&text).unwrap();
        assert_eq!((back.high, back.low), (id.high, id.low));
        assert!(uuid_of("nope").is_none());
    }
}

//! The chest menus. Every item carries the id of its click, so no open windows need to be tracked.
//! Players could only fake that data in creative mode, and every click is checked like a command.

use std::collections::{BTreeSet, HashSet};

use pumpkin_plugin_api::{
    ItemStack, PersistentDataHolder, Player, Screen, Server, common::ClickType,
    data_components::DataComponent, events::InventoryClickEvent, gui::Gui,
};

use crate::{
    actions::{self, team_values},
    cfg, colors,
    config::Config,
    date,
    format::{Value, Values, render},
    nbt::Nbt,
    online, pid, session, sound,
    store::{Action, PlayerId, Role, Team},
    uuid_of, v,
};

const ROW: usize = 9;
/// Seven columns in rows 1 to 3, which leaves a frame around them.
const GRID: [usize; 21] = [
    10, 11, 12, 13, 14, 15, 16, 19, 20, 21, 22, 23, 24, 25, 28, 29, 30, 31, 32, 33, 34,
];
/// Stands in for items that do not exist.
const UNKNOWN: &str = "paper";
const NAMESPACE: &str = "pteams";

/// What a click on a menu item asks for.
#[derive(Debug, PartialEq)]
pub enum Click {
    Main,
    Close,
    Home,
    FriendlyFire,
    Chat,
    Invites(usize),
    Invite(PlayerId),
    Colors,
    Color(String),
    Member(PlayerId),
    Promote(PlayerId),
    Demote(PlayerId),
    /// Asks before doing it.
    Ask(Risky),
    /// Confirmed
    Do(Risky),
    /// An invite: left-click joins, right-click declines.
    Answer(u32),
}

#[derive(Debug, PartialEq, Clone)]
pub enum Risky {
    Kick(PlayerId),
    Transfer(PlayerId),
    Leave,
    Disband,
}

impl Risky {
    fn id(&self) -> String {
        match self {
            Self::Kick(id) => format!("kick/{id}"),
            Self::Transfer(id) => format!("transfer/{id}"),
            Self::Leave => "leave".into(),
            Self::Disband => "disband".into(),
        }
    }
}

impl Click {
    pub fn parse(id: &str) -> Option<Self> {
        let parts: Vec<&str> = id.split('/').collect();
        let risky = |parts: &[&str]| match parts {
            ["kick", id] => Some(Risky::Kick((*id).into())),
            ["transfer", id] => Some(Risky::Transfer((*id).into())),
            ["leave"] => Some(Risky::Leave),
            ["disband"] => Some(Risky::Disband),
            _ => None,
        };
        Some(match parts.as_slice() {
            ["main"] => Self::Main,
            ["close"] => Self::Close,
            ["home"] => Self::Home,
            ["friendly_fire"] => Self::FriendlyFire,
            ["chat"] => Self::Chat,
            ["invites", page] => Self::Invites(page.parse().ok()?),
            ["invite", id] => Self::Invite((*id).into()),
            ["colors"] => Self::Colors,
            ["color", name] => Self::Color((*name).into()),
            ["member", id] => Self::Member((*id).into()),
            ["promote", id] => Self::Promote((*id).into()),
            ["demote", id] => Self::Demote((*id).into()),
            ["ask", rest @ ..] => Self::Ask(risky(rest)?),
            ["do", rest @ ..] => Self::Do(risky(rest)?),
            ["answer", team] => Self::Answer(team.parse().ok()?),
            _ => return None,
        })
    }
}

/// The click id of the menu item a player clicked, if it was one of ours.
pub async fn clicked(event: &InventoryClickEvent) -> Option<String> {
    let is_chest = matches!(
        event.window_type,
        Some(Screen::Generic9x3 | Screen::Generic9x4 | Screen::Generic9x5 | Screen::Generic9x6)
    );
    let is_click = matches!(
        event.click_type,
        ClickType::Left | ClickType::Right | ClickType::ShiftLeft | ClickType::ShiftRight
    );
    if !is_chest || !is_click {
        return None;
    }
    event
        .clicked_item
        .as_ref()?
        .get_string(NAMESPACE, "click")
        .await
}

pub async fn act(server: &Server, player: &Player, click: Click, how: ClickType) {
    let right = matches!(how, ClickType::Right | ClickType::ShiftRight);
    match click {
        Click::Main => open_main(server, player).await,
        Click::Close => player.close_inventory().await,
        Click::Home => match how {
            ClickType::Right => {
                actions::set_home(server, player, true);
                open_main(server, player).await;
            }
            ClickType::ShiftRight => {
                actions::set_home(server, player, false);
                open_main(server, player).await;
            }
            _ => {
                player.close_inventory().await;
                actions::home(player).await;
            }
        },
        Click::FriendlyFire => {
            actions::toggle_friendly_fire(server, player);
            open_main(server, player).await;
        }
        Click::Chat => {
            actions::toggle_chat(player);
            open_main(server, player).await;
        }
        Click::Invites(page) => open_invites(server, player, page).await,
        Click::Invite(target) => {
            if let Some(target) = online(server, &target) {
                actions::invite(server, player, &target);
            }
            open_invites(server, player, 0).await;
        }
        Click::Colors => open_colors(player).await,
        Click::Color(name) => {
            actions::set_color(server, player, &name);
            open_main(server, player).await;
        }
        Click::Member(target) => open_member(server, player, &target).await,
        Click::Promote(target) => {
            actions::promote(server, player, &target, true);
            open_member(server, player, &target).await;
        }
        Click::Demote(target) => {
            actions::promote(server, player, &target, false);
            open_member(server, player, &target).await;
        }
        Click::Ask(risky) => open_confirm(player, risky).await,
        Click::Do(risky) => {
            match risky {
                Risky::Kick(target) => {
                    actions::kick(server, player, &target);
                }
                Risky::Transfer(target) => {
                    actions::transfer(server, player, &target);
                }
                Risky::Leave => {
                    actions::leave(server, player);
                }
                Risky::Disband => {
                    actions::disband(server, player);
                }
            }
            open_main(server, player).await;
        }
        Click::Answer(team) => {
            if right {
                actions::deny_id(server, player, team);
            } else {
                actions::accept_id(server, player, team);
            }
            open_main(server, player).await;
        }
    }
}

/// The team menu, or the invites menu for a player without a team.
pub async fn open_main(server: &Server, player: &Player) {
    let me = pid(player);
    // Bedrock clients get no chest menus from plugins, so they get the text version.
    if player.as_java().is_none() {
        player.send_system_message(actions::info(server, Some(&me), None), false);
        player.send_system_message(crate::text(&crate::msg("help"), &[]), false);
        return;
    }
    let team = crate::store().team_of(&me).cloned();
    let page = match team {
        Some(team) => {
            let online: HashSet<PlayerId> = team
                .members
                .iter()
                .filter(|m| online(server, &m.id).is_some())
                .map(|m| m.id.clone())
                .collect();
            let chat = session().chat.contains(&me);
            main_page(&cfg(), &team, &me, &online, chat)
        }
        None => {
            let expiry = cfg().teams.invite_expiry_seconds;
            let invites: Vec<(u32, String)> = session()
                .invites_for(&me, expiry)
                .iter()
                .map(|i| (i.team, i.inviter.clone()))
                .collect();
            let store = crate::store();
            let invites: Vec<(Team, String)> = invites
                .into_iter()
                .filter_map(|(id, by)| Some((store.teams.get(&id)?.clone(), by)))
                .collect();
            drop(store);
            none_page(&cfg(), &invites)
        }
    };
    sound(player, |s| &s.open);
    page.open(player).await;
}

async fn open_member(server: &Server, player: &Player, target: &str) {
    let me = pid(player);
    let team = crate::store().team_of(&me).cloned();
    let Some(team) = team.filter(|t| t.member(target).is_some()) else {
        // They left in the meantime.
        return open_main(server, player).await;
    };
    let is_online = online(server, target).is_some();
    member_page(&cfg(), &team, &me, target, is_online)
        .open(player)
        .await;
}

async fn open_invites(server: &Server, player: &Player, page: usize) {
    let me = pid(player);
    let Some(team) = crate::store().team_of(&me).cloned() else {
        return open_main(server, player).await;
    };
    let players: Vec<(PlayerId, String)> = server
        .get_all_players()
        .iter()
        .map(|p| (pid(p), p.get_name()))
        .collect();
    let expiry = cfg().teams.invite_expiry_seconds;
    let candidates: Vec<(PlayerId, String)> = {
        let store = crate::store();
        let mut session = session();
        players
            .into_iter()
            .filter(|(id, _)| store.team_of(id).is_none())
            .filter(|(id, _)| {
                !session
                    .invites_for(id, expiry)
                    .iter()
                    .any(|i| i.team == team.id)
            })
            .collect()
    };
    invite_page(&cfg(), &candidates, page).open(player).await;
}

pub async fn open_colors(player: &Player) {
    let Some(team) = crate::store().team_of(&pid(player)).cloned() else {
        return actions::fail(player, crate::store::Error::NotInTeam, &[]);
    };
    if player.as_java().is_none() {
        // No menu on Bedrock, so list the colours to type instead.
        let names: Vec<_> = colors::COLORS.iter().map(|c| c.name).collect();
        let values = [("colors", crate::raw(&names.join(", ")))];
        return crate::tell(player, &crate::msg("unknown_color"), &values);
    }
    colors_page(&cfg(), &team.color).open(player).await;
}

async fn open_confirm(player: &Player, risky: Risky) {
    let me = pid(player);
    let Some(team) = crate::store().team_of(&me).cloned() else {
        return player.close_inventory().await;
    };
    confirm_page(&cfg(), &team, &risky).open(player).await;
}

/// Configured items this server does not know.
pub async fn unknown_items() -> Vec<String> {
    let config = cfg();
    let names: BTreeSet<String> = config
        .item_templates()
        .flat_map(|template| {
            // Try one colour for {dye} items, all of them would be a lot of lookups.
            let template = template.clone();
            colors::COLORS[..1]
                .iter()
                .map(move |c| template.replace("{dye}", c.dye))
        })
        .collect();
    let mut unknown = Vec::new();
    for name in names {
        if !exists(&ItemStack::new(&name, 1)).await {
            unknown.push(name);
        }
    }
    unknown
}

async fn exists(stack: &ItemStack) -> bool {
    !stack.get_registry_key().await.ends_with("air")
}

struct Item {
    id: String,
    name: Nbt,
    lore: Vec<Nbt>,
    click: Option<String>,
    /// The id and name of the player whose head this is.
    head: Option<(PlayerId, String)>,
    glint: bool,
}

impl Item {
    fn new(config: &Config, id: String, name: &str, lore: &str, values: Values) -> Self {
        Self {
            id: if id.is_empty() { UNKNOWN.into() } else { id },
            name: line(config, name, values),
            lore: if lore.is_empty() {
                Vec::new()
            } else {
                lore.lines().map(|l| line(config, l, values)).collect()
            },
            click: None,
            head: None,
            glint: false,
        }
    }

    fn click(mut self, click: impl Into<String>) -> Self {
        self.click = Some(click.into());
        self
    }

    fn filler(config: &Config) -> Self {
        // An empty name would show the item's own.
        Self::new(config, config.item("filler", ""), " ", "", &[])
    }

    async fn into_stack(self) -> ItemStack {
        let mut stack = ItemStack::new(&self.id, 1);
        if !exists(&stack).await {
            stack = ItemStack::new(UNKNOWN, 1);
        }
        stack.set_custom_name(Some(crate::component(&self.name))).await;
        if !self.lore.is_empty() {
            stack
                .set_lore(self.lore.iter().map(crate::component).collect())
                .await;
        }
        if let Some((id, name)) = &self.head
            && let Some(profile) = profile(id, name)
        {
            stack.set_component(DataComponent::Profile, profile).await;
        }
        if self.glint {
            stack.set_enchantment_glint_override(Some(true)).await;
        }
        if let Some(click) = self.click {
            stack.set_string(NAMESPACE, "click", &click).await;
        }
        stack
    }
}

/// A head's profile component, in its network form: a name and a UUID, which the client turns into
/// the player's skin.
fn profile(id: &str, name: &str) -> Option<Vec<u8>> {
    let uuid = uuid_of(id)?;
    let name = name.as_bytes();
    if name.is_empty() || name.len() > 16 {
        return None;
    }
    // Not a full profile, then the name and the UUID, each marked as present.
    let mut out = vec![0, 1, name.len() as u8];
    out.extend(name);
    out.push(1);
    out.extend(uuid.high.to_be_bytes());
    out.extend(uuid.low.to_be_bytes());
    // No properties, texture, cape, elytra or model.
    out.extend([0, 0, 0, 0, 0]);
    Some(out)
}

struct Page {
    title: Nbt,
    slots: Vec<Option<Item>>,
}

impl Page {
    /// A page of filler.
    fn new(config: &Config, title: &str, values: Values, rows: usize) -> Self {
        Self {
            title: render(title, &config.accent, values),
            slots: (0..rows * ROW).map(|_| Some(Item::filler(config))).collect(),
        }
    }

    fn set(&mut self, slot: usize, item: Item) {
        self.slots[slot] = Some(item);
    }

    async fn open(self, player: &Player) {
        let screen = match self.slots.len() / ROW {
            3 => Screen::Generic9x3,
            4 => Screen::Generic9x4,
            5 => Screen::Generic9x5,
            _ => Screen::Generic9x6,
        };
        let gui = Gui::new(screen, crate::component(&self.title));
        gui.set_allow_grab_items(false).await;
        gui.set_allow_put_items(false).await;
        for (slot, item) in self.slots.into_iter().enumerate() {
            if let Some(item) = item {
                gui.set_item(slot as u32, item.into_stack().await).await;
            }
        }
        player.open_gui(gui).await;
    }
}

/// A line of item text. Item names are italic and lore is purple unless told otherwise.
fn line(config: &Config, text: &str, values: Values) -> Nbt {
    render(text, &config.accent, values)
        .with("italic", false.into())
        .with("color", "white".into())
}

/// Two texts joined by a line break, for lore with an optional ending.
fn lore(base: &str, extra: Option<&str>) -> String {
    match extra {
        Some(extra) => format!("{base}\n{extra}"),
        None => base.into(),
    }
}

fn may(team: &Team, viewer: &str, action: Action) -> bool {
    team.role(viewer) >= Some(action.needs())
}

/// Whether the viewer can do anything to that member: only to those below them.
fn manages(team: &Team, viewer: &str, target: &str) -> bool {
    let (Some(me), Some(them)) = (team.role(viewer), team.role(target)) else {
        return false;
    };
    viewer != target && me >= Role::Officer && them < me
}

fn state(config: &Config, on: bool) -> Value {
    v(config.msg(if on { "state_on" } else { "state_off" }))
}

fn main_page(
    config: &Config,
    team: &Team,
    viewer: &str,
    online: &HashSet<PlayerId>,
    chat: bool,
) -> Page {
    let dye = colors::of(&team.color).dye;
    let base = team_values(team);
    let values = |extra: Vec<(&'static str, Value)>| {
        let mut all = base.clone();
        all.extend(extra);
        all
    };
    let mut page = Page::new(config, config.ui("title_main"), &base, 6);

    let info = values(vec![
        ("leader", v(team.leader().map_or("?", |m| &m.name))),
        ("count", v(team.members.len())),
        ("max", v(config.teams.max_members)),
        ("online", v(online.len())),
        ("friendly_fire", state(config, team.friendly_fire)),
        ("created", v(date(team.created))),
    ]);
    let mut banner = Item::new(
        config,
        config.item("info", dye),
        config.ui("info_name"),
        config.ui("info_lore"),
        &info,
    );
    banner.glint = true;
    page.set(4, banner);

    let can_invite = may(team, viewer, Action::Invite);
    let members = team.sorted_members();
    // Teams that grew before the limit was lowered still show everyone.
    let shown = config.teams.max_members.max(members.len());
    for (index, &slot) in GRID.iter().enumerate().take(shown) {
        let item = match members.get(index) {
            Some(member) => {
                let is_online = online.contains(&member.id);
                let status = if is_online {
                    "status_online"
                } else {
                    "status_offline"
                };
                let values = values(vec![
                    ("player", v(&member.name)),
                    ("role", v(config.role(member.role))),
                    ("role_icon", v(config.role_icon(member.role))),
                    ("status", v(config.ui(status))),
                    ("joined", v(date(member.joined))),
                ]);
                let manage = manages(team, viewer, &member.id);
                let text = lore(
                    config.ui("member_lore"),
                    manage.then(|| config.ui("member_manage")),
                );
                let mut item = Item::new(
                    config,
                    "player_head".into(),
                    config.ui("member_name"),
                    &text,
                    &values,
                );
                item.head = Some((member.id.clone(), member.name.clone()));
                if manage {
                    item = item.click(format!("member/{}", member.id));
                }
                item
            }
            None => {
                let text = if can_invite {
                    config.ui("empty_slot_lore_invite")
                } else {
                    config.ui("empty_slot_lore")
                };
                let item = Item::new(
                    config,
                    config.item("empty_slot", dye),
                    config.ui("empty_slot_name"),
                    text,
                    &base,
                );
                if can_invite { item.click("invites/0") } else { item }
            }
        };
        page.set(slot, item);
    }

    let bottom = 5 * ROW;
    // Home
    let home_values = match &team.home {
        Some(home) => values(vec![
            ("world", v(&home.world)),
            ("x", v(home.x.floor())),
            ("y", v(home.y.floor())),
            ("z", v(home.z.floor())),
        ]),
        None => base.clone(),
    };
    let home_text = lore(
        config.ui(if team.home.is_some() {
            "home_lore_set"
        } else {
            "home_lore_unset"
        }),
        may(team, viewer, Action::SetHome).then(|| config.ui("home_lore_manage")),
    );
    page.set(
        bottom + 1,
        Item::new(
            config,
            config.item("home", dye),
            config.ui("home_name"),
            &home_text,
            &home_values,
        )
        .click("home"),
    );

    // Friendly fire
    let can_toggle = may(team, viewer, Action::FriendlyFire);
    let ff_values = values(vec![("friendly_fire", state(config, team.friendly_fire))]);
    let ff_item = if team.friendly_fire {
        "friendly_fire_on"
    } else {
        "friendly_fire_off"
    };
    let mut ff = Item::new(
        config,
        config.item(ff_item, dye),
        config.ui("friendly_fire_name"),
        &lore(
            config.ui("friendly_fire_lore"),
            can_toggle.then(|| config.ui("friendly_fire_manage")),
        ),
        &ff_values,
    );
    if can_toggle {
        ff = ff.click("friendly_fire");
    }
    page.set(bottom + 2, ff);

    // Chat
    let chat_values = values(vec![(
        "state",
        v(config.ui(if chat { "chat_state_on" } else { "chat_state_off" })),
    )]);
    let mut chat_item = Item::new(
        config,
        config.item(if chat { "chat_on" } else { "chat_off" }, dye),
        config.ui("chat_name"),
        config.ui("chat_lore"),
        &chat_values,
    )
    .click("chat");
    chat_item.glint = chat;
    page.set(bottom + 3, chat_item);

    page.set(
        bottom + 4,
        Item::new(
            config,
            config.item("close", dye),
            config.ui("close_name"),
            "",
            &base,
        )
        .click("close"),
    );

    if can_invite {
        page.set(
            bottom + 5,
            Item::new(
                config,
                config.item("invite", dye),
                config.ui("invite_name"),
                config.ui("invite_lore"),
                &base,
            )
            .click("invites/0"),
        );
    }
    if may(team, viewer, Action::Color) {
        page.set(
            bottom + 6,
            Item::new(
                config,
                config.item("color", dye),
                config.ui("color_name"),
                config.ui("color_lore"),
                &base,
            )
            .click("colors"),
        );
    }

    // The leader disbands, everyone else leaves.
    let leads = team.role(viewer) == Some(Role::Leader) && team.members.len() > 1;
    let (item, name, text, risky) = if leads {
        ("disband", "disband_name", "disband_lore", Risky::Disband)
    } else {
        ("leave", "leave_name", "leave_lore", Risky::Leave)
    };
    page.set(
        bottom + 7,
        Item::new(
            config,
            config.item(item, dye),
            config.ui(name),
            config.ui(text),
            &base,
        )
        .click(format!("ask/{}", risky.id())),
    );
    page
}

fn none_page(config: &Config, invites: &[(Team, String)]) -> Page {
    let mut page = Page::new(config, config.ui("title_none"), &[], 4);
    page.set(
        4,
        Item::new(
            config,
            config.item("none_info", "white"),
            config.ui("none_info_name"),
            config.ui("none_info_lore"),
            &[],
        ),
    );
    if invites.is_empty() {
        page.set(
            ROW + 4,
            Item::new(
                config,
                config.item("no_invites", "white"),
                config.ui("no_invites_name"),
                config.ui("no_invites_lore"),
                &[],
            ),
        );
    }
    for ((team, by), &slot) in invites.iter().zip(&GRID[..14]) {
        let mut values = team_values(team);
        values.extend([
            ("player", v(by)),
            ("count", v(team.members.len())),
            ("max", v(config.teams.max_members)),
        ]);
        let mut item = Item::new(
            config,
            config.item("invite_entry", colors::of(&team.color).dye),
            config.ui("invite_entry_name"),
            config.ui("invite_entry_lore"),
            &values,
        )
        .click(format!("answer/{}", team.id));
        item.glint = true;
        page.set(slot, item);
    }
    page.set(
        3 * ROW + 4,
        Item::new(
            config,
            config.item("close", "white"),
            config.ui("close_name"),
            "",
            &[],
        )
        .click("close"),
    );
    page
}

fn member_page(config: &Config, team: &Team, viewer: &str, target: &str, is_online: bool) -> Page {
    let member = team.member(target).expect("checked by the caller");
    let dye = colors::of(&team.color).dye;
    let mut values = team_values(team);
    values.extend([
        ("player", v(&member.name)),
        ("role", v(config.role(member.role))),
        ("role_icon", v(config.role_icon(member.role))),
        (
            "status",
            v(config.ui(if is_online {
                "status_online"
            } else {
                "status_offline"
            })),
        ),
        ("joined", v(date(member.joined))),
    ]);
    let mut page = Page::new(config, config.ui("title_member"), &values, 3);
    let mut head = Item::new(
        config,
        "player_head".into(),
        config.ui("member_name"),
        config.ui("member_lore"),
        &values,
    );
    head.head = Some((member.id.clone(), member.name.clone()));
    page.set(4, head);

    let leader = team.role(viewer) == Some(Role::Leader);
    let mut buttons: Vec<(&str, String)> = Vec::new();
    if leader && member.role == Role::Member {
        buttons.push(("promote", format!("promote/{target}")));
    }
    if leader && member.role == Role::Officer {
        buttons.push(("demote", format!("demote/{target}")));
    }
    if leader {
        buttons.push(("transfer", format!("ask/transfer/{target}")));
    }
    if manages(team, viewer, target) {
        buttons.push(("kick", format!("ask/kick/{target}")));
    }
    // Centred on the middle of the row, one slot apart
    let start = ROW + 4 + 1 - buttons.len();
    for (index, (key, click)) in buttons.into_iter().enumerate() {
        page.set(
            start + 2 * index,
            Item::new(
                config,
                config.item(key, dye),
                config.ui(&format!("{key}_name")),
                config.ui(&format!("{key}_lore")),
                &values,
            )
            .click(click),
        );
    }
    page.set(
        2 * ROW + 4,
        Item::new(
            config,
            config.item("back", dye),
            config.ui("back_name"),
            "",
            &values,
        )
        .click("main"),
    );
    page
}

fn confirm_page(config: &Config, team: &Team, risky: &Risky) -> Page {
    let dye = colors::of(&team.color).dye;
    let mut values = team_values(team);
    let (question, cancel) = match risky {
        Risky::Kick(id) | Risky::Transfer(id) => {
            let name = team.member(id).map_or("?", |m| &m.name);
            values.push(("player", v(name)));
            let question = if matches!(risky, Risky::Kick(_)) {
                "confirm_kick"
            } else {
                "confirm_transfer"
            };
            (question, format!("member/{id}"))
        }
        Risky::Leave => ("confirm_leave", "main".into()),
        Risky::Disband => ("confirm_disband", "main".into()),
    };
    let mut page = Page::new(config, config.ui("title_confirm"), &values, 3);
    let question = config.ui(question);
    page.set(
        ROW + 2,
        Item::new(
            config,
            config.item("confirm", dye),
            config.ui("confirm_name"),
            question,
            &values,
        )
        .click(format!("do/{}", risky.id())),
    );
    page.set(
        ROW + 6,
        Item::new(
            config,
            config.item("cancel", dye),
            config.ui("cancel_name"),
            "",
            &values,
        )
        .click(cancel),
    );
    page
}

fn invite_page(config: &Config, players: &[(PlayerId, String)], number: usize) -> Page {
    let last = players.len().saturating_sub(1) / GRID.len();
    // The list can shrink while a player looks at it.
    let number = number.min(last);
    let mut page = Page::new(config, config.ui("title_invite"), &[], 6);
    let shown = players.chunks(GRID.len()).nth(number).unwrap_or(&[]);
    if shown.is_empty() {
        page.set(
            22,
            Item::new(
                config,
                config.item("no_players", "white"),
                config.ui("no_players_name"),
                config.ui("no_players_lore"),
                &[],
            ),
        );
    }
    for ((id, name), &slot) in shown.iter().zip(&GRID) {
        let values = [("player", v(name))];
        let mut item = Item::new(
            config,
            "player_head".into(),
            config.ui("invite_player_name"),
            config.ui("invite_player_lore"),
            &values,
        )
        .click(format!("invite/{id}"));
        item.head = Some((id.clone(), name.clone()));
        page.set(slot, item);
    }
    let bottom = 5 * ROW + 4;
    page.set(
        bottom,
        Item::new(
            config,
            config.item("back", "white"),
            config.ui("back_name"),
            "",
            &[],
        )
        .click("main"),
    );
    if number > 0 {
        page.set(
            bottom - 1,
            Item::new(
                config,
                config.item("previous", "white"),
                config.ui("previous_name"),
                "",
                &[],
            )
            .click(format!("invites/{}", number - 1)),
        );
    }
    if number < last {
        page.set(
            bottom + 1,
            Item::new(
                config,
                config.item("next", "white"),
                config.ui("next_name"),
                "",
                &[],
            )
            .click(format!("invites/{}", number + 1)),
        );
    }
    page
}

/// Two rows of eight, with a gap in the middle of each.
const COLOR_SLOTS: [usize; 16] = [9, 10, 11, 12, 14, 15, 16, 17, 18, 19, 20, 21, 23, 24, 25, 26];

fn colors_page(config: &Config, current: &str) -> Page {
    let mut page = Page::new(config, config.ui("title_colors"), &[], 4);
    for (color, &slot) in colors::COLORS.iter().zip(&COLOR_SLOTS) {
        let values = [("color", v(color.amp())), ("color_name", v(color.pretty()))];
        let chosen = color.name == current;
        let text = if chosen {
            config.ui("color_option_current")
        } else {
            config.ui("color_option_lore")
        };
        let mut item = Item::new(
            config,
            config.item("color_option", color.dye),
            config.ui("color_option_name"),
            text,
            &values,
        )
        .click(format!("color/{}", color.name));
        item.glint = chosen;
        page.set(slot, item);
    }
    page.set(
        3 * ROW + 4,
        Item::new(
            config,
            config.item("back", "white"),
            config.ui("back_name"),
            "",
            &[],
        )
        .click("main"),
    );
    page
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Rules, Store};

    const RULES: Rules = Rules {
        min_name: 3,
        max_name: 16,
        max_members: 21,
    };

    fn team() -> Team {
        let mut store = Store::default();
        let id = store
            .create("a", "Alice", "Pumpkins", "gold", false, &RULES, 0)
            .unwrap()
            .id;
        store.join(id, "b", "Bob", &RULES, 1).unwrap();
        store.join(id, "c", "Cara", &RULES, 2).unwrap();
        store.promote("a", "b").unwrap();
        store.teams[&id].clone()
    }

    fn clicks(page: &Page) -> Vec<(usize, &str)> {
        let slots = page.slots.iter().enumerate();
        slots
            .filter_map(|(slot, item)| Some((slot, item.as_ref()?.click.as_deref()?)))
            .collect()
    }

    #[test]
    fn click_ids_round_trip() {
        assert_eq!(Click::parse("invites/2"), Some(Click::Invites(2)));
        assert_eq!(
            Click::parse("ask/kick/abc"),
            Some(Click::Ask(Risky::Kick("abc".into())))
        );
        assert_eq!(Click::parse("do/disband"), Some(Click::Do(Risky::Disband)));
        for bad in ["", "ask", "ask/kick", "do/nothing", "invites/-1", "answer/x", "home/1"] {
            assert_eq!(Click::parse(bad), None, "{bad}");
        }
        // Every click a page makes can be read back.
        let config = Config::parse("").unwrap();
        let team = team();
        let pages = [
            main_page(&config, &team, "a", &HashSet::new(), false),
            member_page(&config, &team, "a", "b", true),
            confirm_page(&config, &team, &Risky::Transfer("b".into())),
            colors_page(&config, "gold"),
            none_page(&config, &[(team.clone(), "Alice".into())]),
        ];
        for page in &pages {
            for (_, click) in clicks(page) {
                assert!(Click::parse(click).is_some(), "{click}");
            }
        }
    }

    #[test]
    fn what_each_role_sees() {
        let config = Config::parse("").unwrap();
        let team = team();
        let none = HashSet::new();
        let leader = clicks(&main_page(&config, &team, "a", &none, false))
            .into_iter()
            .map(|(_, c)| c.to_string())
            .collect::<Vec<_>>();
        assert!(leader.contains(&"member/b".into()));
        assert!(leader.contains(&"member/c".into()));
        assert!(leader.contains(&"ask/disband".into()));
        assert!(leader.contains(&"friendly_fire".into()));

        let officer = clicks(&main_page(&config, &team, "b", &none, false))
            .into_iter()
            .map(|(_, c)| c.to_string())
            .collect::<Vec<_>>();
        assert!(!officer.contains(&"member/a".into()));
        assert!(officer.contains(&"member/c".into()));
        assert!(officer.contains(&"ask/leave".into()));

        let member = clicks(&main_page(&config, &team, "c", &none, false))
            .into_iter()
            .map(|(_, c)| c.to_string())
            .collect::<Vec<_>>();
        assert!(!member.iter().any(|c| c.starts_with("member/")));
        assert!(!member.contains(&"friendly_fire".into()));
        assert!(!member.contains(&"invites/0".into()));
        assert!(member.contains(&"home".into()));

        // The leader's buttons for an officer
        let page = member_page(&config, &team, "a", "b", true);
        assert_eq!(
            clicks(&page),
            [
                (11, "demote/b"),
                (13, "ask/transfer/b"),
                (15, "ask/kick/b"),
                (22, "main")
            ]
        );
    }

    #[test]
    fn members_fill_the_grid_up_to_the_limit() {
        let config = Config::parse("[teams]\nmax_members = 5").unwrap();
        let page = main_page(&config, &team(), "a", &HashSet::new(), false);
        let heads = page
            .slots
            .iter()
            .filter(|s| s.as_ref().is_some_and(|i| i.head.is_some()))
            .count();
        let empty = clicks(&page)
            .iter()
            .filter(|(slot, c)| GRID.contains(slot) && *c == "invites/0")
            .count();
        assert_eq!((heads, empty), (3, 2));

        // A limit lowered below the team's size still shows every member.
        let config = Config::parse("[teams]\nmax_members = 2").unwrap();
        let page = main_page(&config, &team(), "a", &HashSet::new(), false);
        let heads = page
            .slots
            .iter()
            .filter(|s| s.as_ref().is_some_and(|i| i.head.is_some()))
            .count();
        assert_eq!(heads, 3);
    }

    #[test]
    fn invite_pages() {
        let config = Config::parse("").unwrap();
        let players: Vec<_> = (0..25).map(|n| (format!("{n:032x}"), format!("P{n}"))).collect();
        let first = invite_page(&config, &players, 0);
        assert_eq!(clicks(&first).len(), 21 + 2);
        let second = invite_page(&config, &players, 5);
        assert_eq!(clicks(&second).len(), 4 + 2);
        assert!(clicks(&second).contains(&(48, "invites/0")));
    }

    #[test]
    fn head_profiles() {
        let id = format!("{:016x}{:016x}", 1u64, 2u64);
        let bytes = profile(&id, "Bob").unwrap();
        let mut expected = vec![0, 1, 3, b'B', b'o', b'b', 1];
        expected.extend(1u64.to_be_bytes());
        expected.extend(2u64.to_be_bytes());
        expected.extend([0, 0, 0, 0, 0]);
        assert_eq!(bytes, expected);
        assert!(profile("bad", "Bob").is_none());
    }
}

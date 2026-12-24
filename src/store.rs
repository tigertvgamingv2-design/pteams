//! Teams and their members, and the rules for changing them. Plain Rust, so it is tested on the host.

use std::{collections::BTreeMap, fs};

use serde::{Deserialize, Serialize};

const PATH: &str = "data/teams.json";
const TMP: &str = "data/teams.json.tmp";

/// A player's UUID as 32 hex digits.
pub type PlayerId = String;

/// Ordered from least to most power.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Member,
    Officer,
    Leader,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Member {
    pub id: PlayerId,
    /// The name the player had when last seen.
    pub name: String,
    pub role: Role,
    /// Unix seconds
    pub joined: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Home {
    /// The world's name, as `World::get_id` gives it.
    pub world: String,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub yaw: f32,
    pub pitch: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Team {
    pub id: u32,
    pub name: String,
    /// One of the names in `colors::COLORS`.
    pub color: String,
    /// Whether members can hurt each other.
    pub friendly_fire: bool,
    #[serde(default)]
    pub home: Option<Home>,
    /// Unix seconds
    pub created: u64,
    pub members: Vec<Member>,
}

impl Team {
    pub fn member(&self, id: &str) -> Option<&Member> {
        self.members.iter().find(|m| m.id == id)
    }

    fn member_mut(&mut self, id: &str) -> Option<&mut Member> {
        self.members.iter_mut().find(|m| m.id == id)
    }

    /// A member found by name, ignoring case.
    pub fn member_named(&self, name: &str) -> Option<&Member> {
        self.members
            .iter()
            .find(|m| m.name.eq_ignore_ascii_case(name))
    }

    pub fn leader(&self) -> Option<&Member> {
        self.members.iter().find(|m| m.role == Role::Leader)
    }

    pub fn role(&self, id: &str) -> Option<Role> {
        self.member(id).map(|m| m.role)
    }

    /// The leader first, then officers, then members, each in the order they joined.
    pub fn sorted_members(&self) -> Vec<&Member> {
        let mut members: Vec<_> = self.members.iter().collect();
        members.sort_by(|a, b| b.role.cmp(&a.role).then(a.joined.cmp(&b.joined)));
        members
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    AlreadyInTeam,
    TargetInTeam,
    NotInTeam,
    NameTaken,
    BadName,
    TeamFull,
    NoPermission,
    NotMember,
    CannotTargetSelf,
    Outranks,
    AlreadyOfficer,
    AlreadyMember,
    LeaderMustTransfer,
    NoTeam,
}

impl Error {
    /// The message that explains it, in `[messages]`.
    pub const fn key(self) -> &'static str {
        match self {
            Self::AlreadyInTeam => "already_in_team",
            Self::TargetInTeam => "target_in_team",
            Self::NotInTeam => "not_in_team",
            Self::NameTaken => "name_taken",
            Self::BadName => "bad_name",
            Self::TeamFull => "team_full",
            Self::NoPermission => "no_permission",
            Self::NotMember => "not_member",
            Self::CannotTargetSelf => "cannot_target_self",
            Self::Outranks => "outranks",
            Self::AlreadyOfficer => "already_officer",
            Self::AlreadyMember => "already_member",
            Self::LeaderMustTransfer => "leader_must_transfer",
            Self::NoTeam => "team_not_found",
        }
    }
}

/// What a team member may do. Officers run the team day to day, the leader owns it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Invite,
    Kick,
    SetHome,
    FriendlyFire,
    Color,
    Promote,
    Rename,
    Disband,
}

impl Action {
    pub const fn needs(self) -> Role {
        match self {
            Self::Invite | Self::Kick | Self::SetHome | Self::FriendlyFire | Self::Color => {
                Role::Officer
            }
            Self::Promote | Self::Rename | Self::Disband => Role::Leader,
        }
    }
}

pub struct Rules {
    pub min_name: usize,
    pub max_name: usize,
    pub max_members: usize,
}

pub enum Left {
    /// The player left and the team carries on.
    Left(Team),
    /// The player was the last member, so the team is gone.
    Disbanded(Team),
}

#[derive(Default, Serialize, Deserialize)]
pub struct Store {
    next_id: u32,
    pub teams: BTreeMap<u32, Team>,
}

pub type Outcome<T = ()> = Result<T, Error>;

impl Store {
    pub fn team_of(&self, player: &str) -> Option<&Team> {
        self.teams.values().find(|t| t.member(player).is_some())
    }

    fn team_of_mut(&mut self, player: &str) -> Option<&mut Team> {
        self.teams.values_mut().find(|t| t.member(player).is_some())
    }

    pub fn named(&self, name: &str) -> Option<&Team> {
        self.teams
            .values()
            .find(|t| t.name.eq_ignore_ascii_case(name))
    }

    /// The player's team, if their role allows the action.
    pub fn allowed(&self, player: &str, action: Action) -> Outcome<&Team> {
        let team = self.team_of(player).ok_or(Error::NotInTeam)?;
        if team.role(player) >= Some(action.needs()) {
            Ok(team)
        } else {
            Err(Error::NoPermission)
        }
    }

    fn allowed_mut(&mut self, player: &str, action: Action) -> Outcome<&mut Team> {
        self.allowed(player, action)?;
        Ok(self.team_of_mut(player).expect("checked above"))
    }

    fn check_name(&self, name: &str, rules: &Rules, except: Option<u32>) -> Outcome {
        let length = name.chars().count();
        let valid = (rules.min_name..=rules.max_name).contains(&length)
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        if !valid {
            return Err(Error::BadName);
        }
        match self.named(name) {
            Some(team) if Some(team.id) != except => Err(Error::NameTaken),
            _ => Ok(()),
        }
    }

    pub fn create(
        &mut self,
        player: &str,
        player_name: &str,
        name: &str,
        color: &str,
        friendly_fire: bool,
        rules: &Rules,
        now: u64,
    ) -> Outcome<&Team> {
        if self.team_of(player).is_some() {
            return Err(Error::AlreadyInTeam);
        }
        self.check_name(name, rules, None)?;
        self.next_id += 1;
        let id = self.next_id;
        let team = Team {
            id,
            name: name.into(),
            color: color.into(),
            friendly_fire,
            home: None,
            created: now,
            members: vec![Member {
                id: player.into(),
                name: player_name.into(),
                role: Role::Leader,
                joined: now,
            }],
        };
        Ok(self.teams.entry(id).or_insert(team))
    }

    pub fn join(
        &mut self,
        team: u32,
        player: &str,
        player_name: &str,
        rules: &Rules,
        now: u64,
    ) -> Outcome<&Team> {
        if self.team_of(player).is_some() {
            return Err(Error::AlreadyInTeam);
        }
        let team = self.teams.get_mut(&team).ok_or(Error::NoTeam)?;
        if team.members.len() >= rules.max_members {
            return Err(Error::TeamFull);
        }
        team.members.push(Member {
            id: player.into(),
            name: player_name.into(),
            role: Role::Member,
            joined: now,
        });
        Ok(team)
    }

    /// The leader may only leave once they are the last one, which ends the team.
    pub fn leave(&mut self, player: &str) -> Outcome<Left> {
        let team = self.team_of_mut(player).ok_or(Error::NotInTeam)?;
        if team.members.len() == 1 {
            let id = team.id;
            return Ok(Left::Disbanded(self.teams.remove(&id).expect("found above")));
        }
        if team.role(player) == Some(Role::Leader) {
            return Err(Error::LeaderMustTransfer);
        }
        team.members.retain(|m| m.id != player);
        Ok(Left::Left(team.clone()))
    }

    pub fn disband(&mut self, team: u32) -> Option<Team> {
        self.teams.remove(&team)
    }

    /// Finds the target for an action one member takes on another.
    fn target<'a>(
        &'a mut self,
        actor: &str,
        target: &str,
        action: Action,
    ) -> Outcome<(&'a mut Team, Role)> {
        if actor == target {
            return Err(Error::CannotTargetSelf);
        }
        let team = self.allowed_mut(actor, action)?;
        let target = team.role(target).ok_or(Error::NotMember)?;
        if Some(target) >= team.role(actor) {
            return Err(Error::Outranks);
        }
        Ok((team, target))
    }

    pub fn kick(&mut self, actor: &str, target: &str) -> Outcome<(Team, Member)> {
        let (team, _) = self.target(actor, target, Action::Kick)?;
        let member = team.member(target).cloned().expect("checked by target");
        team.members.retain(|m| m.id != target);
        Ok((team.clone(), member))
    }

    pub fn promote(&mut self, actor: &str, target: &str) -> Outcome<(Team, Member)> {
        let (team, role) = self.target(actor, target, Action::Promote)?;
        if role != Role::Member {
            return Err(Error::AlreadyOfficer);
        }
        let member = team.member_mut(target).expect("checked by target");
        member.role = Role::Officer;
        let member = member.clone();
        Ok((team.clone(), member))
    }

    pub fn demote(&mut self, actor: &str, target: &str) -> Outcome<(Team, Member)> {
        let (team, role) = self.target(actor, target, Action::Promote)?;
        if role != Role::Officer {
            return Err(Error::AlreadyMember);
        }
        let member = team.member_mut(target).expect("checked by target");
        member.role = Role::Member;
        let member = member.clone();
        Ok((team.clone(), member))
    }

    /// Hands the team to another member. The old leader becomes an officer.
    pub fn transfer(&mut self, actor: &str, target: &str) -> Outcome<(Team, Member)> {
        let (team, _) = self.target(actor, target, Action::Disband)?;
        team.member_mut(actor).expect("the actor is the leader").role = Role::Officer;
        let member = team.member_mut(target).expect("checked by target");
        member.role = Role::Leader;
        let member = member.clone();
        Ok((team.clone(), member))
    }

    pub fn rename(&mut self, actor: &str, name: &str, rules: &Rules) -> Outcome<Team> {
        let id = self.allowed(actor, Action::Rename)?.id;
        self.check_name(name, rules, Some(id))?;
        let team = self.teams.get_mut(&id).expect("found above");
        team.name = name.into();
        Ok(team.clone())
    }

    pub fn set_color(&mut self, actor: &str, color: &str) -> Outcome<Team> {
        let team = self.allowed_mut(actor, Action::Color)?;
        team.color = color.into();
        Ok(team.clone())
    }

    pub fn toggle_friendly_fire(&mut self, actor: &str) -> Outcome<Team> {
        let team = self.allowed_mut(actor, Action::FriendlyFire)?;
        team.friendly_fire = !team.friendly_fire;
        Ok(team.clone())
    }

    pub fn set_home(&mut self, actor: &str, home: Option<Home>) -> Outcome<Team> {
        let team = self.allowed_mut(actor, Action::SetHome)?;
        team.home = home;
        Ok(team.clone())
    }

    /// Remembers a player's current name. Returns the old one if it changed.
    pub fn rename_player(&mut self, player: &str, name: &str) -> Option<(u32, String)> {
        let team = self.team_of_mut(player)?;
        let id = team.id;
        let member = team.member_mut(player)?;
        if member.name == name {
            return None;
        }
        Some((id, std::mem::replace(&mut member.name, name.into())))
    }
}

pub fn load() -> Store {
    match fs::read_to_string(PATH) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_else(|error| {
            // Keep the broken file for the owner to look at instead of overwriting it.
            let _ = fs::copy(PATH, "data/teams.broken.json");
            tracing::error!("teams.json is unreadable, saved as teams.broken.json: {error}");
            Store::default()
        }),
        Err(_) => Store::default(),
    }
}

/// Replaces the file in one step, so a crash cannot leave half of it behind.
pub fn save(store: &Store) {
    let result = serde_json::to_string_pretty(store)
        .map_err(std::io::Error::other)
        .and_then(|text| fs::write(TMP, text))
        .and_then(|()| fs::rename(TMP, PATH));
    if let Err(error) = result {
        tracing::error!("could not save teams.json: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RULES: Rules = Rules {
        min_name: 3,
        max_name: 16,
        max_members: 3,
    };

    fn setup() -> (Store, u32) {
        let mut store = Store::default();
        let id = store
            .create("lead", "Lead", "Pumpkins", "gold", false, &RULES, 1)
            .unwrap()
            .id;
        store.join(id, "off", "Off", &RULES, 2).unwrap();
        store.join(id, "mem", "Mem", &RULES, 3).unwrap();
        store.promote("lead", "off").unwrap();
        (store, id)
    }

    #[test]
    fn names_are_checked_and_unique() {
        let (mut store, _) = setup();
        let create = |store: &mut Store, name: &str| {
            store
                .create("new", "New", name, "gold", false, &RULES, 5)
                .map(|t| t.id)
        };
        assert_eq!(create(&mut store, "pumpkins"), Err(Error::NameTaken));
        assert_eq!(create(&mut store, "ab"), Err(Error::BadName));
        assert_eq!(create(&mut store, "bad name"), Err(Error::BadName));
        assert_eq!(create(&mut store, "&cRed"), Err(Error::BadName));
        assert!(create(&mut store, "Melons_2").is_ok());
        assert_eq!(create(&mut store, "Other"), Err(Error::AlreadyInTeam));
        // A team may change the case of its own name.
        assert!(store.rename("lead", "PUMPKINS", &RULES).is_ok());
        assert_eq!(
            store.rename("lead", "melons_2", &RULES).err(),
            Some(Error::NameTaken)
        );
    }

    #[test]
    fn teams_fill_up() {
        let (mut store, id) = setup();
        assert_eq!(
            store.join(id, "x", "X", &RULES, 9).err(),
            Some(Error::TeamFull)
        );
    }

    #[test]
    fn roles_limit_what_members_do() {
        let (mut store, _) = setup();
        assert_eq!(store.kick("mem", "off").err(), Some(Error::NoPermission));
        assert_eq!(store.kick("off", "lead").err(), Some(Error::Outranks));
        assert_eq!(store.promote("off", "mem").err(), Some(Error::NoPermission));
        assert_eq!(store.kick("off", "off").err(), Some(Error::CannotTargetSelf));
        assert_eq!(store.kick("off", "nobody").err(), Some(Error::NotMember));
        assert_eq!(store.promote("lead", "off").err(), Some(Error::AlreadyOfficer));
        assert_eq!(store.demote("lead", "mem").err(), Some(Error::AlreadyMember));
        assert!(store.toggle_friendly_fire("off").unwrap().friendly_fire);
        assert_eq!(
            store.toggle_friendly_fire("mem").err(),
            Some(Error::NoPermission)
        );
        let (team, member) = store.kick("off", "mem").unwrap();
        assert_eq!(member.name, "Mem");
        assert_eq!(team.members.len(), 2);
        assert!(store.team_of("mem").is_none());
    }

    #[test]
    fn leadership_moves_and_the_last_one_out_ends_the_team() {
        let (mut store, id) = setup();
        assert!(matches!(
            store.leave("lead"),
            Err(Error::LeaderMustTransfer)
        ));
        store.transfer("lead", "mem").unwrap();
        let team = &store.teams[&id];
        assert_eq!(team.leader().unwrap().id, "mem");
        assert_eq!(team.role("lead"), Some(Role::Officer));
        let order: Vec<_> = team.sorted_members().iter().map(|m| m.id.as_str()).collect();
        assert_eq!(order, ["mem", "lead", "off"]);

        assert!(matches!(store.leave("lead"), Ok(Left::Left(_))));
        assert!(matches!(store.leave("off"), Ok(Left::Left(_))));
        assert!(matches!(store.leave("mem"), Ok(Left::Disbanded(_))));
        assert!(store.teams.is_empty());
    }

    #[test]
    fn saved_teams_read_back() {
        let (mut store, id) = setup();
        let home = Home {
            world: "world".into(),
            x: 1.5,
            y: 64.0,
            z: -3.5,
            yaw: 90.0,
            pitch: 0.0,
        };
        store.set_home("off", Some(home.clone())).unwrap();
        let text = serde_json::to_string(&store).unwrap();
        let back: Store = serde_json::from_str(&text).unwrap();
        assert_eq!(back.teams[&id].home, Some(home));
        assert_eq!(back.next_id, 1);
        assert_eq!(back.teams[&id].role("off"), Some(Role::Officer));
    }

    #[test]
    fn name_changes_are_noticed() {
        let (mut store, id) = setup();
        assert_eq!(store.rename_player("mem", "Mem"), None);
        assert_eq!(store.rename_player("mem", "Mem2"), Some((id, "Mem".into())));
        assert!(store.teams[&id].member_named("mem2").is_some());
    }
}

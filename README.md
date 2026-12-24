# PTeams for Pumpkin

Teams for Pumpkin servers on Minecraft 26.4 and 26.4.1, run from a chest menu.

- `/pteams` opens the team menu, with no resource pack or client mod. It shows the members as their
  own player heads, who is online, and buttons for the team home, team chat, friendly fire, invites,
  colour, and leaving.
- Three roles. Leaders can do everything, officers can invite, kick members, set the home and change
  settings, and members can use the home and chat.
- Invites come with clickable **[ACCEPT]** and **[DENY]** buttons in chat. Players without a team see
  their invites in the menu too.
- Team chat with `/ptc <message>`, or toggle it so everything you type goes to your team.
- Friendly fire is off by default. Officers turn it on or off for each team.
- The team tag shows before members' names, above their heads and in the tab list, in the team's
  colour.
- Every text, item and sound can be changed in the config, with hex colours and gradients.

The command is `/pteams` because Pumpkin already has the vanilla `/team` command.

## Install

1. Copy `pteams.wasm` into the server's `plugins` folder.
2. Start the server. It asks whether the plugin may write to its own data folder. Answer `a`.
3. Edit `plugins/data/pteams/config.toml` if you like, then run `/pteamsadmin reload`.

If the server has no interactive console, approve the permission in `pumpkin.toml` instead:

```toml
[plugins.overrides.pteams]
allowed_permissions = ["fs.write.data"]
```

Teams are saved in `plugins/data/pteams/teams.json`.

## Commands

| Command | What it does |
| --- | --- |
| `/pteams` | Open the team menu |
| `/pteams create <name>` | Start a team |
| `/pteams invite <player>` | Invite an online player (officers) |
| `/pteams accept [team]`, `/pteams deny [team]` | Answer an invite. Without a team name, the newest one |
| `/pteams home` | Teleport to the team home, after a short countdown |
| `/pteams sethome`, `/pteams delhome` | Set or remove the team home (officers) |
| `/pteams chat [message]`, `/ptc [message]` | Send a message to your team. Without a message, turn team chat on or off |
| `/pteams kick <player>` | Kick a member below your role (officers) |
| `/pteams promote <player>`, `/pteams demote <player>` | Make someone an officer or a member (leader) |
| `/pteams transfer <player>` | Hand the team over. You become an officer (leader) |
| `/pteams friendlyfire` (or `ff`, `pvp`) | Turn friendly fire on or off (officers) |
| `/pteams color [colour]` | Change the team colour. Without a colour, opens a picker (officers) |
| `/pteams rename <name>` | Rename the team (leader) |
| `/pteams info [team]` | About your team or another one |
| `/pteams list` | All teams, biggest first |
| `/pteams leave`, `/pteams disband` | Leave, or delete the team (leader) |
| `/pteamsadmin reload` | Apply config changes |
| `/pteamsadmin spy` | Read every team's chat |
| `/pteamsadmin disband <team>` | Delete any team |

## Permissions

| Permission | Default |
| --- | --- |
| `pteams:use` | Everyone |
| `pteams:create` | Everyone |
| `pteams:admin` | Operators, level 3 |
| `pteams:bypass.warmup` | Operators, level 2 |

Operators skip the home countdown, so test it with a normal player.

## Good to know

- Team names are 3 to 16 letters, numbers or `_`, and two teams cannot share a name, whatever the
  case. Change the limits under `[teams]`.
- A team has at most 8 members by default and 21 at most, which is what the menu holds.
- Name tags use a scoreboard team with the team's own name, so `{TEAMNAME}` and `{TEAMPREFIX}` in
  Essentials or UtilityPerms chat formats show the team. If an operator already made a vanilla team
  with that name, it is called `pt_<number>` instead. If another plugin also sets scoreboard teams for
  name tags, the two will fight over them. In that case set `[nametags] enabled = false`.
- Pumpkin runs chat handlers in the order plugins loaded, whatever priority they ask for. Essentials
  and UtilityPerms send chat out themselves, so if one of them loads before PTeams, a message typed
  with team chat turned on can go to everyone. PTeams writes a warning to the console when that
  happens. `/ptc <message>` always stays in the team.
- Bedrock players get no chest menus from plugins, so `/pteams` shows them the team info and the
  commands instead.
- Invites, team chat toggles and spy mode reset when the server restarts. Teams do not.
- The leader cannot leave while others are in the team. They hand it over or disband it first.
- Team colours are the 16 Minecraft colours, because name tags cannot show others.

## Build

```
rustup target add wasm32-wasip3
cargo build --release
```

The result is `target/wasm32-wasip3/release/pteams.wasm`. Run the tests with
`cargo test --target x86_64-pc-windows-msvc`.

The plugin API is pinned in `Cargo.toml` to the 0.3.0+26.4-26.70 release, the same as the RTP plugin.
Newer servers load plugins built for an older API, but older servers reject newer ones with "built
against a different iteration of the API".

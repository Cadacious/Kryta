# The combat AI: what is ported from HeroAI

**Nothing on this page is built.** It is the plan and the checklist, settled by the owner on
2027-01-01 and set aside until the party work (pull request 1) is merged. What the AI will stand on - bodies that
fight, use skills, die and return, and the hook a behaviour plugs into - is built, and is
`docs/port/34-world-simulation.md`, "Fighting: what a combat AI stands on".

## What the owner decided

- The combat AI is HeroAI's, declared in Lua, with the behaviour tree run by Rust
  (`docs/port/11-content-and-behaviour.md`, clause 8 and "HeroAI and behaviour trees").
- Every combat AI is general, as the base HeroAI is. `BuildMgr` and the specialised builds sit on top
  of the base and are not ported.
- HeroAI's team coordination is ported, whole.

## The source

Py4GW Reforged, `%USERPROFILE%\Py4GW_Reforged\Py4GWCoreLib`, at `f952d91a8`. Paths below are under that
folder. It was read, not run. Our skills' usage records were imported from the earlier `007b71d6`.

## Ported

| | Part | What it does | Source |
|---|---|---|---|
| [ ] | The tree | in order: may it act at all; is it already casting; then the first that applies of out of combat, follow, combat | `HeroAI/headless_tree.py:270-346` |
| [ ] | Noticing a fight | a foe within earshot (1012), or 1248 while alert; stays alert 750 ms; shared by the party | `HeroAI/cache_data.py` |
| [ ] | Skill order | the bar sorted by the skill's nature, then its type, then its place in an attack chain | `HeroAI/combat.py:410` |
| [ ] | Target choice | the target each skill's record asks for | `HeroAI/combat.py:842`, `HeroAI/targeting.py` |
| [ ] | Conditions | every condition the skill's record states must hold; about 45 skills are written by hand | `HeroAI/combat.py:1141` |
| [ ] | Readiness | energy, adrenaline, recharge, range | `HeroAI/combat.py:1672` |
| [ ] | Choosing and using | the first skill in order that is ready, has a target and meets its conditions | `HeroAI/combat.py:1980`, `2296` |
| [ ] | Plain attack | attacks when no skill is used | `HeroAI/combat.py:1890` |
| [ ] | Interrupts | only when ours lands before the foe's skill ends | `HeroAI/interrupt.py:602` |
| [ ] | Hex removal | which hex matters to which role, and which ally is helped first | `GlobalCache/HexRemovalPriority.py` |
| [ ] | Team coordination | below | `GlobalCache/WhiteboardLocks.py`, `GlobalCache/shared_memory_src/AllAccounts.py:1084-1420` |
| [ ] | Following and flags | places in a formation, flags | `HeroAI/follow/follower_runtime.py`, `HeroAI/follow/leader_publish.py` |

**Not to copy:** `HeroAI/combat.py:987` sends `AllyMartialRanged` to the nearest foe, so the branch that
finds the ally (`:1010`) is never reached. `:987` was probably meant for `EnemyMartialRanged`.

## Team coordination

Before acting, a member writes a claim: who is doing what, to whom, until when. The others read it and
choose something else. A member's own claim does not block it, and every claim expires.

| Claim | What it prevents or does |
|---|---|
| resurrection | two allies reviving one body; the earliest claim wins |
| hex removal | two allies clearing one ally |
| energy | two allies giving energy to one ally; the base reads these claims and only builds write them, so the write is ported with them |
| corpse | two allies using one corpse |
| skill turn | two allies using one skill at once (Technobabble) |
| called target | the party attacks one foe together (Ebon Vanguard Assassin Support) |
| same skill, same target | a wasted hex or interrupt. In HeroAI this is in `BuildMgr.py:1700-1808`; the check is ported, the builds are not |

A skill takes part in the last one by its own record (`CoordinatesViaWhiteboard`,
`game/src/Skills/Record.rs`). HeroAI's builds opt in 14: Cry of Pain, Technobabble, Cry of Frustration,
Mistrust, Overload, Psychic Instability, Panic, Wastrel's Demise, Wastrel's Worry, Leech Signet, Power
Spike, Power Drain, Ray of Judgment and Painful Bond.

Here the claims live in the running map, one board for each group, keyed by agent. HeroAI's 150 ms for
ping is not needed.

## Replaced by the server

Shared memory between clients, guessing at casts and ping, and getting unstuck
(`HeroAI/follow/smart_unstuck.py`): the server knows the state and owns the path. Interrupts then need a
reaction delay, or they never miss.

## Left out

The builds, the windows and settings, the formation editor, account commands, looting, resurrection
scrolls, consumables and farm scripts.

## The order

1. The behaviour tree in Rust, with BehaviorTree.CPP's rules for running, halting and reset.
2. The Lua runtime and its calls into the server, proven by one creature on the Isle that notices,
   chases and attacks.
3. Skill bars and attributes for creatures, which have neither today.
4. Skill order, targets, conditions and use; then interrupts, hex removal and team coordination.
5. Following and flags, when parties, heroes and henchmen exist.

## Still to be designed with the owner

- How a tree is written in Lua, and when Rust calls a Lua leaf.
- How a creature behaves outside a fight - patrol, giving up, going home. HeroAI is a party member's
  brain and has none of it. It is one general behaviour, with distances and routes in the map files.
- Which creatures form a group, stated in the map files.
- How long a creature takes to react.

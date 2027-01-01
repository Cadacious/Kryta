# NPCs standing in outposts

`npcs.csv`: where each NPC stood and which way it faced, in outposts of Prophecies and Eye of the
North, read from client-side recordings of the live game made on 2026-12-31 (client build 39167,
`Gw.exe` sha256 `3aa5dcde...`) with Kryta Recorder and `tools/client/sniff-capture.py`.

`recordings/client/feature/npcs/` holds a filtered copy of each outpost visit the rows come from: the
map load's `0x017C` and `0x019A` and the NPCs' own messages, with no player's. The whole recordings
are not committed, because they hold other players' names and appearance. Each row's `recording`
(under `recordings/`) and `seq` name the `0x0020` it was read from; the `0x009B` and `0x0056` that
name it are in the same file.

| column | from |
|---|---|
| `map_id`, `map` | `0x019A` of the map load; the map's name is Py4GW Reforged's `Map_enums.py` |
| `name` | the display name sent for the agent in `0x009B`, which arrives before the `0x0020` it belongs to; where none was sent, the definition's name |
| `generic_name` | the name in the definition, `0x0056` |
| `x`, `y`, `plane` | `0x0020`, the first time the agent was created |
| `dir_x`, `dir_y` | `0x0020`, the facing unit vector; `heading_deg` is `atan2(dir_y, dir_x)` in degrees, 0..360 |
| `moved` | `1` where a `0x0029` moved the agent during the visit, so the position is where it was first seen |
| `level`, `profession`, `npc_id`, `model_file` | `0x0056` |

Names were decoded to English offline from the client's own text files.

## What to keep in mind

- A heading is a snapshot. Some NPCs faced another way on a later visit.
- An NPC that appears only with some quest, event or character state is here only if it was there
  for the character that recorded.
- Maps 809, 811, 813 and 821 are the Wintersday versions, with their festival NPCs. The usual
  versions of those four were not recorded.
- Pre-Searing outposts were not recorded.
- Left out: miniatures (other players' own) and the Hall of Monuments (map 646), which shows the
  recording account's own collection.

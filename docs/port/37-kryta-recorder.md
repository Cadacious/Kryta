# 37 - Kryta Recorder: what it is for, and its plan

`tools/recorder/`, asked for by the owner on 2026-12-27. How to run it and what it reads is
`docs/port/05-tooling.md`, "Kryta Recorder". This page is why it exists, how it decides what
happened, and what is left.

## 1. The purpose

People hand over recordings with no context. The tool says what happens in them, what is new, and what
is still needed. A directed test is asked for only when the tool shows that nothing holds the answer.

It turns recordings into evidence that can be looked up. It does not decide how the game works, it
writes no server code, and it does not compare our server with the live game.

It is for regular users: portable, no installation, no command line, plain words. The page *Advanced*
is for whoever knows the messages.

## 2. How it decides what happened

- **An event is what one step of the server says about one character.** The server ends each step with
  `0x001E`. A message that names no agent is about the player, and `0x0022` says which agent the player
  is. What the client asks for joins the player's next event when that comes within 600 ms. A map load
  is one event.
- **Background is left out:** a message that is there in more than 12% of the seconds of play, counted
  for the player and for everybody else apart, because monsters cast all the time and the player does
  not.
- **A pattern is a set of messages that come together,** whatever else happens in the same step. For
  each message it is the messages that are with it in at least 90% of its events. An event can hold
  several: a level gained while a quest is handed in is one event with two patterns.
- **A person names a pattern once.** The name is shown everywhere from then on, with a `?` until
  somebody has checked an example.
- **New** is what no known pattern explains. What only our own server does is not news.

Measured on 2026-12-27 on 93 recordings (81 live, 12 ours), 10 million messages, 905,600 events:

| trial | result |
|---|---|
| attribute points spent | one pattern, 19 of 19: `0x0036`, `0x0038`, `0x003B`. `docs/port/35-experience-levels-attributes.md`, section 3, has the same three from Rurik's recordings |
| level gained | one pattern, 14 of 14: `0x0038`, `0x0039`, `0x005D`, `0x005E`, `0x009F` with properties 37 and 42, `0x00EE` |
| skill bar | `0x00D9` separates by what comes with it: a skill learned, a profession set, an effect ending, one slot alone |

The numbers 600 ms, 12% and 90% are this tool's choices, not facts about the game.

**Tried and dropped:** working out which character is the player, when a recording starts inside a map,
from who answers the player's requests. On 43 map visits where the answer is known it was right twice and
silent 41 times, and in `master-of-combat-dialogue.jsonl` it chose the NPC. The tool says instead that
it does not know until the next map.

## 3. The plan

| step | state |
|---|---|
| 1. events | done |
| 2. patterns | done |
| 3. names, shared as one file | done; 11 names suggested, none checked by a person |
| 4. what is new in a recording | done |
| 5. a copy without names and chat | done; checked on two of Preforged's logs: 4,153 lines held readable text of five letters or more before, none after |
| 6. recording from the program, with notes | built; proven against a stand-in for the game, and used once with a real client on 2026-12-27: 175 messages in 18 seconds, both directions, one note |
| 7. a simple view | done |
| 8. a portable folder and zip | done; run outside the repository on the machine it was built on, **not yet on a clean one** |
| 9. search by number, map and origin; what is still needed | done |
| 10. quality of a recording, and its game version | done |
| 11. a manual, `tools/recorder/MANUAL.txt`, also on the page *Help* | done |

**Licenses in the portable folder.** Py4GW_Stealth is under Apache 2.0, like Py4GW Reforged Native (owner,
2026-12-27). Parts of it follow GwAu3, which is under MIT. Both texts are in `recorder/py4gw-stealth/`,
and the packager makes nothing when one is missing.

## 4. Open

1. **Where people send recordings.** They are sent on a form in a repository of their own,
   `github.com/apoguita/Kryta-Recordings` (proposed 2026-12-28; the owner publishes it), as a cleaned
   copy in a zip. The accepted ones stay there, and Kryta keeps only those it cites.
2. **Who may confirm a name.** Names are one file, `data/event-names.json`; nothing says who decides.
3. **A signed program.** Unsigned, Windows warns the person who starts it.
4. **Old recordings lost messages.** Until version 8 of its shared block Py4GW_Stealth held 64 messages
   between two reads and dropped the rest; it holds 1024 since. The tool marks a recording whose reads
   were exactly full. What such a recording lacks may still have happened.
5. **Things messages cannot show.** 16 of the 32 rows in `data/wanted.json` name no message, so a person
   has to look.

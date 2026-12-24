<div align="center">

<img src="assets/whatsapp.png" width="96" alt="">

# WhatsApp MCP

**Give any AI agent your WhatsApp, from one small Windows app.**

[![Release](https://img.shields.io/github/v/release/Johnny456654z/whatsapp-mcp?color=25D366&label=release)](https://github.com/Johnny456654z/whatsapp-mcp/releases/latest)
![Windows 10 and 11](https://img.shields.io/badge/Windows-10%20%7C%2011-128C7E)
![Works with any MCP client](https://img.shields.io/badge/works%20with-any%20MCP%20client-128C7E)
![Rust](https://img.shields.io/badge/made%20with-Rust-075E54)
[![MIT license](https://img.shields.io/badge/license-MIT-9AAEB0)](LICENSE)

[**Download**](https://github.com/Johnny456654z/whatsapp-mcp/releases/latest) · [Get started](#get-started) · [Talk to it](#talk-to-your-agent-on-whatsapp) · [Tools](#what-your-agent-can-do) · [Privacy](#your-data)

<img src="docs/hero.webp" width="900" alt="Three windows of the app with live rivers: red for off, amber for connecting and green for connected. The middle one changes from one to the next">

</div>

## Highlights

- **Any agent.** Codex, Gemini, Cursor, or anything else that speaks [MCP](https://modelcontextprotocol.io).
- **One file.** A single exe with no installer. Put it anywhere and run it.
- **One button.** Click the icon to link, connect or switch off.
- **Talk both ways.** Tell your agent *"talk to me on WhatsApp"* and carry on from your phone.
- **One number.** Your agent can only message the number you choose. The app refuses everything else.
- **Light.** In the tray there is no window in memory and almost nothing on the graphics card.
- **Up to date.** It checks for a new version every day and replaces itself.

## Get started

1. **Download** the zip from the [latest release](https://github.com/Johnny456654z/whatsapp-mcp/releases/latest), unzip it and run `whatsapp-mcp.exe`. The exe isn't signed, so Windows may ask you to confirm.
2. **Link your phone.** Click the big icon, then on your phone open **WhatsApp → Settings → Linked devices → Link a device** and scan the code.
3. **Choose the number** your agent may message.
4. **Add it to your agent** (below).

### Add it to your agent

| Agent | Run this in a terminal |
|:--|:--|
| **Codex** | `codex mcp add whatsapp --url http://127.0.0.1:8765/mcp` |
| **Gemini CLI** | `gemini mcp add --transport http --scope user whatsapp http://127.0.0.1:8765/mcp` |

**Cursor and most others** read a settings file (Cursor's is `~/.cursor/mcp.json`). **Add to your AI agent** in the app's settings copies this for you:

```json
{
  "mcpServers": {
    "whatsapp": {
      "type": "http",
      "url": "http://127.0.0.1:8765/mcp"
    }
  }
}
```

The agent has to run on the same PC as the app. If yours has its own way to add a server, choose **HTTP** (also called *Streamable HTTP*) and give it the address.

> [!WARNING]
> This app uses an unofficial WhatsApp library and may break WhatsApp's Terms of Service, which can get a number banned. Use a spare number, and don't send bulk or automated messages.

## Talk to your agent on WhatsApp

Tell your agent:

> Talk to me on WhatsApp.

It writes to the number you chose, and you answer from that phone like in any other chat. There is nothing to set up: the app tells every agent that connects how to do it. Say *stop* when you're done.

- **It hears you right away.** The app wakes the agent when you write, so it doesn't have to keep checking.
- **Swipe, edit, delete.** The agent sees which message you swiped on, can swipe on yours, and knows when you change or delete one.
- **It hears only you.** Messages from other people and from groups never reach it this way.
- **Keep three things running:** the PC, the app and the agent's session.
- **The chosen number has to be another WhatsApp account** than the one you linked, such as your own phone when the app has the spare number.

Whoever holds that phone can talk to your agent, so keep it locked, and say *stop* when you're done.

<details>
<summary><b>How it works, for scripts and agent builders</b></summary>

**The guide.** Every agent gets it when it connects, and can read it again with `get_guide`.

**A command that ends when you write.** It suits agents that are woken when a background command ends. It can wait for days, and connects again by itself if the app restarts. `after` is the number of the last message the agent has seen; `wait_for_message` with `seconds` 0 gives the first one.

```
curl.exe -sN --retry 99999 --retry-delay 5 --retry-all-errors "http://127.0.0.1:8765/listen?once=true&after=1798000000000"
```

**A command that keeps running.** Without `once`, the request stays open and prints one line of JSON for each message from the chosen number.

```
curl.exe -sN http://127.0.0.1:8765/listen
```

```json
{"listening_to":"+447700900123","whatsapp":"Connected","n":1798000000000}
{"n":1798000012345,"chat":"447700900123@s.whatsapp.net","id":"3EB0…","kind":"text","text":"hi"}
```

If you swiped on a message to answer it, or reacted to one, the line also has a `reply_to` with that message. If you edit or delete one, a line of kind `edited` or `deleted` comes with the `id` of that message, so the agent doesn't act on words you took back. Text you passed on from another chat has `"forwarded": true`.

It ends when the app closes. Start it before your agent says hello, and start it again with `?after=<last n>` to get what arrived in between. The app keeps the last 200 messages for this, also when it restarts.

**A tool that waits.** `wait_for_message` returns as soon as you write, or empty after `seconds` (50 unless told otherwise). Agents that can't watch a command call it again and again, passing on the `after` it returned.

</details>

## The app

<div align="center">
<img src="docs/pages.webp" width="900" alt="The main window, the settings, and choosing the one number your agent may message">
</div>

| Colour | Meaning | Click to |
|:--|:--|:--|
| 🟢&nbsp;Green | Connected, and your agent can use it | Turn it off (the phone stays linked) |
| 🟡&nbsp;Amber | Starting or connecting | Stop |
| 🔴&nbsp;Red | Off, not linked, or needs attention | Connect, or show the QR code |

- **The gear** opens the settings: the number, the MCP address, Start with Windows, updates, Unlink phone and Quit.
- **Closing the window** leaves the app running in the tray. To stop it, choose **Quit** in the settings or the tray menu.

### A new world every time

No landscape is drawn in advance. Each time the window opens, the app rolls a climate: how hot, wet, cold and volcanic it is, the season, and where the sun stands. The rock, plants, snow, light and the river's path follow from that, and the water is simulated live on top.

<div align="center">
<img src="docs/worlds.webp" width="900" alt="Eight windows with different landscapes and red, amber or green water: canyon, blossom, autumn, snow, meadow, red rock, frozen forest and dark stone">
</div>

## What your agent can do

| | Tools |
|:--|:--|
| **Guide** | `get_guide` |
| **Listen** | `wait_for_message` |
| **Read** | `get_status` `list_chats` `get_messages` `search_messages` `search_contacts` |
| **Send** | `send_text` `send_file` `send_location` `send_poll` `forward_message` |
| **Messages** | `react_to_message` `edit_message` `delete_message` `download_media` |
| **Chats** | `mark_chat_read` `archive_chat` `pin_chat` `mute_chat` `delete_chat` `send_typing` `set_presence` |
| **Contacts** | `check_whatsapp_numbers` `get_user_info` `block_contact` `get_blocklist` |
| **Groups** | `list_groups` `get_group_info` `get_group_invite_link` `leave_group` |
| **Profile** | `set_about` `set_display_name` |

### The one-number lock

Messages, files, locations, polls, reactions, edits, deletes for everyone, forwards and "typing…" only go to the number you chose, whatever your agent is asked. No tool can change it. The app asks for it every time you link a phone, and sending stays off until you choose one.

Reading isn't limited: your agent can read every chat the app has. The number is saved in `config.json`, so a program that can edit your files can change it there.

### Chat history

The app keeps its own history: what your phone syncs when you link it, plus everything that arrives afterwards. Older messages can't be fetched later.

## Your data

The app has no server of its own. It talks to WhatsApp, and to GitHub for updates. Your agent connects to it at an address only your PC can reach. What the agent reads through it goes to whichever AI service that agent uses.

Everything is stored in `%APPDATA%\WhatsAppMCP`:

| File | What it is |
|:--|:--|
| `session.db` | Your WhatsApp login. **Treat it like a password.** |
| `messages.db` | Chat history |
| `media\` | Downloaded files |
| `config.json` | Settings and the chosen number |
| `whatsapp-mcp.log` | Log |

**Unlink phone** in the settings logs the app out and deletes `session.db`.

<details>
<summary><h2>For developers</h2></summary>

**Build**

```
cargo build --release
```

The exe is `target\release\whatsapp-mcp.exe`. The window is drawn with [egui](https://github.com/emilk/egui), and the river is a shallow-water simulation in [`src/water.wgsl`](src/water.wgsl).

**Run a separate test copy**

Set `WHATSAPP_MCP_DATA_DIR` to an empty folder and put a `config.json` with another port in it. The copy gets its own login, history and settings.

```json
{ "port": 8766, "autostart": false }
```

**Publish an update**

Raise `version` in `Cargo.toml`, commit, and push a matching tag:

```
git tag v0.2.0
git push origin main v0.2.0
```

GitHub Actions tests, builds and publishes it, and installed copies pick it up within a day. If you fork this, set `UPDATE_REPO_OWNER` and `UPDATE_REPO_NAME` in [`src/config.rs`](src/config.rs) to your own public repo.

</details>

## Credits

Built on [whatsapp-rust](https://github.com/oxidezap/whatsapp-rust). Released under the [MIT license](LICENSE).

<sub>Not affiliated with WhatsApp or Meta. The WhatsApp logo is a trademark of Meta, taken from <a href="https://commons.wikimedia.org/wiki/File:WhatsApp.svg">Wikimedia Commons</a>.</sub>

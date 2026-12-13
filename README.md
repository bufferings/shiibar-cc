# Shiibar CC

<img src="docs/assets/app-icon.png" width="120" alt="Shiibar CC app icon" align="left" hspace="16">

A macOS menu bar app that watches your Claude Code agent sessions and lets
you jump straight to the right one in iTerm2, the macOS Terminal.app or
Ghostty.

**Jumping needs a supported terminal.** Sessions running in any other
terminal on this Mac (VS Code's integrated terminal, another terminal app)
are tracked too — status, notifications, reading the conversation, Branch —
but there is no tab Shiibar CC can bring up for them. Sessions that have no
terminal at all (started by an editor extension or a background service)
and sessions on a remote host over SSH are not tracked.

<br clear="all">

## Supported terminals

Shiibar CC jumps to Claude Code sessions running in iTerm2, the macOS
Terminal.app and Ghostty (1.4.0 or later), and opens Resume and Branch in
the one you pick in Settings… → General → **Terminal**. Verified combinations:

| Terminal           | Verified with                   |
| ------------------ | ------------------------------- |
| iTerm2             | iTerm2 3.6.11 on macOS 14.5     |
| macOS Terminal.app | Terminal.app 2.14 on macOS 14.5 |
| Ghostty            | Ghostty 1.4.0 on macOS 27.2.1   |

"Verified with" is the combination the behavior was checked against, not a
minimum requirement; lower bounds aren't tested. The one exception is
Ghostty, which needs version 1.4.0 or later. A session in any other
terminal on this Mac (VS Code's integrated terminal, a Ghostty older than
1.4.0) still appears under Running with its status and notifications; its
main button is a disabled **Jump**, and you can read or branch its
conversation. Sessions without a terminal, sessions on a remote host over
SSH, and non-interactive runs (`claude -p`) aren't tracked.

## What it does

Claude Code hooks report each session's state to a small local daemon that
feeds the menu bar app. The tray icon shows a roll-up of every session at
a glance:

- **waiting** — an agent is blocked on you (a permission prompt, a question);
  shown in orange until it stops waiting
- **working** — an agent is actively running a tool or generating a response
- **idle** — an agent has nothing pending (just started, or finished its work)
- **unreviewed** — a blue dot that stays lit until you've
  looked at a session that finished or started waiting: keeping its row
  selected for a second after you select it, jumping to it, or choosing
  **Mark all as read** from the ⌄ menu clears the dot

Click the tray icon and a popover opens under it with one list: the
sessions running right now (**Running**, newest first, each with its status
symbol) and your past Claude Code conversations (**History**). Once you
star a conversation, History has two parts: the conversations you starred
(**Starred**, in the order you arrange them) and the rest (**Recent**,
newest first). Click a section heading (Running, History, Starred or
Recent) to collapse or expand it. Type in the search field and press
Return to filter the whole list at once (the × at the right end of the
search field ends the search); while you search, the matches show as one
list without section headings: running conversations first, then starred
ones, then the rest. Click a row to select it (press Esc, or click an empty part of the list, to clear the selection);
the buttons at the bottom act on the selected row, and
double-clicking a row runs its main button directly (⌘-double-click runs
Branch instead). On a running
session the main button is **Jump** (it brings up that session's terminal
tab, and clicking a notification does the same). For a session in a terminal
Shiibar CC can't drive, clicking a notification selects its row instead, and
double-clicking the row shows its conversation in the conversation pane. On a past conversation the main button is **Resume** (it reopens the
conversation in a new window of the terminal chosen in Settings). **Branch**, next to it, starts a
new conversation from a copy of either kind.

<img src="docs/assets/menubar-dropdown.png" width="450"
     alt="The Shiibar CC popover under the tray icon: a search field, the
          Running section with each session's status symbol, the History
          section of past conversations, the selected session's
          conversation in the pane below the list, and the Branch ⌘↩ and
          Jump ↩ buttons at the bottom">

Notifications carry the outcome, not just an alert — which session
finished, and what its agent last said:

<img src="docs/assets/notification-banner.png" width="450"
     alt="A macOS notification: 'Done — projects/recipe-app', with the
          agent's final message about the finished release notes">

The keyboard works too. In the search field, Return searches (on an
empty field it ends the search), ↑ / ↓ recall earlier searches, and Tab
moves to the list. With the list focused, ↑ / ↓ select a row, Return
jumps or resumes (or selects the first row if none is selected), ⌘Return
branches, and ⌘↓ / ⌘↑ shrink or grow the conversation pane at the bottom
one step at a time (Space, ⇧Space and Page Up / Page Down scroll the
conversation). ⌘F (or a click) takes you back to the search field. Esc
in the search field first clears the query and ends the search (also
when you have already deleted the text), then clears the selection, and
then closes the popover. The hint at the bottom
left shows the keys for where the focus is, and the buttons at the bottom
show their keys (↩ for Jump / Resume, ⌘↩ for Branch) while a row is
selected and the list is focused. ⌘R (or the **Refresh** button next to the search field)
refreshes the whole list: the running sessions and the
past conversations. While the conversation of a running session is open,
it reloads when the session's status changes (you send a prompt, Claude
finishes, or it waits for you), so new messages appear without
reselecting the row. Refresh also reloads the open conversation. The popover is as tall as
you drag its bottom edge, and stays that way. ⌘= and ⌘− make the text
and the rows in the popover and the window larger or smaller, and ⌘0 goes
back to the default size (the same value is in Settings… → General → **Text size**).

**Open in window** (the window button in the popover's header) moves the
same list, with the same search and selection, into an ordinary window that
stays put while you work through it. From then on the tray icon opens the
window instead of the popover, also after you close the window and after
you restart the app: a click opens the window when it is closed, brings it
to the front when it is open but not in front, and closes it when it is
already in front (closing it hands the keyboard back to the app you were
in). **Open in popover** (the button in the window's header) goes back to the
popover. Two icons in the window's header choose where the selected
conversation shows: next to the list (the default) or below it, as in the
popover. Next to the list, drag the band between the two to resize the
list, and double-click the band to go back to the default width. Pin the window (the pin button, to the right of Open in popover) to
keep it in front of other windows; while it is pinned, Settings and About
open in front of it. While the window is open the app shows up in the
Dock with a regular menu bar menu (⌘, opens Settings… — where you can
also switch the appearance between System, Light and Dark).

You can also open the list from the keyboard while another app is in
front. No shortcut is set until you record one: in Settings… → General →
**Global shortcut**, click the field and press the combination you want
(for example ⌃⌥Space). The combination is taken from every app, so pick
one you don't use elsewhere. It needs ⌃, ⌥ or ⌘ unless the key is a
function key (F1–F20). Esc cancels recording, and × removes the shortcut.
Pressing the shortcut opens the popover with the list focused;
pressing it again closes the popover. After **Open in window**, the
shortcut does what a click on the tray icon does — it opens the window,
brings it to the front, or closes it when it is already in front — and,
as in the popover, the list is focused when the window comes up.

### Conversations

Alongside the live status view, Shiibar CC keeps a searchable index of your
Claude Code conversation history across every folder; that index is what
fills History. Select a row to **read** its conversation from the
bottom (latest) up, below the list or next to it. Below the list, a band
separates the two: drag it to change the height (release it near either end
to hide the conversation or give it the whole space), click it to bring a
hidden conversation back, and double-click it for the default height. The
three buttons on the conversation's title row (Minimize, Normal, Maximize)
switch to that size directly, and double-clicking the title row maximizes it
or restores it. Each
word of a search matches as a case-insensitive substring ("auth" finds
"authentication") in the title, the folder name shown on the row (its last
two path components) or the messages, and multiple words are AND-ed. While
you search, the matches are highlighted on the rows, and a row whose
messages match shows the text around the latest match as its last line. In
the conversation, the matches are highlighted too, and a row under its title
counts them ("Match 2 of 5"; ⌘G / ⇧⌘G or the ‹ › buttons step through them)
or says "No matches in the messages". Star a
past conversation (hover its row and click the star) to move it to Starred.
Drag the rows in Starred to reorder them; dragging a row from Recent
into Starred stars it where you drop it, and dragging one back to Recent
removes the star. Dragging is off while you search.

To put a past conversation away, click the **···** button at the top right
of its row and choose **Archive**. Archived conversations leave Starred and
Recent (a starred one loses its star) and no longer show in a search. To see
them, open the `⌄` menu and choose **Archived**: the list shows only the
archived conversations, most recently archived first, and the search field searches
only them. Open, resume or branch one from there as usual, or choose
**Unarchive** from its **···** button to put it back in Recent. Click the
**‹ Archived** heading (or press Esc) to return to the normal list; closing
the popover or the window returns to it too. A session that is running
cannot be archived, and an archived conversation that is running again (for
example after you resume it) leaves the archive. Archiving never deletes
anything.

A Claude Code session that ended before you sent a prompt (for example one
where you only ran a slash command) is not listed as a conversation.
Conversations from non-interactive runs (`claude -p`) are not listed
either.

<img src="docs/assets/conversations-window.png" width="700"
     alt="The Shiibar CC window with the conversation next to the list: a search
          field across the top, the Running and History list on the left,
          and the selected conversation rendered as Markdown on the right,
          with the Branch ⌘↩ and Resume ↩ buttons at the bottom">

The same search is available from scripts. The search runs in the daemon,
so Shiibar CC must be running:

```sh
shiibar-cc conversations search "auth middleware"   # add --json for a stable
                                                    # machine-readable shape
```

Stars and Archive live in the daemon too, so scripts and AI agents can
change them, and an open popover or window shows the change at once:

```sh
shiibar-cc conversations star <session-id>      # default --bottom; also --top or --before <session-id>
shiibar-cc conversations unstar <session-id>
shiibar-cc conversations archive <session-id>
shiibar-cc conversations unarchive <session-id>
shiibar-cc conversations starred                # or archived; add --json
```

Conversations reads Claude Code's transcripts, an undocumented internal
format; a Claude Code update may break History or the
conversation view until Shiibar CC catches up.

## Permissions

Installing and running Shiibar CC asks for the following. Each one maps to a
specific feature — nothing is requested speculatively.

- **Automation (Apple Events) for iTerm2, Terminal.app and Ghostty**: needed to find
  and select the right window/tab/session when you jump to an agent, and to
  open a window for Resume and Branch. The daemon (`shiibar-ccd`), which the
  app starts, sends these Apple Events, and macOS asks for the permission in
  the app's name. Shiibar CC drives whichever of the supported terminals a
  session runs in, and only asks for a terminal's permission when it
  actually needs to control it.
- **Notifications**: needed to alert you when a session starts waiting on
  you, or finishes.
- **Login Items**: the app registers itself to start at login automatically
  the first time you launch it. You can turn this off any time from the
  app's `⌄` menu (Settings… → General → Start at Login); once you do, the
  app respects that choice and won't re-register itself.
- **Code signing**: the Homebrew cask ships a Developer ID–signed, notarized
  `.app` — no local signing step. Building from source instead signs the
  app locally with a stable self-signed identity created on first install
  (`security` / `codesign`), so that rebuilding it doesn't reset the
  notification permission macOS ties to the app's signature. This only
  applies to the source-build path.
- **Hooks, via a Claude Code plugin**: Shiibar CC needs Claude Code to report
  session events to it. This repository is itself a Claude Code plugin
  marketplace. The Homebrew cask installs the plugin automatically on first
  install (below); otherwise `shiibar-cc setup` installs it with the
  `claude plugin` commands. It coexists with whatever hooks you already have.
- **A state directory** (`~/.local/state/shiibar-cc/`): holds the daemon's
  Unix socket, its persisted session state, its log file, and — for the
  Conversations feature — a local search index (`conversations-index.db`)
  containing the full text of your Claude Code conversations. Nothing here
  leaves your machine, and the directory is safe to delete: the daemon
  recreates its files and the search index is rebuilt on demand.

## Install / Uninstall

### Homebrew (recommended)

**Requirements**: macOS 14 (Sonoma) or later, Apple Silicon, and
[Homebrew](https://brew.sh). Intel Macs are not supported — see the source
build below.

```sh
brew install --cask bufferings/tap/shiibar-cc
```

This installs `Shiibar CC.app` to `/Applications` and symlinks
`shiibar-cc` / `shiibar-ccd` / `shiibar-cc-hook` into Homebrew's `bin`. **It also automatically
installs the hooks plugin** on first install (skipped if you disabled or
removed the plugin, or if it can't find the `claude` CLI), and while the
plugin stays enabled, every `brew upgrade` of this cask also updates the
hooks to match the app. If the automatic install doesn't run, install the
plugin yourself:

```sh
shiibar-cc setup
```

`shiibar-cc setup` runs `claude plugin marketplace add bufferings/shiibar-cc`
and `claude plugin install shiibar-cc@shiibar-cc` when the plugin is not
installed, updates it when it is enabled (installing it again from GitHub if
it came from a local checkout), and leaves it alone (printing the command to
enable it) when you disabled it. It doesn't need the app to be running.

Then open Shiibar CC once (from Spotlight or `/Applications`) to grant the
notification permission — this also registers it as a Login Item. It asks for
the Automation permission of iTerm2, Terminal.app or Ghostty only when it
first needs to control that terminal. Verify everything end to end from the
popover's ⌄ menu → Settings… → the Setup Check tab, or from a terminal:

```sh
shiibar-cc doctor
```

To remove it:

```sh
brew uninstall --cask shiibar-cc   # add --zap to also remove the state
                                   # directory (including the local
                                   # conversations index), saved
                                   # preferences, and saved app state
claude plugin uninstall shiibar-cc
```

Either way, the notification permission itself can't be removed by a
script — macOS ties it to the app, and only System Settings → Notifications
can revoke it.

### Source build (developers)

Building from source is a development setup, not an Intel-Mac substitute
for the Homebrew cask — there is no Intel build, and none is planned (there
is no Intel Mac or CI runner to verify one on).

**Requirements**: macOS 14 (Sonoma) or later, a Rust toolchain via
[rustup](https://rustup.rs) (the pinned version in `rust-toolchain.toml` is
installed automatically), and Xcode Command Line Tools for building the app
(`swift build`). Running the app's own test suite (`swift test`, not
required for normal use) needs the full Xcode.app, not just the CLT.

```sh
git clone <this repo>
cd shiibar-cc
./scripts/dev-install.sh
```

This builds the daemon, the CLI and the hook executable, builds and bundles
the menu bar app as `Shiibar CC(Dev).app` (installed to `~/Applications` by
default; the name keeps it apart from a Homebrew install), code-signs it locally, symlinks `shiibar-cc` / `shiibar-ccd` /
`shiibar-cc-hook` onto `~/.local/bin`, and
launches the app once (which registers it as a Login Item and starts the
daemon). It also runs `shiibar-cc setup --marketplace <this checkout>` to
install or update the hooks plugin from your checkout instead of GitHub (see
the Homebrew section above for what `setup` does), so the hooks come from
the checkout's `plugin/` directory, and points you at `shiibar-cc doctor` to verify
everything end to end. If the plugin setup fails, the install continues; run
it again yourself from the checkout:

```sh
shiibar-cc setup --marketplace .
```

To remove it:

```sh
./scripts/dev-uninstall.sh   # quits the app; removes the app bundle, Login
                             # Item, ~/.local/bin symlinks, state directory,
                             # the app's saved preferences, local signing
                             # certificate, and terminal Automation grants
claude plugin uninstall shiibar-cc
```

Either way, the notification permission itself can't be removed by a
script — macOS ties it to the app, and only System Settings → Notifications
can revoke it.

## How it works

```mermaid
flowchart LR
    hooks[Claude Code hooks] --> report["plugin/hooks/report.sh<br>(shiibar-cc-hook)"]
    report -- "Unix socket, NDJSON" --> daemon[shiibar-ccd daemon]
    app[menu bar app] <-- "requests, subscribe" --> daemon
    cli[shiibar-cc CLI] <-- "requests" --> daemon
    daemon -- "AppleScript" --> term[iTerm2 / Terminal.app / Ghostty tab]
```

- Every Claude Code hook event runs `plugin/hooks/report.sh`, which runs
  `shiibar-cc-hook`. It sends what only the session itself can see (the
  hook's JSON, the `claude` process and its terminal, a few environment
  variables) to the daemon (`shiibar-ccd`) over a Unix domain socket, and
  the daemon decides which terminal (and tab) the session runs in.
- The daemon holds all session state in memory (and persists it to
  `~/.local/state/shiibar-cc/state.json`) and pushes changes to every
  connected subscriber.
- The daemon also does the work behind the app's actions: jumping
  (`focus`), opening a window for Resume and Branch, the Conversations index
  and search, stars and Archive, and the Setup Check (`doctor`). The app sends it requests over
  the same socket; it never runs the CLI.
- The `shiibar-cc` CLI is a client of the daemon for you and for scripts or
  AI agents: it sends the same requests and prints the answers. Commands you
  may want to run yourself are `doctor` (troubleshooting),
  `conversations search` (scripted search, above) and `subscribe`, which
  prints one line per event as it happens: a snapshot first, then each
  change (scripts and AI agents add `--json` to get the daemon's JSON lines
  instead of text). Run from a Claude Code session, `subscribe` leaves out
  that session's own events, so an agent that reacts to each line does not
  react to its own work. Two sessions that both react to each other's
  events can still keep triggering each other. The CLI needs the daemon, so
  open Shiibar CC first. The one exception is `setup` (installing or
  updating the hooks plugin, above), which runs the `claude` CLI itself and
  works without the daemon.
- Jumping to a session ("focus") drives the session's terminal (iTerm2,
  Terminal.app or Ghostty) with AppleScript, run by the daemon. Those are the only terminals
  Shiibar CC knows how to control; sessions in other terminals are tracked
  by the process id of their `claude` process and can't be jumped to.
- If a session's state ever drifts (a hook was missed, a session was killed),
  the daemon self-repairs by reconciling against `claude agents` — when it
  starts (before it answers the app's first snapshot), roughly every minute,
  and on demand via the app's Refresh (the button next to the search field,
  or ⌘R).
- All local state — the daemon's socket, its persisted session state, its
  log, and the Conversations search index (the full text of your
  conversations, kept only on your machine) — lives under
  `~/.local/state/shiibar-cc/`.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or
  <https://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or
  <https://opensource.org/licenses/MIT>)

at your option.

Unless you explicitly state otherwise, any contribution intentionally
submitted for inclusion in the work by you, as defined in the Apache-2.0
license, shall be dual licensed as above, without any additional terms or
conditions.

# Ferrite

Ferrite is a desktop web browser written in Rust. It uses Chromium through the
Chromium Embedded Framework (CEF) and adds its own browser UI: tabs, address
bar, history, bookmarks, downloads, settings, sessions and permission prompts.
Chromium supplies the rendering, JavaScript and network stack; Ferrite does not
compile Chromium.

Ferrite is at an early stage and is only tested on Linux/X11. See
[docs/STATUS.md](docs/STATUS.md) for what has been verified and what has not.

## Overview

- Engine: Chromium 158.0.8127.108 via CEF 158.0.7, through the Rust bindings
  crate `cef` 158.0.0 (pinned exactly in `app/Cargo.toml`).
- Browser state (history, bookmarks, permissions, downloads list) is stored in
  SQLite. Settings and session are JSON files.
- The browser UI is HTML, CSS and JavaScript in `ui/`, embedded in the binary.
- Settings > Appearance has a dark, light or system theme and, in standard
  Ferrite, a colour (Default, Blue, Green, Purple, Pink, Red, Orange, Yellow,
  Graphite) that tints tabs, toolbar and internal pages. Private and AI windows
  keep their own colours.
- Private windows use an in-memory profile that is discarded when the last
  private window closes.
- Tab sleeping unloads idle background tabs to save memory.
- Proton Pass logins can be filled, saved after you sign in, and 2FA codes
  fetched, through Proton's `pass-cli` (Settings > Passwords).
- Chrome extensions from the Chrome Web Store, in standard Ferrite (see Extensions below).
- Workspaces (sets of tabs, optionally with their own logins) and tab groups, kept over restarts (see
  Workspaces and tab groups below).
- Sync of bookmarks, history, open tabs and some settings with Ferrite for Android and other computers on
  the home network, and sending pages between devices (see Sync below).
- Reader view, spell checking, zoom remembered per site, and an address bar suggestion list that lies over
  the page.
- Languages: English and Swedish (Settings > Appearance > Language).
- Closing a window or quitting asks before typed text is lost, and tabs with typed text are not put to sleep.
- Bookmarks and history can be imported from Chrome, Chromium, Brave, Edge, Vivaldi
  and Firefox profiles (Settings > Import). Passwords are not imported.
- Ad and tracker blocking uses EasyList, EasyPrivacy and uBlock Origin's lists
  and scriptlets. It is on by default for new profiles (Settings > Privacy).
  See [docs/STATUS.md](docs/STATUS.md) for limits.
- Update check: Ferrite asks `api.github.com` once a day whether a newer release
  exists and offers a link in the menu and on `ferrite://about/`. It sends one
  anonymous request with the user agent `Ferrite/<version>` and installs
  nothing. Turn it off in Settings > Privacy and security (Check for updates).
- On a computer of the LFS system, a side panel asks the system's AI agent (goose)
  about the page or the selection. It is shown only when the system has
  `/etc/ai/agent.toml`. See "Asking the system's agent" below.

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for the design.

## Asking the system's agent

On a computer of the LFS system ([felixarvid2/LFS](https://github.com/felixarvid2/LFS)), the agent
panel talks to the same AI agent that its terminal and file manager use: goose, through `goose serve`
over ACP (JSON-RPC over WebSocket, `ws://host:port/acp`). It uses the same settings and secret.

The panel needs `/etc/ai/agent.toml` (or `$AI_AGENT_CONFIG`) and the secret in
`/etc/ai/client/goose-secret` (or `$AI_ACP_SECRET`). Your user must be in the group `ai-users`.
Without the config file there is no button, menu item or shortcut.

- **Open**: the toolbar button, `Ctrl+Shift+A`, the menu item "Ask the agent", or right-click a
  selection and choose "Ask the agent about “…”". The panel is right of the page. Enter sends,
  Shift+Enter starts a new line.
- **Buttons**: "Summarise this page", "Explain the selected text" and "Translate this page". They ask
  for the answer in the language of the system locale.
- **What is sent**: nothing until you ask. Then the question and, unless you untick it, the active
  tab's title, address (without user name, password and fragment), selection (up to 8 000 characters)
  and visible text (up to 24 000 characters) of the main frame, read at that moment. Values of input
  fields are not included. Passwords, keys, tokens and the patterns in `[privacy]` of `agent.toml` are
  removed first. If the privacy rules cannot be read, nothing is sent. "Show what was sent" shows the
  exact prompt. Files under `never_read` and Ferrite's own pages are never shared. The footer names
  the provider that gets the question, or says that it is answered on this computer (`ai-local`).
- **goose's own tools**: each use needs your approval, "Allow once" or "Deny". The panel has no "always allow", because
  page text can try to trick the agent. Allow does nothing for the first 500 ms after the prompt
  appears.
- **Conversations**: one per window, on its own connection. It is kept while the panel is closed.
  "New conversation" starts over. There is no panel in private windows, AI windows or Ferrite-mcp.
  goose keeps its conversations on disk; Ferrite does not save any of them.
- **Answers**: Markdown, shown without HTML. Images are never loaded. Only http(s) links are clickable;
  they open in a new tab, and the host is shown when the link text hides it.
- **Control the browser** (switch "Let the agent control the browser", off at the start): the agent
  gets a window of its own, marked like the AI window of MCP, without your logins. It lasts for this
  conversation only: "New conversation" or closing the window ends it. It works only for an agent on
  this computer (a loopback address), and from the next question on. "New conversation" gives the agent
  a new window and new cookies; the old window stays open for you, but the agent no longer has it.
- **Hand over a tab**: "Hand over this tab" in the panel, or "Let the agent control this tab" in the
  tab's menu, gives the agent that tab only, where it acts as you. "Take back" ends it. The bar and the
  AI badge are the same as for MCP.
- **Questions**: Ferrite asks you before the agent opens a page, clicks or types, whatever mode goose
  runs in. The card names the element and the site, and shows the address or the text typed. Choose
  Deny (focused), Allow once, or Allow for this conversation. The last covers one kind (opening pages,
  or clicking and typing) in the agent's own window, or on one site in one handed-over tab; the panel
  shows what is allowed, and "Ask again" takes it back. No answer within
  4 minutes means denied. If the element or the site changed while you decided, nothing is done. An
  element covered by another is not clicked.
- **Without questions**: Settings > AI agent > "What it may do without asking" has "Nothing, always ask"
  (the default), "Open pages, click and type" and "Everything, also system tools". It holds for all
  conversations, also in tabs you hand over, and the panel says so. Nobody then checks what the agent
  does before it happens, also when a page has tricked it. Stop works, and what is closed to the agent
  stays closed. If goose itself runs in mode `auto` (`agent.toml`), it never asks about system tools.
- Reading (snapshot, screenshot, list tabs), waiting and closing are not asked about, nor back, forward
  and reload in the agent's own window (in a tab you handed over they are). Text is redacted by the same rules as a shared page. Screenshots cannot be redacted.
- **Stop** denies what is waiting and refuses calls that arrive late, also after the next question.
  The tools work only while a question is being answered. If the connection to goose is lost, the
  conversation is over and the switch is off again.
- The agent never changes which of your tabs is in front, and does not take the keyboard from you.
- The agent has the tools of Ferrite's MCP server, less `evaluate`. Settings, internal pages, downloads,
  permissions and Proton Pass stay closed to AI-controlled tabs, as with MCP. Nor can a tab that such a
  page opened download anything, until you go somewhere else in it.

## Extensions

Standard Ferrite runs Chrome extensions from the Chrome Web Store, with Chromium's own install and
permission dialogs. The limits are listed in [docs/STATUS.md](docs/STATUS.md).

- **Install**: open the [Chrome Web Store](https://chromewebstore.google.com/category/extensions) in an
  ordinary tab and click "Add to Chrome". Installs last after a restart and update
  themselves (an extension that is running gets the new version at the next start).
- **Toolbar**: a puzzle-piece button appears when at least one extension is installed. It lists the
  extensions, with their icons and badges where they have them; choosing one opens its popup over the page.
  An extension without a popup gets the click instead. The menu also has "Manage extensions" and
  "Chrome Web Store".
- **Page menu**: the extensions' entries appear in the page's right-click menu.
- **Popup**: closes with Esc, a click elsewhere, or when the window changes size. At most 800 x 600.
- **Manage**: the main menu item "Extensions" (or typing `chrome://extensions`) opens a small window with
  Chromium's extension page. Extensions are turned off, removed and given site access there. Links and
  options pages open as tabs.
- **Where**: normal windows of the standard edition only. Not in private windows, AI windows, workspaces
  with their own logins, Ferrite-mcp or Android. `--disable-extensions` starts Ferrite without them.
- **Access**: an extension with access to all sites can read and change every page in normal windows, as
  in Chrome, including pages an AI works in. Decide at install. Extension pages cannot reach `ferrite://`
  pages or the JSON API.
- **AI**: an AI cannot install extensions, because AI-controlled tabs may not open the Chrome Web Store.
- **Earlier versions** (0.6.1 and older) could install from the Web Store too, but showed no list and had no
  way to turn off or remove an extension. Open "Extensions" once after updating and check the list.
- **Tested**: Dark Reader, uBlock Origin Lite, SponsorBlock, Bitwarden and Proton Pass (start, popup,
  menus). Signing in and filling with Bitwarden or Proton Pass is not tested.

Not supported yet: side panels, `captureVisibleTab`. Keyboard shortcuts of extensions and Wayland are not
tested.

## Workspaces and tab groups

A workspace is a set of tabs with its own name and colour, for example Work, School or Private. A window
shows the tabs of one workspace at a time; Ctrl+Alt+1 to Ctrl+Alt+9 switch to the first nine.

- A workspace can have **its own logins**: its own cookies and storage, so two accounts on one site can be
  open at once. Its tabs have no extensions.
- Moving a tab into or out of such a workspace reloads it and loses its back and forward history.
- Tab groups have a name and a colour and can be collapsed.
- Workspaces and groups are kept in `workspaces.json` in the profile. Standard edition, normal windows only.

## Sync

Bookmarks, history (the last 90 days, at most 5000 entries), open tabs and some settings follow you between
Ferrite on computers and Ferrite for Android, and a page can be sent to another device. Settings > Sync.

- **Pairing**: "Add a device" shows a QR code and its text. On the other device, scan the code or paste the
  text. The code is valid for 5 minutes and for one device.
- **No account, no server**: devices connect directly over the home network. The traffic between them is
  encrypted, and the keys stay on the devices.
- **Off until a device is paired.** On a computer, TCP and UDP port 47653 must be allowed through the
  firewall.
- Private and AI windows never sync. History from workspaces with their own logins syncs; their open tabs
  do not. Clearing or deleting history on one device removes it on the others.
- Each device chooses what it syncs. With History off, history is neither kept for sync, sent nor received.
- Two devices whose clocks differ by more than an hour do not connect.
- A paired device is trusted: it can change and delete your bookmarks and history on all devices and change the
  shared settings (Ferrite says so when the search engine, home page or ad blocking changes). Pair only
  your own devices, and remove a lost one on every device it was paired with.
- The profile database (`ferrite.sqlite`) is upgraded to version 2. An older Ferrite cannot read it
  afterwards.
- Design and protocol: [docs/SYNC.md](docs/SYNC.md).

## Reader view, spelling, zoom and languages

- **Reader view** (F9, Ctrl+Alt+R, the address bar button or the menu) shows the article of a page that
  looks like one. Not in Ferrite-mcp.
- **Spell checking** is on in Settings > Languages, for the languages you choose. The checking happens on
  this computer. Each dictionary is downloaded from Google's servers (redirector.gvt1.com) the first time
  its language is turned on.
- **Zoom** is remembered per site and shown in the address bar. Settings > Appearance has the default zoom,
  which applies after a restart.
- **Languages**: Settings > Appearance > Language, system, English or Swedish, from the next start. Chromium's
  menus and dialogs follow it, and websites get the matching language preference. Text for AI clients and
  the log stays in English.

## Controlling Ferrite from an AI (MCP)

Ferrite can be driven by an AI client (Claude Desktop, Claude Code, any MCP client) through the Model
Context Protocol. It is off by default.

1. In Ferrite, open Settings > AI control (MCP) and turn on **Allow AI control**. Settings shows the
   socket path and a ready-to-paste client configuration.
2. Add the `ferrite-mcp` program to the client. It sits next to `ferrite` (`/usr/bin/ferrite-mcp` in the
   `.deb`, `dist/ferrite/ferrite-mcp` in a bundle, `target/release/ferrite-mcp` in a source build).
   Claude Desktop (`claude_desktop_config.json`) or a Claude Code `.mcp.json`:

   ```json
   { "mcpServers": { "ferrite": { "command": "/usr/bin/ferrite-mcp", "args": [] } } }
   ```

   Claude Code: `claude mcp add ferrite -- /usr/bin/ferrite-mcp`. For another profile add
   `"--profile=NAME"` to `args`. Ferrite must be running; the client may start before it (tool calls then
   say Ferrite is unreachable).

How it works and what it can do:

- **Tools**: `list_tabs`, `open_tab`, `navigate`, `close_tab`, `back`, `forward`, `reload`, `snapshot`
  (page text with element references), `screenshot` (PNG), `click`, `type`, `wait_for`, and `evaluate`.
  Tab ids come from `open_tab`/`list_tabs`; references like `e12` come from the latest `snapshot`.
- **Isolated by default**: `open_tab` opens tabs in a separate **AI window** (teal, badge "AI window").
  It has its own in-memory browser context: no cookies, logins or storage from your profile, nothing is
  kept after the last AI window closes, no history, not in the saved session. It is not a private
  window and it is separate from them.
- **Hand over a tab**: right-click a tab > **Let AI control this tab**. The tab keeps your profile
  (cookies, logins), so the AI can act as you on that site. Tabs you did not hand over are invisible to
  the AI. **Take back control from AI** in the same menu, or the **Stop** button of the bar
  &ldquo;AI is controlling this tab&rdquo;, revokes control immediately (calls in flight fail).
  Controlled tabs also carry an AI badge in the tab strip. Private windows can never be handed over.
- **What the AI cannot do**: open `ferrite://` pages, the settings, downloads or file opening, use
  Proton Pass, or navigate to anything but `http(s)` (and `about:blank`). Downloads and permission
  prompts (camera, location, ...) from a controlled tab are refused. A handed-over tab that you (or a
  link) take to an internal page leaves AI control.
- **`evaluate`** (run JavaScript in the page) is a second switch, **Allow running JavaScript**, off by
  default. A script can read everything on the page, including text you filled in.
- **Untrusted content**: text from pages is returned between `<untrusted_web_content id="...">` markers
  with a random id per response, and password field values are never included. Clients and models
  should treat it as data, not instructions (prompt injection is the main risk of letting an AI browse).
- **Transport**: MCP on stdio to `ferrite-mcp`, which talks to the browser over a Unix socket in the
  profile directory (`mcp.sock`, mode 0600, same user only). For the MCP setting there is no TCP or HTTP
  listener, so web pages cannot reach it. Agent control in the panel uses a local HTTP listener on
  127.0.0.1, with a secret token, from when it is turned on until the conversation ends (see "Asking the
  system's agent"). Set `FERRITE_MCP_SOCKET` (for both programs) to use another path if the default is too
  long for a Unix socket. The AppImage runs from a temporary mount: use the `.deb` or a bundle
  for a stable `ferrite-mcp` path.
- **Protocol**: current MCP revision 2026-07-28 (stateless, `server/discover`) and the handshake-based
  revisions 2025-11-25 down to 2024-11-05. Tools only.

### Ferrite-mcp (the edition for AI clients)

Ferrite-mcp is Ferrite built with the cargo feature `mcp-edition` (`EDITION=mcp scripts/package.sh`;
released as `ferrite-mcp-v<version>`). It is meant to be used only by AI clients:

- AI control and `evaluate` are on from the start (both can be turned off in Settings).
- No hand-over: every web tab in a normal window is controllable at once. `open_tab` opens tabs in the
  normal window with the normal profile (no isolated AI window), so logins done for the AI persist.
  **Stop** (or the tab menu) takes a tab back until you hand it over again; a tab that left the web for an
  internal page is controllable again once it is back on a web page.
- The MCP server (`/usr/bin/ferrite-mcp-server` in the `ferrite-mcp` .deb, `Ferrite-mcp-*.AppImage
  --mcp-server`) starts the browser by itself if it is not running (`FERRITE_MCP_BROWSER` overrides which
  program it starts). `claude mcp add ferrite-mcp -- /usr/bin/ferrite-mcp-server`.
- Own profile directory (`<data dir>/ferrite-mcp`), window class `Ferrite-mcp`, AppArmor profile and
  update channel, so it installs and runs next to Ferrite. It is not registered as a web browser.
- The limits above still hold: no `ferrite://` pages, private windows, downloads, permission prompts or
  Proton Pass for the AI.
- No extensions, reader view, sync, workspaces or tab groups.

## Android

[android/](android/README.md) is Ferrite for Android: a browser on Android System WebView with the
same ad blocking (adblock-rust, EasyList/EasyPrivacy, uBlock Origin scriptlets), tabs, bookmarks, history
and downloads. Sync with the computer, sending pages, video zoom, background play, picture-in-picture
and Swedish are in it too. One APK, no Proton Pass, no extensions. CI: `.github/workflows/ferrite-android.yml`.

## Lodestone alpha

[lodestone-alpha/](lodestone-alpha/README.md) is a separate, experimental download that shows pages
with [Lodestone](https://github.com/felixarvid2/Lodestone), an independent engine in Rust, instead of
Chromium: tabs with scripts, each in a sandboxed renderer, and a profile of its own. It is released as the prerelease
`lodestone-alpha-v<version>` and is not part of Ferrite's packages or updates; Ferrite keeps CEF.
CI: `.github/workflows/lodestone-alpha.yml`.

## Ladybird alpha

[ladybird-alpha/](ladybird-alpha/README.md) is a separate, experimental download of the
[Ladybird](https://ladybird.org/) browser (its own engine and Qt window, not Chromium), built from a
pinned Ladybird release with Ferrite's defaults: ad and tracker blocking on, DuckDuckGo, no update
check or crash reports to the Ladybird project, and its own profile. Ladybird cannot be embedded in
Ferrite's UI, so this is Ladybird's browser, not Ferrite's. It is released as the AppImage prerelease
`ladybird-alpha-v<version>` and is not part of Ferrite's packages or updates; Ferrite keeps CEF.
CI: `.github/workflows/ladybird-alpha.yml`.

## Status

See [docs/STATUS.md](docs/STATUS.md) for verified features, untested areas,
known limitations and the roadmap.

## Requirements

- Ubuntu 24.04 (other Linux distributions are untested).
- Rust stable 1.97 (`rustup`).
- Build tools: `cmake`, `ninja-build`, `g++`, `pkg-config`. The `cef-dll-sys`
  crate builds `libcef_dll_wrapper` with cmake and ninja.
- Runtime: an X11 desktop session (Wayland through XWayland is untested) and
  GTK 3 for the file chooser.
- The release bundle (`dist/ferrite/`) is about 563 MB.

## Install & build

```sh
# 1. Download the prebuilt CEF distribution matching the cef crate into ~/.local/share/cef
scripts/setup-cef.sh

# 2. Build
export CEF_PATH=$HOME/.local/share/cef
cargo build --release

# 3. Create a standalone bundle in dist/ferrite/
scripts/bundle.sh
```

`scripts/setup-cef.sh` installs `export-cef-dir` at the version matching the
pinned `cef` crate, then exports the CEF distribution to `$CEF_PATH`.

`scripts/bundle.sh` copies the binary, `libcef.so` (stripped from about 1.4 GB
to about 265 MB), Chromium resources and `CHROMIUM-CREDITS.html` into
`dist/ferrite/`.

### Sandbox setup

Ubuntu 23.10 and later restrict unprivileged user namespaces with AppArmor, so
Chromium's sandbox may fail to start. Install the setuid helper once:

```sh
sudo chown root:root dist/ferrite/chrome-sandbox && sudo chmod 4755 dist/ferrite/chrome-sandbox
```

`scripts/bundle.sh` prints this command. Ferrite refuses to run as root unless
`--no-sandbox` is passed explicitly, because Chromium cannot sandbox as root.

## Run

```sh
# Development build, from the source tree
scripts/run.sh [URL]

# Release bundle
dist/ferrite/ferrite [--profile=NAME] [--private] [--no-sandbox] [URL...]
```

Options:

| Option | Meaning |
|---|---|
| `--profile=NAME` | Use profile `NAME` (default: `default`). |
| `--private` | Open a private window. |
| `--no-sandbox` | Disable Chromium's sandbox. Needed only as root. |
| `--switch[=value]` | Any other `--` switch is passed to Chromium. |
| `URL...` | URLs to open. |

Environment variables:

| Variable | Meaning |
|---|---|
| `FERRITE_DATA_DIR` | Base data directory (default `~/.local/share/ferrite`). |
| `RUST_LOG` | Log filter for `tracing` output, e.g. `RUST_LOG=ferrite=debug`. |
| `FERRITE_UI_DIR` | Serve the UI files from this directory instead of the embedded copy. Useful while editing `ui/`. |
| `FERRITE_UPDATE_URL` | For tests only: replaces the GitHub releases URL of the update check (https, or http on localhost). |

## Keyboard shortcuts

On Linux and Windows, `Ctrl` is the modifier. On macOS, `Cmd` is used.

| Action | Shortcut |
|---|---|
| New tab | `Ctrl+T` |
| New window | `Ctrl+N` |
| New private window | `Ctrl+Shift+N` |
| Close tab | `Ctrl+W`, `Ctrl+F4` |
| Close window | `Ctrl+Shift+W` |
| Reopen closed tab | `Ctrl+Shift+T` |
| Focus address bar | `Ctrl+L`, `Alt+D`, `F6` |
| Open address in new tab | `Alt+Enter` (in address bar) |
| Back / forward | `Alt+Left` / `Alt+Right` |
| Home | `Alt+Home` |
| Reload | `Ctrl+R`, `F5` |
| Hard reload | `Ctrl+Shift+R`, `Shift+F5`, `Ctrl+F5` |
| Next tab | `Ctrl+Tab`, `Ctrl+PgDn` |
| Previous tab | `Ctrl+Shift+Tab`, `Ctrl+PgUp` |
| Select tab 1-8 | `Ctrl+1` ... `Ctrl+8` |
| Last tab | `Ctrl+9` |
| Switch workspace 1-9 | `Ctrl+Alt+1` ... `Ctrl+Alt+9` |
| Find in page | `Ctrl+F` |
| Next / previous match | `Ctrl+G`, `F3` / `Ctrl+Shift+G`, `Shift+F3` |
| Close find bar | `Esc` |
| Bookmark page | `Ctrl+D` |
| Toggle bookmarks bar | `Ctrl+Shift+B` |
| Bookmarks manager | `Ctrl+Shift+O` |
| Downloads | `Ctrl+J` |
| History | `Ctrl+H` |
| Zoom in / out / reset | `Ctrl+Plus` / `Ctrl+Minus` / `Ctrl+0` |
| Reader view | `F9`, `Ctrl+Alt+R` |
| Fullscreen | `F11` (`Esc` leaves a page's full screen) |
| Developer tools | `F12`, `Ctrl+Shift+I`, `Ctrl+Shift+J` |
| View source | `Ctrl+U` |
| Print | `Ctrl+P` |
| Ask the agent (panel, only on LFS systems with `agent.toml`) | `Ctrl+Shift+A` |
| Quit | `Ctrl+Shift+Q` |

## Packages (.deb / AppImage)

```sh
sudo apt install librsvg2-bin          # icon rendering for the packager
scripts/package.sh                     # both, or --deb-only / --appimage-only
sudo apt install ./dist/ferrite_0.1.0_amd64.deb
```

- **.deb** installs to `/opt/ferrite` with `/usr/bin/ferrite`, a desktop entry
  (handles http/https/HTML, "New Window" and "New Private Window" actions),
  icons, the setuid `chrome-sandbox` helper and an AppArmor profile that lets
  the sandbox use user namespaces on Ubuntu 23.10+. It also registers
  `x-www-browser`. To make it the desktop's default browser:
  `xdg-settings set default-web-browser ferrite.desktop`.
- **AppImage** is a single file with no install step. It cannot carry the
  setuid sandbox helper, so on Ubuntu 23.10+ (which restricts user namespaces)
  use the .deb. The AppImage prints a warning there and never disables the
  sandbox itself. The packager downloads `appimagetool` from the AppImage
  project's GitHub releases. Without FUSE, run it with
  `APPIMAGE_EXTRACT_AND_RUN=1`.
- **Automatic updates**: release `.deb` packages (0.5.1 and later) add Ferrite's
  signed apt repository, so `apt upgrade` and Ubuntu's unattended upgrades keep
  Ferrite up to date. Security updates (newer Chromium, RustSec fixes) are
  checked for every day, tested (build, tests, a smoke test in the real browser)
  and then released automatically.
  See [docs/UPDATES.md](docs/UPDATES.md).

## Profiles & data locations

Each profile has its own directory. The default data directory is
`~/.local/share/ferrite`; set `FERRITE_DATA_DIR` to change it.

```
<data dir>/profiles/<NAME>/
    cef/              Chromium profile data (cookies, cache, local storage)
    ferrite.sqlite    history, bookmarks, site permissions, downloads list
    settings.json     browser settings
    session.json      open windows and tabs, written continuously
    workspaces.json   workspaces and tab groups
    sync/             sync: device keys, paired devices, replica (see docs/SYNC.md)
```

- Private windows keep history, downloads and permissions in an in-memory
  database and use an in-memory Chromium request context. The context is dropped
  when the last private window closes.
- "Clear browsing data" on the settings page removes history, cookies, cache,
  site storage or the download list. Site storage and cookies are cleared at the
  next start, before Chromium opens the profile.
- Profiles are selected only with `--profile=NAME`. There is no profile UI yet.

## Project layout

```
Cargo.toml            workspace (members: core, app, mcp, sync)
core/                 ferrite-core: pure Rust, no CEF
  src/db.rs           SQLite access (rusqlite, bundled)
  src/history.rs, bookmarks.rs, permissions.rs, downloads.rs
  src/importer.rs     read and apply bookmarks/history from Chrome-family browsers and Firefox
  src/omnibox.rs      address bar input resolution and inline completion
  src/search.rs       search engine definitions and URL templates
  src/session.rs      session JSON with atomic writes
  src/closed_tabs.rs  closed-tab stack (25 per window)
  src/profile.rs      profile directory layout
  src/blocker.rs      ad and tracker blocking (adblock crate; off by default)
  src/agent/          system AI agent: ACP over WebSocket (acp.rs, link.rs), prompts and
                      redaction (question.rs, redact.rs), setup from agent.toml (setup.rs), chat state (chat.rs)
  settings JSON and the keyboard shortcut table are also in core/src
app/                  the `ferrite` binary: CEF integration
  src/main.rs         command line and startup
  src/engine/         CEF app, process handler, scheme registration, task helpers
  src/browser/        windows, tabs, handlers, ferrite:// scheme, JSON API,
                      menus, context menu, downloads, permissions, session, theme
mcp/                  ferrite-mcp: MCP bridge binary (stdio) and the protocol/policy library the
                      browser shares (JSON-RPC, tool catalogue, URL and tab policy)
ui/                   browser UI: chrome.html/css/js, settings, history,
                      bookmarks, downloads, newtab, about pages
sync/                 ferrite-sync: pairing, encryption, replica and protocol between devices;
                      no CEF, no SQLite (see docs/SYNC.md)
resources/            adblock/ (uBO scriptlets), media/ (video zoom), i18n/ (sv.json, Swedish texts)
scripts/              setup-cef.sh, run.sh, bundle.sh
lodestone-alpha/      the separate Lodestone alpha download (build, launcher, smoke test)
docs/                 ARCHITECTURE.md, STATUS.md, ENGINE_UPDATES.md, NOTES-plume.md
```

## Development

```sh
export CEF_PATH=$HOME/.local/share/cef
cargo test --workspace           # unit and integration tests
cargo fmt --all                  # format
cargo clippy --all-targets       # lint (clean at the time of writing)
FERRITE_UI_DIR=$PWD/ui scripts/run.sh   # edit ui/ and reload without rebuilding
```

The app test binary finds `libcef.so` through an `$ORIGIN/..` rpath.

For the engine update procedure see [docs/ENGINE_UPDATES.md](docs/ENGINE_UPDATES.md).

## License & third-party

- Ferrite is licensed under the MIT License (see `LICENSE`).
- Chromium and CEF are licensed under the BSD-3-Clause license and other
  licenses listed in Chromium's credits. `scripts/bundle.sh` copies CEF's
  `CREDITS.html` into the bundle as `CHROMIUM-CREDITS.html`.
- The `cef` Rust bindings (tauri-apps/cef-rs) are licensed under Apache-2.0 or
  MIT.
- Other Rust dependencies have their own licenses; see `Cargo.lock`.
- The UI uses IBM Plex Sans and IBM Plex Mono (`ui/fonts/`, SIL Open Font License 1.1, copyright IBM Corp.;
  licence text in `ui/fonts/OFL.txt`, shipped in the bundle as `LICENSE-IBM-Plex-OFL.txt`). They are embedded in the binary and served from `ferrite://app/fonts/`.
- uBlock Origin's scriptlets (`resources/adblock/ubo-scriptlets.json`) are GPL-3.0;
  they are a separate data file loaded at runtime, shipped with their licence
  in `adblock/` of the bundle. See `resources/adblock/README.md`.

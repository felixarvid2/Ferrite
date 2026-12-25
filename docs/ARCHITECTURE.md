# Architecture

Ferrite is a Cargo workspace with three crates:

- `core` (`ferrite-core`): pure Rust, no CEF. Storage, omnibox logic, settings,
  sessions, shortcuts. It can be tested without a browser engine.
- `app` (binary `ferrite`): CEF integration, windows, tabs, handlers and the
  UI bridge.
- `mcp` (`ferrite-mcp`, library `ferrite_mcp`): the MCP bridge binary that AI
  clients launch, plus the protocol and policy code the browser shares with it.
  No CEF, no async runtime.

The browser UI is HTML, CSS and JavaScript in `ui/`. It is embedded into the
binary with `include_bytes` (`app/src/browser/assets.rs`). Setting
`FERRITE_UI_DIR` serves the files from disk instead.

## Engine

- Chromium 158.0.8127.108 through CEF 158.0.7 (a newer build of the CEF branch
  than the crate's 158.0.6, same API; `scripts/cef-version.sh`). The CEF minimal prebuilt
  distribution is downloaded from the Spotify CDN; Chromium is never compiled
  locally.
- Rust bindings: crate `cef` 158.0.0 (tauri-apps/cef-rs), pinned exactly in
  `app/Cargo.toml`. The bindings are generated from the CEF headers.
- Rust stable 1.97.
- Storage: rusqlite with the bundled SQLite.

## Views and windows

Each window is a CEF Views window with a vertical BoxLayout:

1. Top: a privileged BrowserView for `ferrite://app/chrome.html`. It contains
   the tab strip, toolbar, address bar (its suggestion list is a view of its own over the page, see Suggestions), bookmarks bar,
   find bar, permission prompt bar, crash bar and toasts. The page reports its
   own height with a ResizeObserver, and Rust resizes the strip to match.
2. Below: a content Panel with a FillLayout. It holds one BrowserView per tab.
   Only the active tab's view is visible.

All browser views use the CEF Alloy runtime style.

### Why Alloy and not Chrome style

CEF refuses to add more than one Chrome-style BrowserView to a window ("Cannot
add multiple Chrome style BrowserViews",
`libcef/browser/views/browser_view_impl.cc:321`). A Chrome-style view is
therefore not usable for the tab content, and the window would have only one
tab. Alloy uses the same Blink, V8 and network stack, so web content behaves
the same. The features that Alloy does not provide are implemented in Ferrite:

- Context menu entries: open link in new tab, window or private window; save
  link; copy link address (through the `arboard` clipboard crate); open, save
  and copy image; search selection; Inspect.
- Permission prompts (UI).
- Popup windows.

JavaScript dialogs (alert, confirm, prompt) and the file chooser (GTK) come from
CEF and were verified to work.

Trade-offs of Alloy: Chrome extensions need Ferrite's own toolbar menu, popups and active-tab answers (see below), no Chrome password manager or
autofill UI, no Chrome print preview (the system print dialog is used).

### Chrome extensions

Chromium installs, runs and updates the extensions, and shows its own permission dialogs. Ferrite adds
what a Chrome window would have. The code is `app/src/browser/extensions.rs` (see its header comment),
`app/src/browser/extension_shim.js` and `core/src/extensions.rs`.

- **The list** is read from Chromium's `extensions.settings` preference and the extensions' manifests
  (`core/src/extensions.rs`). It feeds the toolbar menu.
- **The popup** is a browser of its own, above the page, that loads the extension's popup page. Alloy tabs
  are in no Chrome window, so Chromium answers "no tab" when an extension asks for the active one.
  `extension_shim.js` answers instead, in the popup and, while it is open, in the extension's service
  worker. The shim is attached over DevTools: the popup first loads the extension's manifest, attaches to
  the worker, and then loads the real page.
- **The tab id**: CEF's browser id is not the extension tab id. `find_tab` mutes the tab for a moment and
  takes the id of the tab that became muted. Ferrite's own pages are reported as `about:blank`.
- **Windows made by Chromium** (an extension's `windows.create` or `openOptionsPage`, uninstall pages) arrive
  through `BrowserProcessHandler::default_client` and become tabs.
- **The window "Extensions"** (`open_manager`) shows Chromium's `chrome://extensions`, where extensions are
  turned off, removed and given site access. It is a window of its own, because it needs a Chrome-style
  view (see "Why Alloy"). It can show nothing else: new windows, files and DevTools shortcuts are filtered.

Only normal windows of the standard edition get extensions. Private windows, AI windows (which have contexts
of their own), workspaces with their own logins, the MCP edition and Android do not.

Extension pages are not trusted (`may_open` in `core/src/extensions.rs`, `api.rs`):

- They reach neither `ferrite://` pages nor the JSON API: `BrowserRef::Extension` is refused. Content
  scripts do not run on `ferrite://`.
- An extension with the `debugger` permission cannot attach to `ferrite://` pages.
- `tabs.update`, `window.open` and location changes to `ferrite://` are blocked. A popup or its worker can
  open only http(s) pages and the extension's own pages.
- Permission prompts from a popup are denied.

An extension with access to all sites can read and change every page in normal windows, as in Chrome. That
includes pages an AI works in. The user decides at install.

- **The workers and menus** (`extension_hub.rs`, see its header): DevTools watches for the workers of the
  user's extensions and attaches to each, with `extension_shim.js`. Clicks, the tab list, badges and page
  menu entries go through this connection.

Not done yet: side panels. Known gaps are listed in [STATUS.md](STATUS.md).

## Workspaces and tab groups

- A window shows the tabs of one workspace. The tabs of the others are kept aside (`Win::tabs`,
  `Win::parked`); their browsers stay hidden, like background tabs.
- A workspace with its own logins has its own request context (`workspaces.rs`, `own_logins`). Moving a
  tab into or out of it reloads the page there. Its tabs get no extensions.
- The list is `workspaces.json` in the profile. Only normal windows of the standard edition get workspaces.
- Tab groups (`groups.rs`, `core/src/tab_groups.rs`) keep their tabs next to each other inside a workspace.

## Forms protection (`browser/forms.rs`)

Before a tab is put to sleep or a window closes, the page is looked at over DevTools from an isolated world:
typed text, changed boxes and lists, editable areas, playing audio and video, and `beforeunload` listeners of
the main frame and its iframes. The page sees none of it. Closing asks only when the user has used the page.

## Reader view (`browser/reader.rs`, `core/src/reader.rs`)

Readability.js runs in an isolated world of the page. Its result is reduced to an allow-list in Rust and shown
under `ferrite-reader://`, an origin of its own: the JSON API refuses it, its CSP allows no script, the
address carries an unguessable token, and only main frames load it. Articles are kept in memory, per tab.

## Zoom, spelling and suggestions

- **Zoom** (`browser/zoom.rs`, `core/src/zoom.rs`): Chromium stores zoom per host. Ferrite keeps the address
  bar's figure right, starts private and AI windows at the default, forgets sites, and writes the default
  for new tabs.
- **Spelling** (`browser/spellcheck.rs`, `core/src/spell.rs`): Chromium's own Hunspell. Ferrite passes the
  settings to each context; the dictionaries come from Google when a language is first used.
- **Suggestions** (`browser/suggest.rs`): a view of its own over the page. It cannot be activated, so the
  address field keeps the keyboard.

## Sync (`sync/`, `browser/sync.rs`)

The engine is the crate `sync/` (`ferrite-sync`): no CEF, no SQLite. The desktop gives it a host interface
(`ferrite_core::sync_data::DbHost`). The engine calls the host with its lock held, so the host never waits for
the UI thread; the UI thread never calls the engine, a worker thread does. Nothing starts (no thread, no port)
before a device is paired or a code is shown, and never in Ferrite-mcp. Design and protocol: [SYNC.md](SYNC.md).

## Languages (`core/src/i18n.rs`)

English text is the key: `tr("New tab")` returns the Swedish text from `resources/i18n/sv.json`, or the key
itself. A unit test reads the sources and fails when a text has no translation or a translation has no text.
The language is chosen once at start. Menus (`browser/menu.rs`) and the UI pages (including the agent panel)
go through the same table. Text for AI clients and the log stays English.

## Threading and state

## Threading and state

- All browser state lives in a `thread_local` `State` (`app/src/browser/mod.rs`)
  on the CEF UI thread.
- CEF callbacks that arrive while state is borrowed do not touch the state
  directly. They post a closure with `later` and run it later on the UI thread.
  This avoids re-entrant borrows.
- Task posting helpers are in `app/src/engine/task.rs`.

## Modules (`app/src`)

| Path | Role |
|---|---|
| `main.rs` | Command line parsing and startup |
| `engine/` | `App`, process handler, custom scheme registration, task helpers |
| `browser/mod.rs` | `State` |
| `browser/window.rs` | Window creation and layout |
| `browser/tabs.rs` | Tab lifecycle, popups as tabs/windows, reorder, pinning, tab sleeping |
| `browser/handlers.rs` | CEF client handlers (display, load, life-span, request, keyboard, find); content blocking and DNT/GPC headers |
| `browser/cdp.rs` | The one DevTools-protocol layer: id counter, one observer per browser, replies routed by id with timeouts |
| `browser/mcp.rs` | AI control: socket server, tool implementations, control state, navigation policy hook |
| `browser/inject.rs` | Ad-blocking scriptlet and CSS injection per main-frame navigation (DevTools `Page.addScriptToEvaluateOnNewDocument`) |
| `browser/scheme.rs` | `ferrite://` scheme and navigation guard |
| `browser/api.rs` | JSON API used by the UI |
| `browser/agent.rs` | Agent panel: one side per window, `agent_*` commands, page reading (core side in `core/src/agent/`) |
| `browser/commands.rs` | Executes browser commands from shortcuts, menus and the UI |
| `browser/menu.rs` | Native CEF Views menus: main menu and tab context menu |
| `browser/context_menu.rs` | Web page context menu |
| `browser/downloads.rs` | Download handling |
| `browser/permissions.rs` | Permission requests and decisions |
| `browser/session.rs` | Session save and restore |
| `browser/theme.rs` | Dark, light and system theme |
| `browser/workspaces.rs`, `browser/groups.rs` | Workspaces (tabs kept aside per window, own-login contexts) and tab groups |
| `browser/forms.rs` | Lost-form check before a tab sleeps or a window closes (DevTools, isolated world) |
| `browser/extensions.rs`, `browser/extension_hub.rs`, `browser/extension_shim.js` | Chrome extensions: list, popups, connection to the workers |
| `browser/reader.rs` | Reader view: article extraction in an isolated world, shown under `ferrite-reader://` |
| `browser/zoom.rs`, `browser/spellcheck.rs`, `browser/suggest.rs` | Zoom per site, spell checking settings, suggestion list over the page |
| `browser/sync.rs` | Sync service on the desktop (see `docs/SYNC.md`) |
| `browser/assets.rs` | Embedded UI files |

Outside `app/src`, `resources/adblock/` holds the static uBO scriptlet data
(`ubo-scriptlets.json`, GPL-3.0) used by `browser/inject.rs`. It is generated by
`scripts/build-adblock-resources.py` (run through `scripts/update-adblock-resources.sh`);
see `resources/adblock/README.md`.

## AI control (MCP)

```
MCP client --stdio--> ferrite-mcp --Unix socket (profile/mcp.sock, 0600)--> browser (mcp.rs)
agent (goose) --HTTP on 127.0.0.1, bearer token--> browser (drive.rs, mcp/src/http.rs)
```

- `ferrite-mcp` answers the MCP protocol itself (`mcp/src/rpc.rs`: the stateless 2026-07-28 revision and the
  `initialize`-based ones, chosen per request) and forwards each validated `tools/call` as one JSON line.
  It answers `initialize`/`tools/list` even when Ferrite is down. `rmcp` (the official SDK) was not used:
  it needs tokio, futures, chrono and sha2 for six methods, and the browser must not link an async runtime.
- The browser validates every call again (`ferrite_mcp::tools::parse_call`); the bridge is not trusted.
  The server is plain threads (accept loop, at most 8 connections, bounded lines). A connection thread
  never touches CEF or `State`: each step is a closure posted to the UI thread whose result returns over a
  channel, with timeouts and `catch_unwind`. The UI thread never waits for them.
- Two kinds of controlled tabs (`Tab::ai`): `Own` (opened by the AI in an AI window: `Win::ai`, in-memory
  request context in `State::ai_contexts`, `db_for` is the in-memory DB, skipped by the session) and `Shared`
  (a user tab handed over from the tab menu, normal profile context). Popups of an `Own` tab stay `Own`.
- Owners (`Who` in `browser/mcp.rs`): each AI-controlled tab belongs to `Client` (MCP clients on the
  socket), `Agent(window)` (the panel's agent, see Agent panel) or `Past` (a conversation that has
  ended). Owners never see each other's tabs, and each has its own in-memory cookie context. The MCP
  setting and the agent switch are independent.
- Every call re-checks on the UI thread (`mcp::check`): MCP enabled, tab controlled, not in a private
  window, live main-frame URL is http(s) or `about:blank`; the answer is checked again before returning.
  `on_before_browse` asks `mcp::navigation_ok` (AI-owned tabs cannot leave the web; a handed-over tab that
  does loses control). Navigation uses `tabs::load_url`, so blocking and the request gate still apply.
- `snapshot`, `click` and `type` run helper scripts in an isolated world of the main frame (a page cannot
  tamper with them); element references live in that world and die with the document. `Input.dispatch*`
  gives real events; `screenshot` first activates the tab (a hidden view does not render).
- `cdp.rs` is shared with content blocking and the Proton Pass 2FA fill: ids never collide and every
  answer goes to the closure that asked.

## Agent panel

Only on an LFS system: the panel is shown when `/etc/ai/agent.toml` exists and the build is not the
MCP edition (`core/src/agent/setup.rs`). Its source is `app/src/browser/agent.rs`, its page is
`ui/agent.html`, `agent.js` and `agent.css`.

- **Views**: the panel is a BrowserView right of the page, in the window's `agent::Side`. Each
  window has one side, with its own conversation and its own connection. Private and AI windows
  have none.
- **JSON API**: the panel calls `agent_*` commands (`agent_ask`, `agent_answer`, `agent_stop`, ...).
  `api.rs` routes them to `agent::handle`. A `BrowserRef::Agent` caller may call only `agent_*`
  commands, and no other caller may call them.
- **Connection**: `core/src/agent/link.rs` runs the WebSocket to `goose serve` on its own thread,
  sleeping in `poll(2)` until goose sends something or a command arrives. Events go back to the UI
  thread. `acp.rs` speaks JSON-RPC (`initialize`, `session/new`, `session/load`, `session/prompt`). Each tool
  approval shown has an id of its own, and the panel's answer names it, so a click cannot allow a
  request that has just replaced the one on screen.
- **Reading the page**: when the user asks, the UI thread creates the isolated world `ferrite-agent`
  in the main frame (`Page.createIsolatedWorld`) and evaluates a script there (`Runtime.evaluate`).
  It takes the URL, title, selection and visible text, and no input values. The URL is checked again
  after reading (`may_share`), because the tab may have moved on. Only http(s) and file pages are
  shared.
- **Redaction and prompt**: `core/src/agent/redact.rs` removes secrets and the `[privacy]` patterns,
  and `question.rs` wraps the page text in `untrusted_web_content` markers with a random id. If the
  privacy rules cannot be read, nothing is sent.
- **Control** (`browser/drive.rs`): the switch "Let the agent control the browser" is off at the start
  and lasts for one conversation. Once it is turned on, the browser serves MCP over HTTP for that
  conversation only: `mcp/src/http.rs` on 127.0.0.1, a port the OS picks, path `/mcp`, and a 256-bit random token that
  goose gets in `Authorization: Bearer`. `Host` must be exactly `127.0.0.1:<port>`, any `Origin` is
  refused, no CORS header is sent, and size, time and connection limits apply (at most 8 connections).
  The URL and token go to goose in ACP `session/new`, or `session/load` for a conversation already going
  (its replayed history is ignored). goose runs as another user and cannot reach the MCP socket, which is
  why this path exists. goose keeps the token in its session database; the server ends with the
  conversation, so the token is worthless afterwards.
- The tools are those of `mcp/src/rpc.rs` `Offer` (the MCP tools less `evaluate`), owned by
  `Who::Agent(window)`. Each open, click or type waits for an answer on its card (`drive.rs`; 4 minutes,
  then denied), unless that kind was allowed for the conversation, and is checked again against the element
  and site the user saw. In a handed-over tab back, forward and reload are asked about too. `may_act` is
  asked at every step of a call and compares the question it belongs to (`Chat::round`), so a call that hung
  during Stop is not finished later. goose's own request to use a `ferrite` tool is answered without asking, since
  Ferrite asks when the tool runs. After Stop and while the switch is off every call is refused; "New
  conversation", a lost connection and closing the window also end the grants, take back the tabs and close
  the port. The panel needs
  a goose with `loadSession` and HTTP MCP support, and says so otherwise.
- **Without questions** (`Settings::agent_approval`): `AllowBrowser` skips the cards in `drive::approve`;
  `AllowAll` also makes `Chat` answer goose's own requests with allow once, with a note in the
  conversation, never after Stop. goose saves nothing, so the setting can be taken back at once.

## Internal pages and IPC

Internal pages use the `ferrite://` scheme. Examples: `ferrite://app/chrome.html`,
`ferrite://settings`, `ferrite://history`, `ferrite://bookmarks`,
`ferrite://downloads`, `ferrite://about`, and the new tab page.

### UI to Rust

The UI calls Rust with:

```js
fetch('/api/<command>?a=<json>', { method: 'POST' })
```

The request goes to the page's own `ferrite://` origin. Arguments are in the
query string because the request body reaches CEF scheme handlers as a data pipe
that cannot be read.

The scheme handler factory runs on the IO thread and answers on the UI thread.
The API is served only when all of these hold:

- The request comes from a main frame whose current URL is `ferrite://`.
- The resource type is XHR or fetch.
- The method is POST.

Some commands are accepted only from the UI strip. These are: `set_height`,
menu commands, tab activation, move and pin, and permission decisions.

### Rust to UI

Rust calls `frame.execute_java_script("window.ferrite.onState(<json>)")` with a
full snapshot of the window state. Updates are debounced.

Static UI files without data may be served while the frame URL is still empty
during the first load. CEF reports an empty frame URL and referrer at that
time.

## Security

- Web pages cannot navigate to `ferrite://`. The `on_before_browse` guard allows
  only browser-initiated loads, loads from internal pages, and fresh tabs.
- Web pages cannot open `ferrite://` URLs in popups.
- Web pages cannot embed `ferrite://` pages in iframes. Non-main frames are
  rejected.
- Internal pages send a Content Security Policy: no inline scripts and
  `frame-ancestors none`.
- Certificate errors are never bypassed. `on_certificate_error` returns false,
  and Chromium shows its error page.
- The lock icon uses the page's real TLS status from the NavigationEntry.
- The Chromium sandbox stays enabled. Ferrite refuses to start as root unless
  `--no-sandbox` is passed.
- Private windows use an in-memory RequestContext with an empty cache path. It
  is shared by private windows and dropped when the last one closes. Private
  history, downloads and permissions go to an in-memory database.

## Popups and windows

- `target=_blank` and tab dispositions open a tab next to the opener. The popup
  BrowserView is adopted into the window.
- `window.open` with features (for example OAuth or login windows) opens its own
  Ferrite window with the address bar visible. `window.opener` is preserved.
- Middle-click and Ctrl-click open background tabs through `on_open_urlfrom_tab`.
- DevTools open in a CEF default window.

## Ad and tracker blocking

`ferrite-core` (`blocker.rs`) uses the `adblock` crate. It loads EasyList and
EasyPrivacy as network rules, and uBlock Origin's `filters.txt`, `quick-fixes.txt`
and `unbreak.txt` as trusted lists. The lists are cached in the profile's
`filter-lists/` directory and refreshed when older than 1 day (`ureq`, OS
certificate verifier). The app checks each sub-resource request in a CEF
`ResourceRequestHandler` on the IO thread. Top-level navigations are never blocked
by network rules. The feature is on by default for new profiles
(`adblock_enabled`) and is switched in Settings > Privacy. Unit-tested in core and
verified live (see STATUS.md).

### Scriptlet injection (`browser/inject.rs`)

- For each main-frame navigation, `adblock-rust`'s `url_cosmetic_resources`
  returns the scriptlet code and element-hiding selectors for the page URL.
- Ferrite registers the scriptlets with the DevTools protocol: `Page.enable`,
  then `Page.addScriptToEvaluateOnNewDocument` through
  `CefBrowserHost::SendDevToolsMessage`. They run in the page's main world before
  page scripts. The previous registration is removed first. Each script is
  guarded by `location.hostname`.
- Element-hiding CSS is applied as a constructed stylesheet
  (`document.adoptedStyleSheets`).
- The main-frame request is held for at most 1 s until the registration is
  confirmed.
- New web tabs start on `about:blank` and load their URL after that page has
  loaded, but only while ad blocking is on. A DevTools registration reaches a
  browser's first page only if the session exists before that navigation starts.
  The `about:blank` history entry is removed with `Page.resetNavigationHistory`,
  and the address bar and title ignore the placeholder.
- The YouTube rules (`set-constant`, `json-prune`, `trusted-replace-fetch-response`,
  `trusted-replace-xhr-response`, and edits to outgoing player requests) remove ad
  data from player responses. This is the approach ReVanced uses on Android,
  applied in the browser.

## Sessions

- The session is written continuously to `session.json`, with atomic writes.
  It is written with `clean_exit=false`, so a crash can be recovered.
- On start, all normal windows are restored with their tabs, pinned state,
  active tab, bounds and maximized state. Background tabs are restored lazily.
- Workspaces and tab groups are kept in `workspaces.json` and come back with the windows.
- Settings choose between continuing where you left off, a new tab page, or the
  homepage. Restore after a crash can be turned on or off.

## Tab sleeping

Idle background tabs are unloaded after a configurable time (settings: 0, 15,
30, 60 or 240 minutes; default 60). Pinned tabs, tabs playing media, loading
tabs and internal pages are skipped. A sleeping tab reloads when selected.

The idea comes from the Plume browser. See [NOTES-plume.md](NOTES-plume.md).

## Single instance

A second launch for the same profile is meant to forward its URLs to the
running instance through CEF's process singleton (`on_already_running_app_relaunch`).
This is implemented but not tested.

## Profiles

Profiles are selected with `--profile=NAME` and stored under
`<data dir>/profiles/NAME/`. See the README for the directory layout.

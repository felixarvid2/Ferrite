Ferrite is a desktop web browser written in Rust on Chromium (CEF 158,
Chromium 158.0.8127.108). Linux x86_64 and arm64, plus an Android APK.

<!-- security-update -->
<!-- /security-update -->

## New in 0.7.0

- Agent panel on systems with the LFS AI agent (`/etc/ai/agent.toml`): a panel right of the page asks
  goose, the same agent as the terminal and file manager, about the page or the selection. Open it with
  Ctrl+Shift+A, the toolbar button or the menu. Nothing is sent until you ask. Then the question and the
  page's title, address, selection and visible text are sent, unless you untick the page, with passwords,
  keys and the `[privacy]` patterns removed. Each tool use of goose's own needs "Allow once" or "Deny".
  Without the config file there is no panel.
- Agent control, off by default: the switch "Let the agent control the browser" in the panel lets goose
  open pages, click and type in a window of its own, or in a tab you hand over ("Hand over this tab").
  Ferrite asks before each of these actions, and you can allow one kind for the conversation. Reading,
  waiting and closing are not asked about. Needs goose with `loadSession` and HTTP
  MCP support. The switch ends with the conversation.
- Settings > AI agent > "What it may do without asking": nothing (the default), open pages, click and type,
  or everything, also system tools.
- AI control (MCP): a snapshot could contain the value of a password field that had no label. It never does
  now. A tab opened by a page that an AI controls can no longer download files.
- Esc leaves a page's full screen. CEF left this to the app, so Ferrite did not leave it before.
- Chrome extensions, first version (standard Ferrite, normal windows only; not private or AI windows, the
  MCP edition or Android). Install one from the Chrome Web Store in an ordinary tab with "Add to Chrome".
  Installs last after a restart and update themselves. A puzzle-piece button in the toolbar lists the
  extensions and opens their popups. The window "Extensions" (main menu) turns them off, removes them and
  gives them site access. An extension with access to all sites can read and change every page in normal
  windows, so decide at install. The limits are in `docs/STATUS.md`.
- Earlier versions could already install from the Web Store, but showed no list and had no way to turn an
  extension off or remove it. Open the window "Extensions" (main menu) once and check the list.

## New in 0.6.1

- Colour themes: Settings > Appearance > Colour has nine colours (Default,
  Blue, Green, Purple, Pink, Red, Orange, Yellow, Graphite). The colour tints
  the tabs, toolbar, address bar and Ferrite's own pages in the dark and the
  light theme, and Chromium's menus and dialogs follow it. It changes at once;
  private and AI windows keep their own colours, and Default is the look of
  0.6.0.
- Security updates (a newer Chromium, RustSec fixes) are now checked for every
  day and released automatically once the build, the tests and a smoke test in
  the real browser pass.
- Android: no changes besides the version number.

## New in 0.6.0

- Zoom a fullscreen video and keep the zoom, like "pinch to zoom" in the
  YouTube app: pinch with two fingers on Android (two fingers also move the
  picture), Ctrl + mouse wheel or a touchpad pinch on the desktop. It snaps to
  the whole picture near 1x and to exactly filling the screen near "fill", and
  the zoom is used again for the next video and the next fullscreen on the same
  site. The player's controls are not zoomed.
- Android: background play. Audio and video keep playing when you leave the
  app or turn the screen off, with a media notification (back/forward 10 s,
  play/pause, close) and lock-screen and headset controls. YouTube is kept
  from pausing itself.
- Android: picture-in-picture. A playing video moves to a small window when
  you leave the app (or from the menu), showing only the video, with
  back/forward and play/pause buttons.
- Android: both are in Settings > Video and audio (on by default). Android 13+
  asks once for permission to show notifications.

## New in 0.5.2 (security update)

- Chromium engine: `cef` 158.0.0 → 158.1.1 (CEF 158.0.7).
- Desktop: `serde_json` updated from 1.0.154 (RUSTSEC-2026-0649).
- Android: `serde_json` updated from 1.0.154 (RUSTSEC-2026-0649).

## New in 0.5.1 (security update)

- Chromium 158.0.8127.89 -> 158.0.8127.108 (CEF 158.0.7): Google's security
  release of 1 December 2026. The cef crate does not have it yet; Ferrite
  uses the newer CEF build of the same branch, whose API is identical.
- Android: the `url` crate in the ad blocker (RUSTSEC-2026-0592), which 0.5.0
  still had there.
- Automatic updates are prepared (apt repository, weekly security updates,
  `docs/UPDATES.md`) but not active in this release: its .deb does not add the
  apt repository yet, and the APK is again signed with a throw-away key
  (uninstall 0.5.0 before installing it).

## New in 0.5.0

- A new look in the style of Firefox: tabs above the toolbar (existing
  profiles switch once; the sidebar is still in Settings > Vertical tabs),
  floating tabs, a flat address bar, the system font, Firefox colours on the
  internal pages and a simpler New Tab page.
- Security: Chromium 156 -> 158 (CEF 158.0.6) with its security fixes, and the
  Rust crates `url` (RUSTSEC-2026-0592) and `cookie` (RUSTSEC-2026-0594).
- arm64 (aarch64) .deb packages.

## Downloads

- **`ferrite_*_amd64.deb`** (Ubuntu 24.04 / Debian). Recommended: it installs
  Chromium's sandbox helper and an AppArmor profile.
  `sudo apt install ./ferrite_*_amd64.deb`, then start "Ferrite".
- **`Ferrite-*-x86_64.AppImage`**: a single file, no install.
  `chmod +x Ferrite-*.AppImage && ./Ferrite-*.AppImage`. On Ubuntu 23.10+ its
  sandbox cannot start (user namespaces are restricted); use the .deb there.
- **`ferrite_*_arm64.deb`**: the same for arm64 (Raspberry Pi 5, ARM laptops
  and servers); checksums in `SHA256SUMS-arm64`.
- **`Ferrite-*.apk`**: Ferrite for Android (+ `.apk.sha256`).
- `SHA256SUMS`: checksums of the x86_64 packages.

## Highlights

- Tabs (above the toolbar, or in a sidebar), private windows, history, bookmarks, downloads,
  permissions, session restore, tab sleeping.
- Ad and tracker blocking with EasyList, EasyPrivacy and uBlock Origin's
  lists and scriptlets, including YouTube ad blocking. On by default.
- Proton Pass through Proton's `pass-cli` (Settings > Passwords; run
  `pass-cli login` once): fill logins, save new ones, update changed
  passwords, fill 2FA (TOTP) codes.
- Import bookmarks and history from Chrome, Chromium, Brave, Edge, Vivaldi
  and Firefox (Settings > Import).
- Shield button: blocked-request count and "turn off blocking on this site".
- Update check: "Update available" in the menu and on ferrite://about/
  (once a day, can be turned off).
- AI control over MCP (new in 0.3.0, off by default): Settings > AI control
  (MCP), then add `/usr/bin/ferrite-mcp` as an MCP server in Claude Desktop,
  Claude Code or another client. The AI works in its own isolated AI window,
  or in a tab you hand over from the tab menu; a bar with a Stop button shows
  when it is in control. It can never reach ferrite:// pages, settings,
  downloads, Proton Pass or private windows. `evaluate` (custom JavaScript) is
  refused unless enabled separately.
- Widevine DRM (downloaded by Chromium on first run, active after a restart).

## Known limitations

- No H.264/AAC in this build (standard CEF). YouTube plays (VP9/AV1). The
  prebuilt codec CEF is still 156, so there is no H.264 build of 0.5.x yet
  (see `docs/CODECS.md`).
- YouTube ad blocking and Proton Pass were tested against local mock pages,
  not against the real services.
- MCP control was tested with a scripted MCP client, not yet with Claude
  Desktop or Claude Code. Linux only (Unix socket).
- Installed 0.2.0 and older check for updates in the old repository
  (felixarvid2/test) and will not see this release; install it manually once.
- See `docs/STATUS.md` for everything verified and not verified.

This is an early release. Ferrite now lives in https://github.com/felixarvid2/Ferrite.

# Ferrite Lodestone alpha

An early, experimental browser on [Lodestone](https://github.com/felixarvid2/Lodestone), an
independent engine written in Rust, instead of Chromium. It is separate from Ferrite: it installs
nothing, does not replace or update Ferrite, and keeps its settings and data in folders of its own.
Ferrite keeps using Chromium (CEF).

This is an alpha for trying the engine. Do not use it for banking or anything else where a mistake
costs you.

## Run it

Linux x86_64 with glibc 2.39 or later (Ubuntu 24.04, Debian 13, Fedora 40). Unpack the archive and
start it:

```sh
tar xzf ferrite-lodestone-alpha-*-linux-x86_64.tar.gz
cd ferrite-lodestone-alpha-*-linux-x86_64
./ferrite-lodestone-alpha                        # a start page
./ferrite-lodestone-alpha https://example.org/   # or a page, or a local .html file
```

On X11 it needs `libxkbcommon-x11` (Debian/Ubuntu: `libxkbcommon-x11-0`).

| Keys | |
|---|---|
| Ctrl+L, Ctrl+K | Open an address, search the web |
| Ctrl+T, Ctrl+W, Ctrl+Tab | New tab (up to four), close it, switch |
| Alt+Left, Alt+Right, F5 | Back, forward, reload |
| Ctrl+F, Ctrl+Plus, Ctrl+Minus, Ctrl+0 | Find, zoom |
| Ctrl+Q | Quit |

To remove it, delete the unpacked folder, `~/.config/ferrite-lodestone` and
`~/.local/share/ferrite-lodestone`.

## New since 0.1.0-alpha.1

- **Pages run their scripts,** on Lodestone's own JavaScript engine, and always in a sandbox: each
  tab has a renderer process that can open no file, no network connection and no other program.
  Frames from other origins get processes of their own (up to eight per page). The network runs in
  separate processes.
- **Tabs, an address bar, search, history, find and zoom.** Ctrl+Z and Ctrl+Y undo and redo in text
  fields.
- **Settings of its own** in `~/.config/ferrite-lodestone/settings`: scripts, kept cookies, fonts,
  the graphics card and the download folder.
- **Cookies** are kept in memory, or between runs if you turn that on. A site's own hosts share its
  login (`shop.example.org` and `account.example.org`). Third-party cookies are blocked.
- **Downloads** go to `~/Downloads`, if there is such a folder, each after a question.
- **Drawing on the graphics card,** or on the processor where that does not work.
- **Built with a profile** of the engine loading saved pages, which makes it a few percent faster.
- **AI agents** can drive the window with `--mcp` ([the tools](https://github.com/felixarvid2/Lodestone/blob/main/docs/MCP.md)).
- **Many more sites work.** In Lodestone's own test on 50 live sites, 40 let a set task be done, such
  as finding an article, searching or putting a product in the cart. That was in development runs.

## What does not work

- Audio and video, WebGL, WebAssembly, printing, extensions, password saving and bookmarks.
- Sites with a bot check often refuse it.
- HTTP/1.1 only, no proxy settings, no private DNS.
- Local storage and IndexedDB are in memory: a site forgets them when the window closes.
- No automatic updates.
- Few people have used it. The sandbox has been reviewed inside the project
  ([review](https://github.com/felixarvid2/Lodestone/blob/main/docs/M6_SECURITY_REVIEW.md)), not by
  others.

Each build is checked to load a page with a script in the sandbox, press a button in it, keep
cookies only when asked, leave Ferrite's own profile as it is, and open a window that stays up. That
is done under Xvfb, without a graphics card.

## Licences

Ferrite: MIT (`licenses/Ferrite-LICENSE`). Lodestone: MIT or Apache-2.0 (`licenses/Lodestone-LICENSE-*`).
Its JavaScript engine: MIT (`licenses/JavaScript-lodestone-*`). The fonts in the program:
`licenses/*-fonts.txt`. Language data: `licenses/CLDR.txt`. Every Rust crate compiled into the
program, with its declared licence: `licenses/THIRD-PARTY.txt`.

# Ferrite Ladybird alpha

An early, experimental download that shows web pages with the
[Ladybird](https://ladybird.org/) browser engine, an independent engine
(LibWeb, LibJS) that is not based on Chromium, WebKit or Gecko. It is separate
from Ferrite: it does not replace or update Ferrite, and Ferrite keeps using
Chromium (CEF).

This is the Ladybird browser, its own window and settings included, built from
Ladybird release **2026.52.0** with Ferrite's defaults. It is not an official
Ladybird build, and the Ladybird project does not support it. Ladybird itself is
pre-alpha software: many sites work, many do not. Do not rely on it for sites
where you sign in, pay or enter personal data.

## Run it

Linux x86_64 (built and tested on Ubuntu 24.04):

```sh
chmod +x ferrite-ladybird-alpha-*-linux-x86_64.AppImage
./ferrite-ladybird-alpha-*-linux-x86_64.AppImage
./ferrite-ladybird-alpha-*-linux-x86_64.AppImage https://example.org/
```

AppImages mount themselves with FUSE; if it does not start for lack of FUSE,
run it with `--appimage-extract-and-run`. It installs nothing and is not registered as a web
browser.

## Ferrite's defaults

- **Ad and tracker blocking on**, with EasyList and EasyPrivacy, which update
  themselves daily. More lists and per-site exceptions: Settings, Content blocking.
- **DuckDuckGo** as the search engine.
- **No update check**, **no crash reports** and no Feedback button in the
  toolbar: reports about this build belong with Ferrite, not the Ladybird project.
  This build does not update itself; a newer one is a new download from
  Ferrite's releases.
- **Its own profile** in `~/.config/Ferrite-Ladybird`,
  `~/.local/share/Ferrite-Ladybird` and `~/.cache/Ferrite-Ladybird`, apart from an
  official Ladybird.

Everything else is Ladybird 2026.52.0 as released: its tabs, bookmarks,
history, settings pages and process sandbox.

## What it is and is not

- **Not Ferrite's UI.** Ladybird has no way to be embedded in another browser's
  window, so there are none of Ferrite's own features: no `ferrite://` pages, no
  AI/MCP control, no Proton Pass, no video zoom.
- **Pre-alpha engine.** Expect broken layouts, missing web features and crashes
  on some sites.
- **Tested:** each build is checked to render a local page with JavaScript in
  headless mode, to keep its profile in the Ferrite-Ladybird directories, and to
  open a window under Xvfb that stays up.

## Source and licences

- Ladybird: BSD 2-Clause, source at
  https://github.com/LadybirdBrowser/ladybird/tree/2026.52.0. Ferrite's changes
  are `ferrite-defaults.patch` in this release.
- Ferrite's build scripts: MIT, in `ladybird-alpha/` of
  https://github.com/felixarvid2/Ferrite.
- The AppImage bundles third-party libraries; their licences are on the
  browser's `about:licenses` page (and in `usr/share/Lagom/ladybird/LICENSES.txt.br`,
  Brotli-compressed, inside the AppImage). The source
  code of the LGPL libraries among them (Qt, FFmpeg and others), as built, is
  `ferrite-ladybird-alpha-*-third-party-sources.tar` in this release.

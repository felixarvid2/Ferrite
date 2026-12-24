# Ferrite Lodestone alpha

An early, experimental download that shows web pages with
[Lodestone](https://github.com/felixarvid2/Lodestone), an independent browser
engine written in Rust, instead of Chromium. It is separate from Ferrite: it
installs nothing, does not replace or update Ferrite, and Ferrite keeps using
Chromium (CEF).

This is an alpha for trying the engine on simple, static pages. Do not use it
for sites where you sign in, pay or enter personal data.

## Run it

Linux x86_64. Unpack the archive and start the launcher with one page:

```sh
tar xzf ferrite-lodestone-alpha-*-linux-x86_64.tar.gz
cd ferrite-lodestone-alpha-*-linux-x86_64
./ferrite-lodestone-alpha https://example.org/
./ferrite-lodestone-alpha page.html
```

On X11 it needs `libxkbcommon-x11` (Debian/Ubuntu: `libxkbcommon-x11-0`).
The window shows the page. Lodestone handles links, forms, focus and keyboard
scrolling, and Alt+Left / Alt+Right go back and forward (see Lodestone's README
for the details and gaps). There is no address bar, tabs, bookmarks or settings:
another site needs a new start or a link.

## What it is and is not

- **Engine:** Lodestone at the commit in `LODESTONE_REV`, run through its
  `lode-shell` host. Lodestone itself calls `lode-shell` a test host, not a
  browser, and this release does not change that.
- **No JavaScript.** Scripts on pages do not run: Lodestone can run them, but this window
  has no sandbox. Sites that need JavaScript will not work.
- **No sandbox.** The whole engine runs in one process with your user's rights.
  Ferrite runs Chromium's sandbox; this does not. A bug in Lodestone triggered by a
  hostile page runs in that process.
- **Network:** HTTP/1.1 only, TLS certificates are verified, redirects are followed,
  no proxy. Cookies are kept in memory for one run (third-party cookies blocked) and
  never written to disk. There is an in-memory HTTP cache. Downloads are not saved.
- **Files:** a `file:` page you open yourself can load other local files. Web pages
  cannot load `file:` URLs.
- **Fonts:** the bundled Liberation, DejaVu, Open Sans and Noto Sans fonts, not your
  system's.
- **Built** with a profile of the engine loading saved pages, which makes it a few percent
  faster.
- **Tested:** each build is checked to render a page to a PNG and to open a window
  under Xvfb that stays up. Scrolling with the mouse wheel in the window has not been
  tested. Nothing else is promised.

## Licences

Ferrite: MIT (`licenses/Ferrite-LICENSE`). Lodestone: MIT or Apache-2.0
(`licenses/Lodestone-LICENSE-*`), with its JavaScript engine
(`licenses/JavaScript-lodestone-*`) and data from Unicode CLDR
(`licenses/CLDR-LICENSE`). Fonts: `licenses/*-fonts.txt`. Every Rust crate compiled
into the program, with its declared licence: `licenses/THIRD-PARTY.txt`.

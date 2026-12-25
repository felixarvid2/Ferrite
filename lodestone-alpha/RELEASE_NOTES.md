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

## New since 0.1.0-alpha.2

- **WebAssembly,** which code playgrounds need.
- **Frames.** Frames of one site can work with each other, as embedded forms and editors do. A frame
  can go on to another site, and MessagePort, Blob and storage events pass between frames that have
  processes of their own.
- **Faster pages.** What a page changes restyles, lays out and repaints less of it. Deeply nested
  grids lay out faster.
- **The Cache API,** in memory and for as long as the page is open. Discord's sign-in page needs it.
- **Layout and drawing nearer other browsers:** how far a page scrolls, room for images that have not
  loaded, borders and backgrounds of the page and of text over several lines, blending, the space
  beside the scroll bar, page fonts in canvas text, and SVG shapes sized from CSS.
- **Forums on Discourse** show their posts.
- **Text in every common script,** and emoji, when the system has a font for it. Pages showed boxes for
  Chinese, Japanese, Korean, Thai, Hindi and Tamil on systems without the Noto fonts, and for emoji.
- **Clicks on generated content** reach the element that it belongs to.
- **AI agents** no longer hold up a page's timers when they read it often, so notices close by
  themselves. Reading a whole page lists every choice in a list that scrolls.
- **Many more sites work.** In Lodestone's own test on 50 live sites, 41 let a set task be done,
  such as finding an article, searching or putting a product in the cart. That was in a development
  run in a data centre, where the nine others were refused by the network or by the site itself.

## What does not work

- Audio and video, WebGL, printing, extensions, password saving and bookmarks.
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

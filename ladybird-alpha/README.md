# Ferrite Ladybird alpha

A separate, experimental download that shows pages with the
[Ladybird](https://ladybird.org/) browser engine (LibWeb, LibJS) instead of
Chromium. It is the Ladybird browser itself, its Qt window included, built from
a pinned Ladybird release with a small patch of Ferrite defaults
(`ferrite-defaults.patch`). It is not part of Ferrite's build, packages or
updates: nothing in `app/`, `core/` or `ui/` uses it, and Ferrite keeps CEF.

Ladybird cannot be put inside Ferrite's own window: it has no embedding API, and
its engine runs in its own helper processes (WebContent, RequestServer,
ImageDecoder, ...) driven by its own UI. So the alpha keeps Ladybird's UI and
changes only its defaults.

What the release contains and its limits: [RELEASE_NOTES.md](RELEASE_NOTES.md),
which is also the text of the GitHub release.

## Files

| File | Purpose |
|---|---|
| `LADYBIRD_TAG` | The Ladybird release tag the build is from (`2026.52.0`) |
| `LADYBIRD_REV` | The commit (full id) of that tag; CI checks that they match |
| `VERSION` | The alpha version; the release tag is `ladybird-alpha-v<VERSION>` |
| `ferrite-defaults.patch` | Ferrite's changes to Ladybird's defaults (below) |
| `build.sh` | Patches a Ladybird checkout, builds it and packs the AppImage |
| `smoke-test.sh` | Checks an AppImage: headless render with JavaScript, own profile, window under Xvfb |

## What the patch changes

Only defaults, in `Libraries/LibWebView` (a setting someone already changed is kept):

- The content blocker is on, with EasyList and EasyPrivacy, and the filter lists
  update themselves (daily, from easylist.to). Ladybird ships with it off.
- DuckDuckGo is the search engine. Ladybird ships with none chosen.
- No update check against download.ladybird.org: it would offer the official
  Ladybird, which is not this build.
- Crash reports are never sent, and the toolbar's Feedback button is hidden.
  Both go to Ladybird's developers (who ask before sending a crash report), and
  reports about a patched build should not go there. Help, Send Feedback stays.
- Its own profile directories, `Ferrite-Ladybird` under `~/.config`,
  `~/.local/share` and `~/.cache`, so it does not share settings, cookies or
  history with an official Ladybird on the same computer.

The AppImage is named `ferrite-ladybird-alpha-<VERSION>-linux-x86_64.AppImage`,
its menu entry "Ferrite (Ladybird alpha)", and it carries no AppImage update
information (Ladybird's points at the official AppImage).

## Build locally

On Ubuntu 24.04 x86_64, with about 60 GB of free disk. The first build takes
hours: vcpkg builds Qt 6.10, Skia, ANGLE, FFmpeg and about 80 other packages
before Ladybird itself.

```sh
git clone https://github.com/LadybirdBrowser/ladybird ladybird-src
git -C ladybird-src checkout "$(cat ladybird-alpha/LADYBIRD_REV)"
sudo ladybird-src/Meta/Docker/ci/install-build-dependencies.sh
ladybird-alpha/build.sh ladybird-src dist
ladybird-alpha/smoke-test.sh dist/ferrite-ladybird-alpha-*-linux-x86_64.AppImage
```

If the system has an older `llvm-ar` in `/usr/bin` (Ubuntu's LLVM 18), point
`llvm-ar`, `llvm-ranlib` and `llvm-nm` there at the LLVM that the dependency
script installed; the workflow does this on the runner.

## Release

`.github/workflows/ladybird-alpha.yml` builds and smoke-tests the AppImage on
every pull request that changes this directory or the workflow, and on a manual
run. A manual run with `publish` creates the GitHub prerelease
`ladybird-alpha-v<VERSION>` with the AppImage, the source code of its LGPL
libraries, the patch and checksums.

The tag matches neither `ferrite-v*` nor `ferrite-mcp-v*`, and the release is a
prerelease, so Ferrite's release workflow, the apt repository and the update
check all ignore it.

To release a newer Ladybird: set `LADYBIRD_TAG` and `LADYBIRD_REV` to a newer
Ladybird release tag, check that `ferrite-defaults.patch` still applies, raise
`VERSION` (`0.1.0-alpha.2`, ...), and run the workflow with `publish`.

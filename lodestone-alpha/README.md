# Ferrite Lodestone alpha

A separate, experimental download that shows pages with the
[Lodestone](https://github.com/felixarvid2/Lodestone) engine instead of
Chromium. It is not part of Ferrite's build, packages or updates: nothing in
`app/`, `core/` or `ui/` uses it, and Ferrite keeps CEF.

What the release contains and its limits (no JavaScript, no sandbox, a single
window per page): [RELEASE_NOTES.md](RELEASE_NOTES.md), which is also the
`README.md` inside the archive and the text of the GitHub release.

## Files

| File | Purpose |
|---|---|
| `LODESTONE_REV` | The Lodestone commit (full id) the bundle is built from |
| `VERSION` | The alpha version; the release tag is `lodestone-alpha-v<VERSION>` |
| `build.sh` | Builds `lode-shell` from a Lodestone checkout, optimised with a profile of itself (Lodestone's `tools/pgo.py`), and packs the bundle |
| `third_party.py` | Lists the crates compiled into `lode-shell` with their licences |
| `ferrite-lodestone-alpha` | The launcher in the bundle (one page, network on, cookies in memory) |
| `smoke-test.sh` | Checks an unpacked bundle: PNG render, launcher arguments, window under Xvfb |

## Build locally

Lodestone pins its own toolchain (`rust-toolchain.toml`, Rust 1.97), which
`rustup` installs on first use.

```sh
git clone https://github.com/felixarvid2/Lodestone lodestone-src
git -C lodestone-src checkout "$(cat lodestone-alpha/LODESTONE_REV)"
git -C lodestone-src submodule update --init
(cd lodestone-src && rustup component add llvm-tools)
lodestone-alpha/build.sh lodestone-src dist
lodestone-alpha/smoke-test.sh dist/ferrite-lodestone-alpha-*-linux-x86_64
```

## Release

`.github/workflows/lodestone-alpha.yml` builds and smoke-tests the bundle on every
pull request that changes this directory or the workflow, and on a manual run.
A manual run with `publish` creates the GitHub prerelease
`lodestone-alpha-v<VERSION>` with the archive and its checksum.

The tag matches neither `ferrite-v*` nor `ferrite-mcp-v*`, and the release is a
prerelease, so Ferrite's release workflow, the apt repository (`ferrite-apt.yml`
takes non-prerelease `ferrite-v` / `ferrite-mcp-v` releases) and the update check
(`core/src/update.rs` skips prereleases and other tag prefixes) all ignore it.

To release a newer Lodestone: set `LODESTONE_REV` to a commit on Lodestone's
`main`, raise `VERSION` (`0.1.0-alpha.2`, ...), and run the workflow with
`publish`.

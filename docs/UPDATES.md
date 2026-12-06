# Updates

How Ferrite gets security fixes to installed copies.

## Desktop (.deb): apt, like Chrome

The `ferrite` and `ferrite-mcp` packages install their own apt repository when
they are built with the repository key (release builds are, once the secret
`APT_SIGNING_KEY` exists; 0.5.1 was released without it):

- `/etc/apt/sources.list.d/ferrite.sources` (or `ferrite-mcp.sources`): a flat
  repository kept as the assets of the GitHub release `apt-ferrite`
  (`apt-ferrite-mcp`), `Suites: ./`;
- `/usr/share/keyrings/ferrite-archive-keyring.gpg`: its public key
  (`Signed-By`), so this key is trusted for this repository only;
- `/etc/apt/apt.conf.d/52ferrite-unattended-upgrades`: lets
  unattended-upgrades (on by default in Ubuntu, runs daily) install updates
  from `origin=Ferrite`.

So after installing a `.deb` built with the key once, `apt upgrade` and Ubuntu's
automatic updates keep Ferrite current. To update by hand only, delete the
`52ferrite-unattended-upgrades` file; to stop updates, delete the `.sources`
file (both are conffiles, dpkg keeps your change).

Not covered: the AppImage (no updater), and a running Ferrite keeps the old
version until it is restarted.

The repository is rebuilt by `.github/workflows/ferrite-apt.yml` after every
release from the two newest releases of the edition
(`scripts/build-apt-repo.sh`, tested by `apt-get update` in the workflow). It is
signed with the secret `APT_SIGNING_KEY`; without it releases still work but
the packages do not install the repository.

## Security updates: prepared every week, approved by a person

`.github/workflows/ferrite-security-updates.yml` runs on Mondays:

1. `scripts/security-update.sh` checks crates.io for a newer `cef` crate (a
   newer Chromium) and `cargo audit` for RustSec advisories in the desktop
   workspace and `android/rust`, updates what it can and bumps the patch version;
2. fmt, clippy and tests (Ferrite and Ferrite-mcp), the Android library's tests
   and a smoke test in the real browser under Xvfb (`scripts/ci-smoke.sh`) run
   on the result;
3. if everything passes, it opens the pull request "Security update X.Y.Z" from
   the branch `security-update/X.Y.Z` (or an issue linking the branch if Actions
   may not open pull requests: Settings > Actions > General > "Allow GitHub
   Actions to create and approve pull requests").

Merging that pull request is the only manual step: `ferrite-auto-release.yml`
then publishes Ferrite (amd64, arm64), the APK and Ferrite-mcp, and apt delivers
them. A Chromium version that breaks the build or the tests stops at step 2 and
GitHub e-mails the failed run instead. Manual runs: `dry_run` (check and test
only) and `force` (prepare a release without findings).

Not included: the private H.264 build (needs a matching codec CEF, see
`docs/CODECS.md`) and the uBlock Origin scriptlets (`scripts/update-adblock-resources.sh`).
The filter lists themselves are downloaded at runtime.

## Android

Android installs an update only if it is signed with the same key as the
installed app. Until the `ANDROID_KEYSTORE_*` secrets exist, every APK is signed
with a throw-away key (see the release notes), so updating means uninstalling
first. With the key in place, installed APKs can be updated over each other;
the in-app update check points to the new APK, or use Obtainium
(github.com/ImranR98/Obtainium) to fetch new releases automatically.

## Setting up the keys (once)

On your own computer, from a checkout of the repository:

```sh
scripts/make-release-keys.sh both      # or: android / apt
```

It creates the Android keystore and the apt signing key in `~/ferrite-keys`,
and stores them as Actions secrets with the GitHub CLI (`gh auth login` first),
or tells you what to paste in Settings > Secrets and variables > Actions. Back up
`~/ferrite-keys`: a lost Android key means users must reinstall, a lost apt key
means installing the `.deb` once more. The apt key does not expire; if it ever
leaks, make a new one, release with it, and users install that `.deb` once by hand.

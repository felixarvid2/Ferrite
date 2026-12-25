# Ferrite for Android

An Android browser in the Ferrite project. One public APK (minSdk 26, targetSdk 35,
package `se.ferrite.browser`), built on **Android System WebView** (Chromium). H.264 and other
codecs come from the device, so there are no codec variants.

## Features

- Tabs (switcher with titles and favicons, restored on restart), address bar with search
  (Google default; DuckDuckGo, Bing, Startpage), suggestions from bookmarks and history,
  back/forward/reload/stop, progress bar, pull to refresh, share, find in page, desktop-site
  toggle, downloads (DownloadManager; storage permission asked on Android 9 and older), file upload,
  fullscreen video, per-site location/camera/microphone prompts that are remembered.
- Bookmarks and history (SQLite) with search, a native new-tab page with top sites, dark theme
  following the system (WebView algorithmic darkening).
- Ad and tracker blocking like the desktop browser (see below).
- Sync with the desktop browser on the home network, and sending pages between devices (see "Sync" below).
- Video: pinch a fullscreen video to zoom it (see "Video zoom" below); background play with a media
  notification; picture-in-picture (see "Background play and picture-in-picture").
- Update check: once a day (setting, default on) the app asks the GitHub releases API for the
  newest `ferrite-v*` release that has an APK and shows "Update available" in the menu. It links to the APK;
  nothing is installed silently.

## Security choices

- No `addJavascriptInterface`. The only page-to-app channel is the media bridge (`ferriteMedia`, an
  androidx `WebMessageListener`, see "Background play and picture-in-picture"): it accepts only a small JSON
  playback state (at most 1 KB) and can do nothing but show or update the media notification and offer
  picture-in-picture. File and content access are off, universal/file
  URL access off, mixed content `NEVER_ALLOW`, Safe Browsing on.
- TLS errors are never bypassed: `onReceivedSslError` cancels and shows an error page.
- Top-level navigation only to http, https, `about:blank` and `data:` (the latter only from the address bar).
  `intent:`, `tel:`, `mailto:`, `market:` etc. need a user gesture and a confirmation dialog; `intent:` URIs
  are sanitised (no explicit component or selector). Everything else is dropped. Pop-ups need a user gesture.

## Ad blocking

Same design as the desktop (`core/src/blocker.rs`, `app/src/browser/inject.rs`):

- `rust/` (crate `ferrite-android`, cdylib, JNI via the `jni` crate) wraps Brave's `adblock` 0.13 with the
  same features as the desktop core. It does not depend on `ferrite-core`. Entry points
  (`create`, `shouldBlock`, `cosmetic`, `free`) catch panics. The crate is excluded from the desktop
  workspace (`Cargo.toml`).
- Lists (same URLs as the desktop: EasyList, EasyPrivacy, uBO filters, quick-fixes, unbreak) are downloaded in
  Kotlin with `HttpURLConnection` into app storage, refreshed when older than a day (on start/resume),
  and the engine is rebuilt on a background thread. uBO lists are trusted (permission bit 0). The scriptlet
  resources `resources/adblock/ubo-scriptlets.json` and the uBO licence are packaged as APK assets straight
  from `resources/adblock/`.
- Network: `shouldInterceptRequest` asks the engine for every subresource; blocked ones get a 403 response with
  an empty body (so scripts and images fire `error`). First party is the tab's current top URL. The shield
  button shows the count and "Turn off blocking on this site" (exceptions match the host and its subdomains,
  `www.` stripped).
- Scriptlets/CSS: `WebViewCompat.addDocumentStartJavaScript` (feature `DOCUMENT_START_SCRIPT`) registers the
  host-guarded script for the target origin before each navigation (own loads, `shouldOverrideUrlLoading`,
  page start); the previous handler is removed. The emulator test checks that it runs before the page's inline scripts.

## Sync

The engine is the workspace crate `sync/` (`ferrite-sync`); the design and protocol are in `docs/SYNC.md`.
`rust/src/sync.rs` puts a JSON interface around it, `rust/src/sync_api.rs` is its JNI, and
`app/src/main/kotlin/se/ferrite/browser/sync/` is the app side.

- Settings > Sync: scan the computer's QR code (or paste the text), see and remove devices, choose what is
  synced, "Sync now". The menu has "Send to device" and "Tabs from other devices" once a device is paired.
- The engine runs while a screen of Ferrite is visible (and 30 s after), and only when a device is paired.
  A page received then opens as a background tab. A toast tells when another device changed the search
  engine, homepage or ad blocking.
- "Receive pages in the background" (off by default) is a JobScheduler job about every 15 minutes on an
  unmetered network that connects for at most 20 s and shows received pages as notifications.
- Shared settings on Android: search engine, homepage, ad blocking and its site exceptions. The other shared
  settings do not exist here and are passed on untouched.
- Clearing the browsing history here also removes those entries from the other devices (it is synced data).
- Nothing of the app is backed up or transferred to a new phone (`res/xml/data_extraction_rules.xml`), so
  the sync keys are never copied.
- A page received in the background opens as a background tab, loaded when first shown. A dismissed
  notification loses that page. At most 50 pages wait (`MAX_PENDING` in `SyncManager.kt`).
- Not tested yet: scanning the QR code with a phone camera, pairing on a real home network, and background
  receive on a real phone. The CI emulator pairs with a test computer over the real protocol.
- Permissions: the camera is asked for only when scanning. No local network permission is needed with
  targetSdk 35; a move to targetSdk 37 needs `ACCESS_LOCAL_NETWORK` to be declared and asked for.
  No Wi-Fi multicast lock is taken: the phone broadcasts and the computer answers it directly.

## Video zoom

`resources/media/video-zoom.js` (shared with the desktop, injected at document start in every frame):
when a video is fullscreen, two fingers zoom and move the video itself instead of the page, like
"pinch to zoom" in the YouTube app. The zoom stays when the fingers are lifted and is used again for
the next video and the next fullscreen on the same site (the site's `localStorage`, key
`ferrite.videoZoom`). It snaps to the whole picture near 1x and to exactly filling the screen near
"fill"; a short label shows "Original", "Zoomed to fill" or the factor. The player's controls are not
zoomed, and a single tap still reaches them. Outside fullscreen a pinch zooms the page as before.

## Background play and picture-in-picture

`assets/media-bridge.js` runs at document start in every frame and reports the playing media element
(playing, audible, video size) to the app through `WebViewCompat.addWebMessageListener` (object
`ferriteMedia`, feature `WEB_MESSAGE_LISTENER`); the app answers with commands (play, pause, seek,
picture-in-picture layout). Settings > Video and audio has both switches (default on).

- **Background play:** when the app goes to the background (Home, another app, screen off) while a
  tab plays audible media, the WebView is not paused and `MediaService` (foreground service, type
  `mediaPlayback`) shows a media notification with rewind 10 s, play/pause, forward 10 s and close,
  plus a `MediaSession` for headset buttons and the lock screen. Close (or swiping the notification
  away) pauses the page. After 10 minutes paused the service stops itself. Muted or silent media pauses
  as before. The WebView pauses a playing video as soon as its window is hidden, so `FerriteWebView`
  keeps the window "visible" to the page while background play goes on. YouTube also pauses when the
  page becomes hidden, so on youtube.com and youtube-nocookie.com (and subdomains) the bridge keeps
  `document.hidden` false while background play is on.
  Android 13+ asks once for the notification permission; without it playback still continues.
- **Picture-in-picture:** while a video plays with sound, leaving the app (Home, gesture) opens a small
  window with only the video (auto-enter on Android 12+, `onUserLeaveHint` below), with rewind,
  play/pause and forward buttons. The menu item "Picture-in-picture" opens it directly. The page gets
  CSS that shows the playing video over the whole window and hides everything else; it is removed when
  the window is expanded. Closing the window pauses the video.

Any page can report "playing" and so keep running in the background, but only with the visible
notification, which the user can close; the setting turns it off.

## Limits (differences from desktop Ferrite)

- WebView, not CEF: the Chromium version is whatever the device's WebView provider has; no extensions,
  no Chromium UI features (no password manager), no Proton Pass.
- `WebResourceRequest` does not give the resource type; it is guessed from the file extension and `Accept`
  header (unknown = `other`), so rules that need `$xhr`/`$script` on extension-less URLs may not match.
- No `$removeparam`, redirect rules, procedural cosmetic filters or generic class/id hiding (as on the desktop).
- Only the main frame's host is covered by document-start scripts for scriptlets (same-origin frames included).
- Building the engine from the full lists takes some seconds and tens of MB of RAM on a phone; blocking starts
  once it is built (shield menu says "Filter lists are still loading").
- Desktop-site mode changes the user agent; sites with a mobile viewport meta tag may still lay out as mobile.
- A recreation of the activity (system theme change) reloads the tabs from their saved URLs.

## Build

Requirements: JDK 17, Android SDK (platform 35, build-tools 35), Rust with the Android targets and
[cargo-ndk](https://github.com/bbqsrc/cargo-ndk) plus an NDK for the native library.

```sh
cd android/rust
cargo test                                  # host tests
cargo ndk -t arm64-v8a -t armeabi-v7a -t x86_64 --platform 26 -o ../app/src/main/jniLibs build --release
cd .. && ./gradlew testDebugUnitTest assembleRelease
```

Without the `.so` files the app still builds and runs, with ad blocking reported as unavailable.
`cargo check --target aarch64-linux-android` in `rust/` type-checks the library without an NDK.
Emulator test: `./gradlew connectedDebugAndroidTest` (needs a device/emulator). The sync test is skipped
there; `ci/emulator-test.sh` (after `cargo build --release --example sync_peer` in `rust/`) runs the tests
with a sync peer on the computer that runs the emulator.

## Languages

English and Swedish. Every text comes from `res/values/strings.xml`, with the same names in
`res/values-sv/`; texts that stay the same in all languages are `translatable="false"`. Lint stops the
build on a missing or extra translation and on text written into a layout; `LocalizationTest` checks
`res/xml`, which lint does not. A new language needs its `values-*` folder and a line in
`res/xml/locales_config.xml` (Android 13+: the app's own language setting).

## CI and releases

`.github/workflows/ferrite-android.yml` runs on pushes and pull requests touching `android/**`,
`resources/adblock/**`, `sync/**`, the root `Cargo.toml` or the workflow: Rust fmt/clippy/tests, the NDK build, Kotlin unit tests, the
release APK, and an emulator smoke test (API 34, x86_64, the image without Google Play services). **It publishes only** when started manually
(Actions > ferrite-android > Run workflow) with `publish` ticked: it creates the GitHub release
`ferrite-v<ferriteVersion>` (version in `gradle.properties`, kept equal to the desktop version; the APK is added to the existing desktop release, which is created if missing) with `Ferrite-<version>.apk`, `Ferrite-<version>.apk.sha256`
and the notes from `RELEASE_NOTES.md`. Bump `ferriteVersion` and edit `RELEASE_NOTES.md` first; the version
code is derived from it.

## Signing

Android only installs an update if it is signed with the same key as the installed app. Add your key once,
most easily with `scripts/make-release-keys.sh android` (creates the keystore and stores the four secrets with
the GitHub CLI; see `docs/UPDATES.md`), or by hand:

```sh
keytool -genkeypair -keystore ferrite-release.jks -alias ferrite -keyalg RSA -keysize 4096 -validity 10000
base64 -w0 ferrite-release.jks      # copy the output
```

In GitHub: repository Settings > Secrets and variables > Actions > New repository secret, create
`ANDROID_KEYSTORE_BASE64` (the base64 text), `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS` (`ferrite`) and
`ANDROID_KEY_PASSWORD`. Keep the `.jks` file and passwords safe; losing them means users must uninstall to update.
Without the secrets the workflow signs with a key generated in the job and prints a warning in the job summary
(and in the release notes if published): such APKs cannot update each other.

## Licences

Ferrite: MIT. adblock-rust: MPL-2.0. ZXing and zxing-android-embedded (QR scanning): Apache-2.0. uBlock Origin scriptlets: GPL-3.0 (shipped as a data asset with
`LICENSE-uBlock-Origin.txt`, shown under Settings > About). EasyList/EasyPrivacy are downloaded at runtime.

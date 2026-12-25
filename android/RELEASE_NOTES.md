Ferrite for Android 0.9.0

An Android browser built on Android System WebView (Chromium). The engine is the one the phone's
WebView provider ships, so its Chromium version depends on the phone.

Browsing
- Tabs (switcher with titles and favicons, restored on restart), address bar with search (Google by
  default; DuckDuckGo, Bing, Startpage), suggestions from bookmarks and history.
- Bookmarks and history (SQLite) with search, downloads, find in page, desktop-site mode, file upload,
  pull to refresh, share, and a new-tab page with top sites. Dark theme follows the system.
- Per-site location, camera and microphone prompts, remembered.

Ad and tracker blocking
- Brave's adblock-rust with EasyList, EasyPrivacy and uBlock Origin lists and scriptlets (YouTube ads
  included), as on the computer. Per-site exceptions; the shield button shows the blocked count.

Video (from 0.6.0)
- Pinch a fullscreen video to zoom it; the zoom is kept for the site.
- Background play: audio and video keep playing when you leave the app or turn the screen off, with a
  media notification (back/forward 10 s, play/pause, close) and lock-screen and headset controls.
- Picture-in-picture when you leave the app while a video plays.
- Settings > Video and audio: background play and picture-in-picture, both on by default. Android 13+
  asks once for permission to show notifications.

Sync with the computer (new in 0.9.0)
- Pair with Ferrite on a computer: Settings > Sync, then scan the QR code the computer shows, or paste its
  text. Devices find each other on the same home network; there is no account and no server.
- Syncs bookmarks, history, open tabs, search engine, home page, ad blocking and its exceptions.
  "Send to device" in the menu sends the page you are on; "Tabs from other devices" lists the computer's
  open tabs.
- Clearing the browsing history here also removes those entries on the other devices. With History off,
  history is neither sent nor received.
- Pair only your own devices, and remove a lost one on every device it was paired with. Devices whose
  clocks differ by more than an hour do not connect.
- Ferrite's data is not copied when you move to a new phone; pair the new phone instead.
- The sync engine runs while Ferrite is on screen and for 30 s after. "Receive pages in the background"
  is off by default: about every 15 minutes on Wi-Fi, Ferrite connects for at most 20 s and shows received
  pages as notifications. A received page opens as a background tab when you first show it. A dismissed
  notification loses that page. At most 50 pages wait.
- The camera is asked for only when you scan.

Languages (new in 0.9.0)
- English and Swedish, following the phone's language. Android 13 and later can set a different language
  for Ferrite alone.

Updates
- Once a day Ferrite asks GitHub for a newer release with an APK and shows "Update available" in the menu.
  Nothing is installed silently.

Not tested yet: scanning the QR code with a phone camera, pairing with a computer on a real home network,
and background receive on a real phone. The CI emulator test pairs with a test computer over the real
sync protocol and gets a bookmark and a page.

Limits: no Proton Pass, no extensions.

Install: download `Ferrite-0.9.0.apk` and open it. Android asks once to allow installs from your browser or
file manager. Check the download against `Ferrite-0.9.0.apk.sha256`. This APK is signed with a throw-away
key: uninstall an earlier Ferrite first, which also removes its bookmarks and history.

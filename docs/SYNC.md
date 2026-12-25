# Sync between devices

Bookmarks, history, open tabs and some settings follow the user between Ferrite on computers and
Ferrite for Android, and a page can be sent to another device. There is no account and no server:
devices talk directly to each other on the home network. Off until the first device is paired.
History from workspaces with their own logins is synced; their open tabs are not. Not in Ferrite-mcp, and
private and AI windows are never part of it.

The engine is the crate `sync/` (`ferrite-sync`), used by the desktop (`core/`, `app/`) and by
Android (`android/rust`, over JNI). It knows nothing about SQLite, CEF or Android.

## Security

- **Identity**: each device has an X25519 key pair, made at the first pairing, in `sync/identity.json`
  (0600; app-private storage on Android). A device is its public key.
- **Pairing**: the computer shows a QR code (also as text to copy):
  `ferrite-sync:1?k=<public key>&s=<secret>&a=<ip:port,...>&n=<name>`. The secret is 32 random
  bytes, valid 5 minutes and for one device. The other device connects with
  `Noise_IKpsk2_25519_ChaChaPoly_BLAKE2s`: it knows the computer's key from the code, and the secret proves
  that it saw the code. Both then store each other's key. Failed attempts are not counted: the secret is too
  long to guess, and a counter would let anyone who knows the computer's public key void every code.
  The name a device shows is the computer's host name, or the phone's model.
- **Every later connection**: `Noise_IK_25519_ChaChaPoly_BLAKE2s`. The computer refuses keys it has not paired
  with, before anything is sent. Prologue: `ferrite-sync/1`.
- **Replays**: the first handshake message of a later connection carries the sender's time (8 bytes,
  milliseconds, big-endian) in its encrypted payload. The computer answers nothing to one that is more than
  an hour from its own clock or that it has had before (at most 4096 are remembered, in memory, so after a
  restart a recording less than an hour old gets the second handshake message and nothing more). Discovery
  queries are treated the same way. Pairing is not affected.
- So devices whose clocks differ by more than an hour do not connect. The computer that is connected to
  says so ("... its clock and this computer's differ by more than an hour"); the one that connects cannot
  tell. A very old recording played back also causes that message.
- Nothing is readable on the network, and there is no third party. On the devices themselves the data is
  stored as before (browser data is not encrypted at rest by Ferrite).
- The listener runs only while at least one device is paired or a code is shown. It accepts only peers with
  a private or link-local address, at most 3 connections per address and 8 in all that have not yet proven
  a key, at most 16 of paired devices, a handshake within 10 s, and messages up to 4 MiB.
  Web pages can reach local ports, so everything before a finished handshake is treated as hostile:
  nothing is answered to bytes that are not a valid handshake.
- What a paired device sends is still checked: only http(s) addresses, length limits, known settings with
  valid values, values nested at most 16 deep, visit and send times at most a day ahead, counts that fit
  32 bits. The replica holds at most 200 000 records and 32 MiB. A sent page is opened as an ordinary page,
  never as `ferrite://`, `file:` or `javascript:`.
  The one internal address accepted is the homepage `ferrite://newtab/`, which is the default.
- **A paired device is trusted with your data.** It can delete bookmarks and history on every device and
  change the shared settings (the browser says when the search engine, home page or ad blocking is changed
  from elsewhere). The only copy kept is the bookmarks as they were before the first sync
  (`sync/bookmarks-before-sync.json`). Do not pair a device you do not control.
- **A lost device** must be removed on every device it was paired with: each one accepts it on its own.
- On Android nothing of the app is backed up or transferred to a new phone, so the keys are not copied.

## Finding each other

TCP and UDP port 47653 on the computer (another port if it is taken); its firewall must let both through. The phone first tries the addresses it
knows. If none answers it broadcasts a UDP query: `FSQ1`, a 16-byte nonce, the time
(as in the handshake) and `BLAKE2s(key = pair key, nonce | time)`. A computer that has a pair key that fits
answers with `FSA1`, the nonce, its TCP port and `BLAKE2s(pair key, nonce | port)`. The pair key
is derived from the pairing's handshake hash.

The content is unreadable to others and only a paired computer answers, but traffic is not hidden: someone on
the network can see that two addresses talk on this port, when a phone asks for its computer and which
computer answers, and so work out which devices belong together. A computer only broadcasts if it has itself
pasted another computer's code (it then looks for that computer like a phone does).

## Data

A **record** is `{c, id, v, t, d}`: collection, id, value (JSON; null = deleted), time, device. Time is a hybrid
logical clock (ms * 2^16 + counter; more than 24 h ahead of the own clock is refused). A device's clock follows
the stamps it receives at most 5 minutes past its own time; a change to a record is in any case stamped above
the version it replaces.
The greater `(t, d)` wins, for the whole record. Merging is therefore commutative, associative and idempotent.

| Collection | Id | Value |
|---|---|---|
| `bookmarks` | see below | `{kind, parent, title, url, pos}` (`url` empty for folders); parents are ids or the roots `bar`, `other` |
| `history` | hash of the URL | `{url, title, last, count}`; the last 90 days, at most 5000 |
| `tabs` | device | `{name, kind, at, tabs: [{url, title}]}`; written only by that device, at most 500 |
| `settings` | key | the value; only the shared keys below |
| `sent` | random | `{to, from, url, title, at}`; deleted by the receiver when shown |

Shared settings: `search_engine`, `custom_search_url`, `homepage`, `adblock_enabled`,
`adblock_exceptions`, `send_do_not_track`, `theme`, `color_theme`. A device ignores what it does not know, but
keeps and passes it on. The user chooses per device which collections take part (not `sent`).

Open tabs of workspaces with their own logins are left out; their history is synced. Clearing or deleting
history on one device removes those entries on the others.

**Switched off.**

- **History** off means not stored, not sent and not received. The visits and titles are removed from the
  replica (only the deletions stay, as hashes of addresses, so that they still count); clearing the history
  meanwhile leaves nothing there. A device paired while it is off gets none, and a device with History off no
  longer passes history on between two others. The browser's own history is not touched.
- **Open tabs** off: this device's list is withdrawn, the others' lists are removed and neither kept, shown
  nor passed on. Pages can then only be sent to directly paired devices.
- **Bookmarks** and **settings** off: the local data is left alone and nothing is applied to it, but the
  records are still kept in the replica and passed on to other devices, as before.

Switching history or tabs on again asks every peer for everything again (the position received from each is
set to 0 and connections are made anew). History deletions are sent again, a row older than a deletion is
removed, and between two versions of a page the newer visit wins; visits cleared here while it was off come
back from the devices that still have them.
Because everything is sent again, a bookmark deleted here more than 180 days ago can come back from a device that
never got the deletion.

**Replica.** Each device keeps all records in `sync/replica.json` with a random `epoch` and gives each record it
stores a growing local `seq` (at least the time in milliseconds, so that a replica restored from a backup does
not reuse numbers). A peer remembers `(epoch, seq)` of the last change it got, and asks for what is newer.
So changes also travel through a third device. The numbers received are kept in `replica.json` too, so they are
never ahead of the records. A peer with another epoch, or that asks from 0, gets everything, including what came
from it. Deleted records are forgotten after
180 days. A peer that was away longer than that still gets only what is newer than the number it has, and sends
the same way: records unchanged since the last sync are never sent again, so what was deleted meanwhile does not
come back. (It stays on the device that missed the deletion; a third device that newly pairs with that one can
bring it back.) Forgetting the last peer throws the replica away.

**Local data.** The browser's own database stays the truth for the user. There are no hooks in the code that
changes bookmarks; instead one step, under one lock:

1. *Scan*: compare local data with the replica. New or changed rows become records; records without a row
   become deletions.
2. *Merge* what the peer sent.
3. *Apply* the difference to the local database, in one transaction.
4. Save the replica.

Each record also notes whether the local database has had it; only such a record can be seen as deleted. So a
collection that was switched off and on again, or history that fell off the end of the list, deletes nothing.

The order matters: if the program dies between 3 and 4, the next scan sees rows it already knows by id and
nothing is lost. The other order would turn unapplied bookmarks into deletions on every device.

- **Lost databases.** The database holds a random instance id that the replica remembers. If they differ (new,
  restored or recreated database) the replica is thrown away and the device starts as new, so an empty database
  can never delete the bookmarks of other devices.
- **The first sync** merges, it never deletes: nothing is scanned as deleted before the first merge is applied,
  and during the first exchange with a peer a deletion it sends does not remove a bookmark or history entry that
  is here; ours is stamped anew and goes back to it. Before it the bookmarks are saved to
  `sync/bookmarks-before-sync.json`.
- **A newcomer's values lose.** What a new replica finds in the database before its first merge is stamped as very
  old (time 2 on the computer that shows its first code, otherwise 1), so joining does not overwrite the others'
  settings or titles.
- **Bookmark ids** are made from kind, folder path and URL when a bookmark is first seen (with a counter if taken), so
  the same bookmark on two devices becomes one. Afterwards the row keeps its id (column `sync_id`) when it is renamed
  or moved.
- **Order** is a string key between the neighbours' keys (`pos`), so moving one bookmark changes one record.
- **Trees stay trees.** Two devices can move folders into each other, or one can delete a folder that the other adds to.
  A record whose parent is missing or part of a loop is shown under `other`; its record is not changed. So are
  folders deeper than 100.
- **Local-only bookmarks** (`javascript:`, `file:`, ...) are not synced, keep their place, and move to `other` if
  their folder is deleted elsewhere.
- **Android** has a flat list with one row per URL. It shows all bookmarks, changes only title and deletion of records it
  knows (all with that URL), keeps their folders, and adds new ones under `other`. Before its first merge it
  adds none, so that a page the computer has in a folder is not duplicated under `other`.

## Desktop browser

`app/src/browser/sync.rs` owns the service and `core/src/sync_data.rs` reads and applies the database. The engine
holds its lock while it calls the host, so the host never waits for the UI thread (it has its own database
connection, and reads open tabs and settings from a snapshot) and the UI thread never calls the engine (a worker
thread does).

- A change from another device to the search engine, home page or ad blocking is announced with one toast.
  (The sender is not named: the browser is not told it.) Android shows the same toast while it is in use.
- Pages sent here open as background tabs that load when first shown; at most 50 at a time and at most 50
  waiting, older ones are dropped.
- A synced history entry keeps its count and last visit but is one visit row here (the History page lists visits).
  Deleting visits therefore lowers the count by the number removed.
- The instance id the host reports is the database's random id plus the file's inode, so that a copy put back from a
  backup also counts as another database.
- The profile database (`ferrite.sqlite`) is upgraded to version 2 (`user_version`). An older Ferrite cannot
  read it afterwards. The files are in `<profile>/sync/`: `identity.json`, `replica.json` and, before the
  first sync, `bookmarks-before-sync.json`.
- Debug builds only: `FERRITE_SYNC_LOOPBACK=1` allows pairing over loopback and `FERRITE_SYNC_PORT` picks the port,
  for two instances on one machine.

## Protocol

After the handshake: messages of a 4-byte length and Noise frames, each message one JSON object.

- `hello {proto, name, kind, epoch, have: {epoch, seq}}` both ways; `seq` 0 asks for everything.
- `changes {records, seq, more}`, at most 500 records or 1 MiB each; answered by `ok {seq}` once applied and saved.
- `bye`, and `ping` every 30 s. A connection stays open while the app is in use, and `changes` are sent as they
  happen (gathered for 2 s), so a sent page arrives at once.

The phone connects, computers listen (IPv4). Two computers pair by pasting the code; then the one that pasted connects.
When Ferrite for Android is not in use it connects about every 15 minutes on Wi-Fi if the user has turned on
"Receive pages in the background", and shows received pages as a notification. A received page is a background tab, loaded when it is first
shown; a dismissed notification loses that page. At most 50 pages wait (`MAX_PENDING`).

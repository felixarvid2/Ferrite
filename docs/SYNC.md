# Sync between devices

Bookmarks, history, open tabs and some settings follow the user between Ferrite on computers and
Ferrite for Android, and a page can be sent to another device. There is no account and no server:
devices talk directly to each other on the home network. Off until the first device is paired.
Not in Ferrite-mcp, and private and AI windows are never part of it.

The engine is the crate `sync/` (`ferrite-sync`), used by the desktop (`core/`, `app/`) and by
Android (`android/rust`, over JNI). It knows nothing about SQLite, CEF or Android.

## Security

- **Identity**: each device has an X25519 key pair, made at the first pairing, in `sync/identity.json`
  (0600; app-private storage on Android). A device is its public key.
- **Pairing**: the computer shows a QR code (also as text to copy):
  `ferrite-sync:1?k=<public key>&s=<secret>&a=<ip:port,...>&n=<name>`. The secret is 32 random
  bytes, valid 5 minutes, for one device, and void after 5 failed attempts. The other device connects with
  `Noise_IKpsk2_25519_ChaChaPoly_BLAKE2s`: it knows the computer's key from the code, and the secret proves
  that it saw the code. Both then store each other's key.
- **Every later connection**: `Noise_IK_25519_ChaChaPoly_BLAKE2s`. The computer refuses keys it has not paired
  with, before anything is sent. Prologue: `ferrite-sync/1`.
- Nothing is readable on the network, and there is no third party. On the devices themselves the data is
  stored as before (browser data is not encrypted at rest by Ferrite).
- The listener runs only while at least one device is paired or a code is shown. It accepts only peers with
  a private or link-local address, at most 8 connections, a handshake within 10 s, and messages up to 4 MiB.
  Web pages can reach local ports, so everything before a finished handshake is treated as hostile:
  nothing is answered to bytes that are not a valid handshake.
- What a paired device sends is still checked: only http(s) addresses, length limits, known settings with
  valid values. A sent page is opened as an ordinary page, never as `ferrite://`, `file:` or `javascript:`.

## Finding each other

TCP and UDP port 47653 on the computer (another port if it is taken). The phone first tries the addresses it
knows. If none answers it broadcasts a UDP query: `FSQ1`, a 16-byte nonce and
`BLAKE2s(key = pair key, nonce)`. A computer that has a pair key that fits answers with `FSA1`, the nonce,
its TCP port and `BLAKE2s(pair key, nonce | port)`. The pair key is derived from the pairing's handshake hash, so
others on the network cannot tell which devices belong together. The computer never broadcasts.

## Data

A **record** is `{c, id, v, t, d}`: collection, id, value (JSON; null = deleted), time, device. Time is a hybrid
logical clock (ms * 2^16 + counter, never behind anything seen; more than 24 h ahead of the own clock is refused).
The greater `(t, d)` wins, for the whole record. Merging is therefore commutative, associative and idempotent.

| Collection | Id | Value |
|---|---|---|
| `bookmarks` | see below | `{kind, parent, title, url, pos}`; parents are ids or the roots `bar`, `other` |
| `history` | hash of the URL | `{url, title, last, count}`; the last 90 days, at most 5000 |
| `tabs` | device | `{name, kind, at, tabs: [{url, title}]}`; written only by that device, at most 500 |
| `settings` | key | the value; only the shared keys below |
| `sent` | random | `{to, from, url, title, at}`; deleted by the receiver when shown |

Shared settings: `search_engine`, `custom_search_url`, `homepage`, `adblock_enabled`,
`adblock_exceptions`, `send_do_not_track`, `theme`, `color_theme`. A device ignores what it does not know, but
keeps and passes it on. The user chooses per device which collections take part (not `sent`).

**Replica.** Each device keeps all records in `sync/replica.json` with a random `epoch` and gives each record it
stores a growing local `seq`. A peer remembers `(epoch, seq)` of the last change it got, and asks for what is newer.
So changes also travel through a third device. Deleted records are forgotten after 180 days; a peer that was away
longer than that (or has another epoch) gets everything, and its own old records do not come back:
it sends only records newer than its last sync.

**Local data.** The browser's own database stays the truth for the user. There are no hooks in the code that
changes bookmarks; instead one step, under one lock:

1. *Scan*: compare local data with the replica. New or changed rows become records; records without a row
   become deletions.
2. *Merge* what the peer sent.
3. *Apply* the difference to the local database, in one transaction.
4. Save the replica.

The order matters: if the program dies between 3 and 4, the next scan sees rows it already knows by id and
nothing is lost. The other order would turn unapplied bookmarks into deletions on every device.

- **Lost databases.** The database holds a random instance id that the replica remembers. If they differ (new,
  restored or recreated database) the replica is thrown away and the device starts as new, so an empty database
  can never delete the bookmarks of other devices.
- **The first sync** merges, it never deletes: nothing is scanned as deleted before the first merge is applied.
  Before it the bookmarks are saved to `sync/bookmarks-before-sync.json`.
- **Bookmark ids** are made from kind, folder path and URL when a bookmark is first seen (with a counter if taken), so
  the same bookmark on two devices becomes one. Afterwards the row keeps its id (column `sync_id`) when it is renamed
  or moved.
- **Order** is a string key between the neighbours' keys (`pos`), so moving one bookmark changes one record.
- **Trees stay trees.** Two devices can move folders into each other, or one can delete a folder that the other adds to.
  A record whose parent is missing or part of a loop is shown under `other`; its record is not changed.
- **Android** has a flat list with one row per URL. It shows all bookmarks, changes only title and deletion of records it
  knows (all with that URL), keeps their folders, and adds new ones under `other`.

## Protocol

After the handshake: messages of a 4-byte length and Noise frames, each message one JSON object.

- `hello {proto, name, kind, epoch, have: {epoch, seq}}` both ways.
- `changes {records, seq, more}`, at most 500 records or 1 MiB each; answered by `ok {seq}` once applied and saved.
- `bye`, and `ping` every 30 s. A connection stays open while the app is in use, and `changes` are sent as they
  happen (gathered for 2 s), so a sent page arrives at once.

The phone connects, computers listen. Two computers pair by pasting the code; then the one that pasted connects.
When Ferrite for Android is not in use it connects about every 15 minutes on Wi-Fi if the user has turned on
"Receive pages in the background", and shows received pages as a notification.

# Design T9d.1, files: every file Yori keeps, under the flow

Part of [versioning.md](versioning.md) (promises 2, 8 and 10).

## The rule

- **A binary file keeps its header and continues its own number once.**
  Today's headers stay: a bare big-endian `u32` (the state files and the
  structure file) or an eight-byte magic then a big-endian `u32` (history
  and the chat files). Under the flow that number is the file's **file
  major**, and its body is a Protocol Buffers message. The first number
  after today's is the first major of the flow, so a 0.1.1 build sees a
  newer format and leaves the file alone (it does so for every one of
  these files today), and 0.1.2 never mistakes a legacy body for a new one.
  Reusing 1 would collide: eight chat files and the structure file are at
  1 today, and history reads 1 as its first format.
- **Field 1 of every file's top message is `repeated string required`**:
  the features a reader must know to read the file at all. The top
  message is marked `option (yori.file) = "<kind>";` with its kind's name
  (below; never empty), one per kind in a package (each major's package
  may hold the same kind), and the schema check holds its field 1. Every
  other message of a `yori.files.m<major>` package is held by another:
  one nothing holds must be a top message or a **record**, marked
  `option (yori.record) = "<kind>";`: a message written on its own inside
  its kind's file (a history entry), never held by another. A reader
  lacking one leaves the file alone, says so, and never writes it; a
  successor lacking one is refused the hand-over (the design's check 2).
  A feature is required only for a change an older release must not
  ignore; everything else is a plain addition.
- **A text file keeps its own key as its major**, as it is: `format` in
  `trust.json` and `trust-aside.json` (1), `version` in the app's
  `layout.json` (3). No new key for it: `"version": 1` would read as the
  layout's first format to a 0.1.1 app. Like a binary file, it carries
  `"required": [...]`, its features, with the same rule: a reader lacking
  one leaves the file alone and says so, and the hand-over check covers it.
  For `trust.json` that means nobody is let in until a release that reads
  it runs: it fails closed. A text file has no schema to carry its kind's
  name, so its kind is named where its reader is: `trust` for
  `trust.json`, as the daemon's status and a successor's `FileReading`
  call it.
- **Kept as they are:** layouts fixed by a signature or a standard,
  opaque bytes of a library, small unversioned files whose layout never
  changes, caches rebuilt when unreadable, and files people write.
- **Every file kind has a name** (`sessions`, `history`, …), used in
  `Successor`'s `FileReading` and in what a daemon says about a file it
  left alone: its top message's `yori.file`.
- **A file kind's schema lives in the crate that owns the kind** (the
  daemon's files in the daemon crate, never in the published
  `yori-proto`, which holds the keeping helpers and the frozen legacy
  types), in the shared package `yori.files.m1`. Only its top message and its records
  sit at the package's top level; every other message is nested inside
  the message that uses it, so two kinds' names never clash, and the
  schema check refuses any other top-level message in a file schema.
- **What a daemon left alone, and what it keeps unseen, is said to the
  owner's clients**, not only logged: its status names each file kind it
  left alone and why (a newer major, or the features it lacks), and
  `Structure` and `Pins` say how many tabs and pinned items it keeps
  without showing them.

## Every file kind

Homes: `Y` is `YORI_HOME`, `A` the app's home, `C` the app's config
folder, `R` a relay's home. "FF" is the magic-and-number header, "SF" the
bare number.

| File (kind) | Today | Under the flow |
|---|---|---|
| `Y/state/restart.state` (restart) | SF 15, postcard; holds the terminal library's snapshots with their own number | SF **16**, protobuf; snapshots stay opaque bytes beside their own number, so a library change that the earlier release can't read is a required feature |
| `Y/state/terminals.state` (terminals) | SF 15, postcard | SF **16**; each record holds its holder's major |
| `Y/state/sessions.state` (sessions) | SF 15, postcard | SF **16** |
| `Y/state/screens/*.screen` (screen) | SF 15, raw redraw bytes, written once | SF **16**, `SavedScreen { required; bytes redraw }`; written once, so never rewritten, except that a 0.1.1 screen is written at 16 when the daemon first starts on it |
| `Y/state/structure.state` (structure) | SF 1, postcard | SF **2** |
| `Y/state/history/*.log`, `*.typing.log` (history) | FF `yorihist` 2 (reads 1–2); length-prefixed postcard entries, appended | FF **3**; a length-prefixed `HistoryHeader { required; name }`, then length-prefixed entries. An entry never changes once written, so a whole rewrite copies kept entries' bytes as they are. Every entry's number and time are its fields 1 and 2, read even from an entry this release doesn't understand, so it keeps its place and its number is never used again |
| `Y/state/chat-relay/<s>/hot` (chat-relay-hot) | FF `yorichat` 1 | FF **2** |
| `…/cold-<gen>` (chat-relay-cold) | FF `yorichgr` 1; holds the relay key's binding | FF **2**; the binding stays its signed bytes |
| `…/<order>.item` (chat-relay-item) | postcard, no header, in its cold file's format | FF `yoriitem` **2**; under a format-1 cold file, an item starting `yoriitem` is format 2 (no 0.1.1 item can), any other legacy, so a conversion cut short reads back |
| `Y/chat/chats/<c>/state` (chat-state) | FF `yorihome` 1; holds signed messages and the group's state | FF **2**; signed messages and group state stay bytes |
| `Y/chat/let-in` (chat-let-in) | FF `yorilets` 1 | FF **2** |
| `Y/chat/machines/…/chats` (chat-chats) | FF `yorichts` 1 | FF **2** |
| `…/known` (chat-known) | FF `yoriknow` 1 | FF **2** |
| `…/cannot-follow` (chat-cannot-follow) | FF `yoricant` 1 | FF **2** |
| `…/kept/<c>/<step>` (chat-kept) | FF `yorikept` 1, written once per name; holds signed messages | FF **2**, written once |
| `…/stillborn/<n>` (chat-stillborn) | FF `yoristbn` 1; holds a signed message | FF **2** |
| `Y/state/setup.state` (setup) | none | SF **16** from the start. The one kind no successor has to read (`NEEDED_BY_NO_SUCCESSOR`): a release without it ignores the file and only stops keeping what was set up up to date, so going back to one is never refused for it |
| `Y/trust.json` (trust) | JSON, `format` 1 | 1; unknown keys and enum values kept (below) |
| `Y/trust-aside.json` | JSON, `format` 1 | 1, written as today; it goes with legacy |
| `A/layout.json` (the app) | JSON, `version` 3, reads 1–3 | 3; unknown keys and enum values kept |
| `Y/update.json` | JSON, no number; written by `yori update`, read by the daemon | no number (unreadable reads as "no record", which is harmless); unknown keys and enum values kept |
| `Y/chat/key` | signed layout, its label says `v1` | as is: a change is a new label and a new file |
| `Y/chat/key-packages/*` | the group library's own encoding | as is, opaque; a library change to these bytes is caught by the golden bytes and counts as incompatible |
| `…/pieces/*` | the sealed piece as received, signed | as is |
| `…/sent`, `…/gone`, `Y/chat/forgotten/*` | eight-byte big-endian numbers | as is |
| `…/chat`, `…/waiting`, `Y/chat/lock`, `Y/chat/clients/*` | an id's bytes, or empty | as is |
| `Y/device.key`, `Y/chat-relay.key`, `R/relay.key` | PEM, or 32 raw bytes | as is |
| `Y/daemon.lock` | its pid as text, read by every release | as is |
| `Y/daemon.started` | pid and how, as lines | as is (an unknown "how" already reads as none) |
| `Y/state/worktrees.json`, `worktree-sizes.json`, `worktree-generation`; `A/machines/*.json` | caches, rebuilt when unreadable | as is: a cache needs no major |
| `Y/config.toml`, `C/settings.toml`, `C/keys.toml`, themes; the relay's limits file | written by people (the app edits one line of `settings.toml` in place) | as is: no major; an unknown key is said and ignored, as today |
| `A/connect-*.events` | JSON lines from `yori connect` to the app | output that crosses releases ([versioning-crossing.md](versioning-crossing.md)) |
| Logs, `*.corrupt-*`, `builds/`, sockets, screenshots | never read back as data | as is |

## Keeping what a release doesn't understand

Promise 2 holds only if a rewrite carries forward what the writer doesn't
know. The Protocol Buffers library this codebase uses skips unknown fields
on reading and so drops them on writing, and serde drops unknown keys.
Two helpers, each one place for its rule, do the carrying:

**Binary files: `Kept<T>`** (in `yori-proto`, beside the wire types).
Reading decodes the body twice: into the generated type, and into a
dynamic message built from the schema's descriptors (prost-reflect, whose
dynamic messages keep unknown fields; the descriptors are generated with
the code). Writing encodes the new value as a dynamic message and copies
in, recursively, every unknown field of what was read:

- a singular message field: its unknown fields, recursively;
- a repeated message field: item by item, matched by the item's key, the
  field marked `[(yori.key) = true]` in the schema (a terminal's id, a
  session's id); a map: by its key. An item removed since is gone with its
  unknown fields; a new item has none;
- **an item this release can't turn into its own type** (an enum value or
  a `oneof` case it doesn't know) is kept as the bytes it was read as,
  written back unchanged, and never acted on: a terminal record of a kind
  this release doesn't know is listed as not understood, not dropped.
  So is one holding a path that release holds as text and that isn't
  UTF-8 (a path it holds as a path, a socket's or a cgroup's, is read as
  its bytes): a `bytes` field a release
  holds as text is marked `[(yori.text) = true]` in the schema, and a
  value of it that isn't UTF-8 makes the item one that release can't
  understand, decided where every item is, at each read (the read back
  after a write too), never by a kind's own conversion;
- **a record that never changes once written** (a history entry, a screen,
  a kept chat message) is copied as its bytes, never encoded again; a
  record this release can't understand is skipped and copied the same
  way, while every other record of the file is read.

Keys are keys: a body whose list holds two items with the same key is
refused as malformed, and a write whose new item has a kept item's key
fails. A rewrite never drops a change silently: what it can't apply fails
the write, saying why. The helper also writes `required`: every feature
marked on a case or value set in what it writes, kept parts included, so a
kind never works it out by hand, and a new file is written through the
same helper.

The schema check refuses a repeated message field in a file schema whose
items have no key field, so every list can be matched.

**Changes an older release can't keep for itself.** Kept unknown fields
come back after what the older release wrote, so where both set the same
thing, the newer one's kept value wins on reading. For a plain field that
can't happen (the older release doesn't know it), but for a `oneof` it
can: an older release can't tell that an unknown field belongs to a
`oneof` it changed. So, in file schemas, held by the schema check:

- a `oneof` may gain a case, and an enum a value, within a major only
  inside the items of a keyed list, a map's values or a record (one an
  older release can't understand is kept whole as bytes, so it never
  changes it), or behind a required feature (an older release doesn't read
  the file at all);
- a `oneof` has its message to itself: no other field beside it, so an
  unknown field next to an unset `oneof` is always a case not known;
- there, inside a keyed list's item, a map's value or a record, an item
  whose `oneof` arrived unset while unknown fields are present is not
  understood: kept whole as its bytes, never changed. Elsewhere a new case
  always needs a required feature, so a reader past `required` knows every
  case, an unset `oneof` is really unset, and the message is read and
  written as any other (owner, 2026-12-09);
- enums are open in the library: a singular enum's number this release
  doesn't know is held as that number and written back as it was.

Two more rules, for review rather than the check: new data about an item
goes inside the item, never in a list of its own keyed by the item's id
(an older release removing the item would leave the other entry behind);
and in an ordered list (tabs, pins) an item kept as bytes keeps its place,
after the item it followed when read, or after the nearest earlier one
still there if that one has gone.

**Text files: two serde types** (in `yori-proto`, which the app and
`yori-net` both depend on, used by `trust.json` and the app's layout): `OtherKeys`, a `#[serde(flatten)]` map of the keys a
struct doesn't know, on every struct of a file that is rewritten; and
`OrUnknown<T>`, an untagged choice of `T` or the raw JSON value, on every
enum, so a variant this release doesn't know is kept and written back, and
never again moves `trust.json` aside and leaves nobody trusted, as an
unknown variant does today. A known variant that is malformed is kept the
same way, rather than refusing the file: accepted, because an entry kept
as unknown is never acted on. In `trust.json` it grants nothing: a key
behind an entry this release can't understand isn't let in. `OtherKeys`
goes in every struct variant's data too. A text file's integers stay
within 64 bits, a rule for review, and floats are read exactly (the JSON
library's exact float reading), so every value a release writes comes back
the same; a number written by hand outside that range may come back as a
float (owner, 2026-12-09).

**A fresh item at a kept key replaces it.** When a release writes its own
item at a key that an item it keeps without understanding holds, its item
replaces the kept one, and the kind logs it, so no change is dropped
silently; two of its own items at one key are still refused. A kind whose
own item would be poorer than the kept one (a terminal a later release
started) doesn't write at that key (owner, 2026-12-09).

**Records' features.** Writing a record returns its bytes and the features
marked on the cases and values set in it, worked out by the same rule as a
body's; the kind adds them to its file's `required`, rewriting the header
when one is new.

## Legacy readers

0.1.2 reads every file 0.1.1 reads, not only its newest format, because
files written by earlier releases are still on disk (screens are written
once; history files only when their session changes):

- state: `restart` formats 1–15, `terminals` up to 15 (format 4's sessions
  moved as today), `sessions` 5–15, `screens` up to 15, `structure` 1;
- history 1 (decoded in its older protocol shape, as today) and 2;
- every chat file at 1, and items of a format-1 cold file;
- `trust.json` and `layout.json` as today.

They are written against `yori_proto::legacy` and the client's frozen chat
file types ([versioning-crossing.md](versioning-crossing.md)),
convert to Yori's own types, and are deleted with legacy. A file a legacy
reader read is written in its file's major before the daemon or client
answers anyone.

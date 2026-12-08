# yori-chat

A chat: an end-to-end encrypted group of devices, its keys, its rules and
its messages. The group cryptography is MLS (RFC 9420)
through `mls-rs`; nothing here is our own cipher.

It decides only. It knows no sessions, daemons, network or files: a chat
is a group with the id whoever relays it gives, the devices in it, and
whoever relays it.
Bytes go wherever the caller carries them, state goes to stores the
caller gives in, and time comes from a clock the caller gives in.

## What is in it

- **Keys.** A home's chat key (`ChatKey`) and a relay's relay key
  (`RelayKey`), both Ed25519, each signed once by its home's device key
  (`bind`). Others see a `Device` or a `RelayIdentity`, which exist only
  with a signature that holds. A relay key is never taken for a chat key.
- **The identity check and the rules** MLS runs on every change: a key
  its device didn't sign is refused, when adding and when taking
  another's commit; only a device in the chat may add one; the relay may
  ask for a removal and nothing else; no commit comes from outside.
- **A device's side.** `Home` (the chat key, the stores, the clock) makes
  key packages and creates, joins and loads chats. `Chat` sends,
  receives, adds, removes, commits what waits, and passes the chat's
  history on to a newcomer.
- **The relay's side.** `ChatRelay` follows a chat's public state: it
  checks each change, orders commits one to an epoch, and asks for a
  device to be removed. It holds no key that opens a message.
- **Messages.** `Text` (UTF-8, at most 4 KiB, kept as sent: not safe to
  print as it is) inside a `ChatMessage` signed by its sender's chat key
  with a counter and the sender's time, so it proves itself live, kept,
  or in a newcomer's history.

Every outcome is a value to branch on: `Received`, `Taken`, `Change`,
and `Error` with its `Refusal`.

## How a client uses it

1. Keep the chat key (`ChatKey::secret`, never printed) and its binding
   (`Device::to_bytes`), and give `Home::new` the three stores
   (`yori_chat::store`): the MLS library's `GroupStateStorage` and
   `KeyPackageStorage` (a store on disk keeps a key package's secrets as
   `store::key_package_to_bytes` gives them), and `SentCounters`. One client of a home at a
   time, under the caller's lock.
2. To be let into a chat, hand out `Home::key_package`; join with the
   welcome (`Home::join`, naming the relaying machine's device key).
   `Joined::added_by` is the device that added this one. Take a welcome
   only when one is expected (see "What the caller must check").
3. To let a device in, `Chat::add` its key package for exactly the device
   key that was let in. Send the commit to the relay; apply it by taking
   it back (`Chat::receive`); only then pass the welcome on, and then
   `Chat::seal_history` for the newcomer. The newcomer gathers the pieces
   in a `History::from(added_by)` with `Chat::open_history`, before its
   first commit, until `History::is_complete`.
4. `Chat::send` returns the ciphertext for the relay and the message to
   keep (a device can't open its own). On `Error::CommitRequired`, or as
   soon as a proposal is received, `Chat::commit`.
5. If another device's commit comes back first, `Received::Commit` says
   this device's own was dropped (`OwnCommit::Dropped`): build the change
   again. If the relay refused it for good, `Chat::withdraw`. A commit the
   relay ordered that `Chat::receive` refuses, and that
   `Chat::is_current_commit` says is for this device's epoch or a later
   one, is a change this device can never follow the chat past: give the
   chat up rather than wait.
6. If the store refuses a write, the step fails and that `Chat` answers
   `Error::StoreBehind` from then on: what it holds in memory is ahead
   of the store and may be more than the caller was told. Drop it,
   `Home::load` the chat, and take again what the failed step took.
7. On `Received::Removed`, delete the chat's state from the store (the
   messages kept are the caller's own). A later welcome for that id is
   refused while the state is there.

Whatever a `Chat` returns as bytes for others is returned only after the
state that made it is in the store, and a chat is open once in a home:
sealing twice from one stored state can't be done through this API.

## What the caller must check

This crate checks keys, signatures and the rules. It can't know these:

- **Whether a welcome is expected.** `Home::join` refuses a welcome
  whose id the store already holds, so no welcome replaces a chat the
  home has. A welcome for an id it doesn't hold is joined: the caller
  takes one only for a chat it is waiting to be let into (a session it
  has a role in and no chat state for), from the relay of that session.
  When the home was let in by a device it knows (an invite, pairing),
  the caller also requires `Joined::added_by` to be that device.
- **Whose history to take.** `History::from` names the one device whose
  pieces are taken: give it `Joined::added_by`.
- **What a history proves.** Complete, it is what that one device
  passed on: each message signed by the chat key of the device it
  names, no piece twice or out of place. Which messages, in what order,
  and whether a sender no longer in the chat ever was in it
  (`History::senders_not_in_chat`) are that device's word. A piece is
  refused as repeated only by the `History` that took it.
- **Roles.** Whether a device may be in the chat at all is the
  daemon's fact; `Chat::add` adds exactly the device key it is given.
- **Names.** A chat's id is at most `MAX_CHAT_ID` bytes: a welcome or a
  public state naming a longer one is refused (`IdTooLong`) before
  anything is kept, so a caller may name folders and files by it.

## How a relaying machine uses it

1. Keep a relay key and its binding (`RelayKey::bind`), and give every
   client its `RelayIdentity`: a chat is created naming it
   (`Home::create`) and names it for as long as it lives.
2. Start following a chat from `Chat::public_state`
   (`ChatRelay::observe`); keep `ChatRelay::state` and come back with
   `ChatRelay::restore`.
3. Give `ChatRelay::take` everything a device sends for the chat (or
   `ChatRelay::take_if`, with the relaying machine's own rules: when they
   refuse what was taken, the relay is as it was, with nothing rebuilt).
   `Ok` is passed on to every device; a refusal is told to its sender as
   the `Refusal` it is, and nothing is passed on. A commit and a proposal
   come back with the relay's new state (`Taken::Commit`,
   `Taken::Proposal`): keep it before passing them on. A message not
   sealed in the relay's epoch is refused `StaleEpoch` (its author seals
   it again): every device takes it in that epoch, and one a commit let
   in holds no key of those before. A client that didn't hear
   back posts the same message again: remember what was taken lately by
   `MessageId`, and answer it with the place it was given before
   anything else is checked (its poster may be out of the chat since,
   or the epoch past: only the relay knows it took it).
4. When a device loses its role, `ChatRelay::ask_removal`, and again
   after every commit until the device is gone: a request dies with its
   epoch. `Asked` carries the request and the state to keep with it.

## The epoch a message is ordered in

The relay orders a message in the epoch it was sealed in alone, so
every device takes it in that epoch, a newcomer included, and nothing
needs an earlier epoch's keys: a home keeps none, so a state taken from a
home opens nothing said before its epoch. The rule holds whatever store a
caller gives: a home wraps it so that no past epoch's record ever reaches
it, and the store is plain storage.

## Time

Key package lifetimes (a year, with an hour's allowance for clocks that
differ) are checked by the device that adds, against its clock, and by
the relay, against its own. A device taking a commit the relay ordered,
or joining, checks none: its clock being off must not leave it behind
the chat.

## Adding a kind of refusal

A new reason goes in `Refusal` (`src/error.rs`) with its words, and, if
the MLS library is what finds it, in `known_refusal` there, with a test
that gets exactly that value.

## Tests

`tests/` (one binary, `integration`): in-memory devices and a relay
carrying bytes as a session's machine would, and `support/rogue.rs`, the
MLS library used directly as a changed client or a compromised relay
would.

//! Chat in a session as its machine relays it, through the protocol: real
//! daemons in scratch homes, and test devices that do the cryptography with
//! `yori-chat` as a client will. What the relay holds and for how long, on a
//! clock the tests move, are its unit tests (`src/chat_relay/tests.rs`).

mod authority;
mod away;
mod files_not_read;
mod harness;
mod major_one;
mod order;
mod person;
mod removal;
mod rogue;
mod sessions_left_alone;
mod talk;

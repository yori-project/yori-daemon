//! Forwards: one of a machine's ports opened on this device's loopback,
//! so a program here (a browser) reaches what listens there. This
//! device's daemon holds each forward, listens for it here and carries
//! each TCP connection to the machine over a forward connection of its
//! own (`yori_net::quic::forward`); the machine's daemon takes each to the
//! port on its own loopback, for an Owner of the machine alone
//! ([`machine_end`]).

mod asks;
mod bound;
mod following_trust;
mod held;
mod machine_end;
mod news;
mod opening;
mod reopening;
mod served;
mod serving;
mod to_machine;

pub(crate) use held::Forwards;

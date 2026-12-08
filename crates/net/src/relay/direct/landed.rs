//! Where a datagram landed at this end: which of the sockets beneath a
//! connection heard it, and the local address it came to. A dialer's place has
//! a socket for each local address and network epoch, so a socket's number says
//! which network what it heard was heard on, as the address alone can't where
//! two networks lease the machine the same one.

use std::net::IpAddr;

/// Which socket beneath a connection: a dialer's place draws a random
/// number for each socket it binds, none two of its open sockets share;
/// a listener has one, numbered 0.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct SocketId(pub u32);

/// Where a datagram landed: the socket that heard it, and the local
/// address it came to, if the socket says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Landed {
    pub socket: SocketId,
    pub on: Option<IpAddr>,
}

//! What one end tells the other of its addresses, each way: the same
//! datagrams, field for field.

use crate::legacy::relay::direct::{Said, ToldSocket};
use crate::relay::direct::exchange::{Said as Own, ToldSocket as OwnSocket};

impl From<Own> for Said {
    fn from(said: Own) -> Said {
        match said {
            Own::Addresses { generation, sockets } => Said::Addresses {
                generation,
                sockets: sockets.into_iter().map(|s| ToldSocket { socket: s.socket, addresses: s.addresses }).collect(),
            },
            Own::Have { generation } => Said::Have { generation },
        }
    }
}

impl From<Said> for Own {
    fn from(said: Said) -> Own {
        match said {
            Said::Addresses { generation, sockets } => Own::Addresses {
                generation,
                sockets: sockets.into_iter().map(|s| OwnSocket { socket: s.socket, addresses: s.addresses }).collect(),
            },
            Said::Have { generation } => Own::Have { generation },
        }
    }
}

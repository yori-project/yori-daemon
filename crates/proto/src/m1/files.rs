//! Exec, files and put, each way: the requests on channel 0 and what
//! answers them ([`requests`]), and what a transfer's channel carries each
//! way ([`transfer`]: an upload's bytes and the credit back, a read's
//! bytes, an exec's output, and how each ends), each in a module of its
//! own, and one [`AREA`] for them all.

mod facts;
mod ops;
mod requests;
mod transfer;

use super::areas::{Area, Taken, first_taker};
use crate::wire::yori::client::m1::from_daemon::Message as FromDaemon;
use crate::wire::yori::client::m1::to_daemon::Message as ToDaemon;
use crate::{ClientMsg, ServerMsg};

pub(super) const AREA: Area = Area {
    asked,
    ask,
    told,
    tell,
    #[cfg(test)]
    carries: super::areas::Carries {
        requests: &["Exec", "ReadFile", "WriteFile", "EditFile", "ListFolder", "Put", "Data", "FileOp"],
        to_clients: &[
            "Edited",
            "Listing",
            "ExecStarted",
            "Reading",
            "Ready",
            "ExecOutput",
            "Data",
            "Credit",
            "ExecEnded",
            "ReadEnded",
            "Written",
            "Failed",
            "FileOp",
        ],
    },
    ..Area::BARE
};

fn asked(id: u64, case: ToDaemon) -> Taken<ClientMsg, ToDaemon> {
    type Asked = fn(u64, ToDaemon) -> Taken<ClientMsg, ToDaemon>;
    let parts: [Asked; 3] = [requests::asked, ops::asked, transfer::asked];
    first_taker(case, parts, |part, case| part(id, case))
}

fn ask(msg: &ClientMsg) -> Option<ToDaemon> {
    [requests::ask, ops::ask, transfer::ask].iter().find_map(|part| part(msg))
}

fn told(id: u64, case: FromDaemon) -> Taken<ServerMsg, FromDaemon> {
    type Told = fn(u64, FromDaemon) -> Taken<ServerMsg, FromDaemon>;
    let parts: [Told; 3] = [requests::told, ops::told, transfer::told];
    first_taker(case, parts, |part, case| part(id, case))
}

fn tell(msg: &ServerMsg) -> Option<FromDaemon> {
    [requests::tell, ops::tell, transfer::tell].iter().find_map(|part| part(msg))
}

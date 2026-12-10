//! Another person joining a session on a machine, as an editor.

use super::{Machine, within};
use yori_client::{Client, InviteEvent, JoinFrom, Role, SessionId};

/// Another person (D26: every client of `m`'s own socket is its owner,
/// one person): `name`, at a machine of their own, an editor of `session`
/// on `m` by a key code `owner` makes, both saying yes, reaching `m`
/// across loopback. Their machine (kept for the test) and the name it
/// knows `m` by.
pub async fn joined_as_editor(m: &Machine, owner: &Client, session: &SessionId, name: &str) -> (Machine, String) {
    let home = Machine::new();
    let local = home.connect(name).await;
    let ten = std::time::Duration::from_secs(600);
    let mut invitation =
        within("inviting", owner.invite(session, Role::Editor, ten, JoinFrom::Networks)).await.unwrap();
    let net: serde_json::Value = serde_json::from_str(&m.yori(&["net", "--json"])).unwrap();
    let at = net["listening"][0].as_str().expect("it listens").to_string();
    let joining = within("joining", local.join(invitation.code(), &at, Some(name))).await.unwrap();
    let Some(InviteEvent::JoinRequest { join, .. }) = within("asked", invitation.next()).await else {
        panic!("the owner wasn't asked")
    };
    invitation.confirm(join, true).unwrap();
    let joined = within("joined", joining.confirm(true)).await.unwrap();
    (home, joined.machine.name)
}

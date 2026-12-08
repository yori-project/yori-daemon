//! A proof the relay doesn't take, as a machine's end sees it: said as the case
//! it is (`Why`), in words a person reads. (What the relay sends, and that the
//! connection there stays, is the relay's to test.)

use crate::support::{at, machine};
use yori_net::relay::Why;
use yori_test_relay::{Options, TestRelay};

#[tokio::test]
async fn a_machine_whose_proof_the_relay_refuses_is_told_why() {
    let relay =
        TestRelay::with(Options { limits: Some("[key]\nconnections = 1\n".to_string()), ..Options::default() }).await;
    let first = machine(&relay).await;
    let again = yori_relay_client::connect(&at(&relay), &first.key).await;
    let refused = again.err().expect("a second connection of the key was let in");
    assert!(matches!(refused.why, Why::KeyAtLimit), "{refused}");
    assert!(refused.to_string().contains("this device's key has as many connections there as it allows"), "{refused}");
}

//! A machine settles a protocol major with its relay before the first
//! frame, the relay's list deciding: over QUIC by the application protocol
//! name, over TLS on TCP by the request's `Upgrade`. It offers every major
//! it speaks, newest first, so a relay of 0.2.0 or later settles major 1 and the
//! deployed relay, which speaks only legacy, settles legacy; a relay that
//! speaks none of them says which it does, and that names the side to
//! update. Each relay here is one built from the protocol crate's pieces
//! (`support::relay_end`), listing what the test gives it, but the relay
//! program's own, which settles major 1 from release 0.2.0 on.

use crate::support::{self, relay_end::RelayEnd};
use yori_net::DeviceKey;
use yori_net::relay::Why;
use yori_relay_client::Transport;
use yori_relay_client::by_hand::{Opened, Outward, open};
use yori_relay_client::connect;
use yori_relay_protocol::frame::FromRelay;
use yori_relay_protocol::link::Received;
use yori_relay_protocol::major::{Major, SPOKEN, quic_names};
use yori_relay_protocol::majors::{MAX_LENGTH, MAX_RELEASE, Majors};
use yori_relay_protocol::upgrade::answer::switching;
use yori_test_relay::TestRelay;
use yori_test_relay::release::MAJOR_ONE_SINCE;
use yori_test_relay::waiting::WAIT;

/// What a relay of 0.2.0 or later writes when it speaks none of a machine's
/// majors: here, a relay of a later flow, speaking majors 2 and 3.
fn later_majors(release: &str) -> Majors {
    Majors { lowest: 2, highest: 3, release: release.to_string() }
}

#[tokio::test]
async fn a_machine_settles_major_one_with_a_relay_that_speaks_it_over_quic_and_over_tcp() {
    let quic = RelayEnd::over_quic(quic_names(&SPOKEN), Vec::new());
    challenged_in(open(&quic.at(true), Outward::Own).await.unwrap(), Transport::Udp, Major::One).await;

    let tcp = RelayEnd::over_tcp(switching(Major::One), Some(Major::One)).await;
    challenged_in(open(&tcp.at(false), Outward::Own).await.unwrap(), Transport::Tcp, Major::One).await;
    let asked = tcp.requests();
    assert!(asked[0].contains("\r\nUpgrade: yori-relay/1, yori-relay\r\n"), "it asked {asked:?}");
}

#[tokio::test]
async fn the_relay_program_settles_major_one_over_quic_and_over_tcp_from_release_0_2_0_on() {
    let relay = TestRelay::start().await;
    let release = relay.release().unwrap();
    if release < MAJOR_ONE_SINCE {
        eprintln!(
            "skipped: the relay program is release {release}, and only {MAJOR_ONE_SINCE} and later speak major 1"
        );
        return;
    }
    for (at, transport) in [(support::at(&relay), Transport::Udp), (support::at_over_tcp(&relay), Transport::Tcp)] {
        let Opened { mut link, transport: went_over, .. } = open(&at, Outward::Own).await.unwrap();
        assert_eq!((went_over, link.sender.major()), (transport, Major::One));
        let first = tokio::time::timeout(WAIT, link.receiver.next()).await.expect("no challenge came");
        assert!(matches!(first, Ok(Received::Control(FromRelay::Challenge { .. }))), "{transport:?}: {first:?}");
    }
}

#[tokio::test]
async fn a_machine_settles_legacy_with_a_relay_that_speaks_only_legacy_over_quic_and_over_tcp() {
    // As the deployed relay lists its names and answers its request.
    let quic = RelayEnd::over_quic(vec![b"yori-relay".to_vec()], Vec::new());
    challenged_in(open(&quic.at(true), Outward::Own).await.unwrap(), Transport::Udp, Major::Legacy).await;

    let tcp = RelayEnd::over_tcp(switching(Major::Legacy), Some(Major::Legacy)).await;
    challenged_in(open(&tcp.at(false), Outward::Own).await.unwrap(), Transport::Tcp, Major::Legacy).await;
}

#[tokio::test]
async fn a_relay_speaking_only_later_majors_is_said_to_need_this_machine_updated_over_quic_and_over_tcp() {
    let names = vec![b"yori-relay/3".to_vec(), b"yori-relay/2".to_vec(), b"yori-majors".to_vec()];
    // The longest answer a machine reads: its release as long as one is.
    let longest = later_majors(&"r".repeat(MAX_RELEASE));
    let quic = RelayEnd::over_quic(names, longest.encode().unwrap());
    let refused = "HTTP/1.1 426 Upgrade Required\r\nUpgrade: yori-relay/3, yori-relay/2\r\n\r\n";
    let tcp = RelayEnd::over_tcp(refused.to_string(), None).await;
    for (at, said) in [(quic.at(true), longest), (tcp.at(false), later_majors(""))] {
        let Err(failed) = connect(&at, &DeviceKey::generate().unwrap()).await else { panic!("connected") };
        assert_eq!(failed.why, Why::NoMajorInCommon(said), "{failed}");
        assert!(failed.to_string().ends_with("this machine speaks 0 to 1: update this machine"), "{failed}");
    }
}

#[tokio::test]
async fn a_majors_answer_saying_it_is_longer_than_any_is_refused_and_tcp_is_tried() {
    let names = vec![b"yori-relay/2".to_vec(), b"yori-majors".to_vec()];
    let past = u32::try_from(MAX_LENGTH + 1).unwrap();
    let too_long = [&past.to_be_bytes()[..], &[0; MAX_LENGTH + 1]].concat();
    // Nothing takes TCP at its port: the machine tries it, and is refused.
    let quic = RelayEnd::over_quic(names, too_long);
    let Err(failed) = connect(&quic.at(true), &DeviceKey::generate().unwrap()).await else { panic!("connected") };
    let Why::Unreachable { udp, .. } = &failed.why else { panic!("{failed}") };
    assert!(udp.to_string().contains("longer than such an answer is"), "{failed}");
}

/// `opened` went over `transport`, in `major`, and the relay's challenge,
/// said in the major it settled, is read in it.
async fn challenged_in(opened: Opened, transport: Transport, major: Major) {
    let Opened { mut link, transport: went_over, .. } = opened;
    assert_eq!((went_over, link.sender.major()), (transport, major));
    let first = tokio::time::timeout(WAIT, link.receiver.next()).await.expect("no challenge came");
    let Ok(Received::Control(FromRelay::Challenge { nonce, .. })) = first else { panic!("{transport:?}: {major:?}") };
    assert_eq!(nonce, [7; 32]);
}

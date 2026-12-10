use super::*;

#[tokio::test(start_paused = true)]
async fn a_lookup_with_no_answer_by_its_time_found_nothing() {
    let by = Instant::now() + Duration::from_secs(10);
    let never = std::future::pending::<std::io::Result<Vec<SocketAddr>>>();
    let found = tokio::time::timeout(Duration::from_secs(60), found_by("relay.example", by, never)).await;
    let said = found.expect("the lookup was waited on past its time").expect_err("found something");
    assert_eq!((said.to_string(), Instant::now()), ("looking up relay.example: no answer in time".to_string(), by));
}

#[tokio::test]
async fn over_tcp_with_no_address_kept_takes_the_connections_one_lookup() {
    let cached = Cached::default();
    let relays = Relays { cached: &cached, port: 443, host: "relay.yori.invalid", by: None };
    let tls = check::tls(&Check::Web, vec![upgrade::ALPN.to_vec()]).unwrap();
    let lookup = async { Err(Words::new("no such name")) };
    let Err(TcpFailed::Unresolved(why)) = over_tcp(relays, tls, Outward::Own, lookup).await else {
        panic!("not said as a name with no address")
    };
    assert_eq!(why.to_string(), "no such name");
}

#[test]
fn a_name_with_no_address_over_tcp_is_said_as_that_when_nothing_answered_over_udp() {
    let why = unreached(Udp::Silent(Words::new("no answer")), TcpFailed::Unresolved(Words::new("no such name")));
    assert_eq!(why, Why::Unresolved(Words::new("no such name")));
}

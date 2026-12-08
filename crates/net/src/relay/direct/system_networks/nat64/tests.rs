//! NAT64 prefixes from recorded advertisements and DNS64 answers.

use super::*;

fn v6(text: &str) -> Ipv6Addr {
    text.parse().unwrap()
}

const RELAY: Ipv4Addr = Ipv4Addr::new(198, 51, 100, 7);

/// A PREF64 option for `prefix` of the length code `code`, lasting
/// `scaled` 8-second units.
fn advertised(prefix: &str, code: u16, scaled: u16) -> Vec<u8> {
    let mut option = vec![PREF64_TYPE, PREF64_UNITS];
    option.extend((scaled << 3 | code).to_be_bytes());
    option.extend(&v6(prefix).octets()[..12]);
    option
}

#[test]
fn an_address_is_made_at_each_length_rfc_6052_allows() {
    let well_known = Prefix::new(v6("64:ff9b::"), 96).unwrap();
    assert_eq!(well_known.synthesize(RELAY), v6("64:ff9b::c633:6407"));
    let at_64 = Prefix::new(v6("2001:db8:1:2::"), 64).unwrap();
    assert_eq!(at_64.synthesize(RELAY), v6("2001:db8:1:2:c6:3364:700:0"), "byte 8 left zero");
    let at_40 = Prefix::new(v6("2001:db8:100::"), 40).unwrap();
    assert_eq!(at_40.synthesize(RELAY), v6("2001:db8:1c6:3364:7::"));
    assert!(Prefix::new(v6("2001:db8::"), 80).is_none());
}

#[test]
fn the_prefix_is_read_from_the_dns64_answers_for_ipv4only_arpa() {
    let answers = [v6("2001:db8:aa::c000:aa"), v6("2001:db8:aa::c000:ab")];
    assert_eq!(from_ipv4only(&answers), Prefix::new(v6("2001:db8:aa::"), 96));
    let at_64 = Prefix::new(v6("2001:db8:1:2::"), 64).unwrap();
    assert_eq!(from_ipv4only(&[at_64.synthesize(IPV4ONLY[0])]), Some(at_64));
    assert_eq!(from_ipv4only(&[v6("2001:db8::1")]), None, "no well-known address in it");
}

#[test]
fn a_pref64_option_is_read_among_others_and_a_malformed_one_is_none() {
    let mut options = vec![1, 1, 0, 0, 0, 0, 0, 0];
    options.extend(advertised("2001:db8:64::", 0, 225));
    let heard = pref64(&options).unwrap();
    assert_eq!(heard.prefix, Prefix::new(v6("2001:db8:64::"), 96).unwrap());
    assert_eq!(heard.lifetime, Duration::from_secs(1800));
    assert_eq!(pref64(&advertised("2001:db8:64::", 1, 10)).unwrap().prefix.len, 64);
    assert!(pref64(&advertised("2001:db8:64::", 7, 10)).is_none(), "a length code that isn't one");
    assert!(pref64(&[PREF64_TYPE, 0]).is_none() && pref64(&[PREF64_TYPE, PREF64_UNITS, 0]).is_none());
}

#[tokio::test(start_paused = true)]
async fn the_prefix_is_looked_up_until_one_is_advertised_and_then_the_advertised_one_until_it_runs_out() {
    let mut prefixes = Prefixes::default();
    let looked = Prefix::new(v6("2001:db8:aa::"), 96).unwrap();
    let advertised_prefix = pref64(&advertised("2001:db8:64::", 0, 2)).unwrap();
    let now = Instant::now();
    assert_eq!(prefixes.of(2, 1, now), None);
    prefixes.looked_up(2, 1, looked, now);
    assert_eq!(prefixes.of(2, 1, now), Some(looked), "from RFC 7050 before one is heard");
    prefixes.advertised(2, 1, advertised_prefix, now);
    assert_eq!(prefixes.of(2, 1, now), Some(advertised_prefix.prefix), "once heard");
    prefixes.looked_up(2, 1, looked, now);
    assert_eq!(prefixes.of(2, 1, now), Some(advertised_prefix.prefix), "a lookup doesn't replace it");
    let ran_out = now + advertised_prefix.lifetime;
    assert_eq!(prefixes.of(2, 1, ran_out), None, "dropped when its lifetime ends");
    prefixes.looked_up(2, 1, looked, ran_out);
    assert_eq!(prefixes.of(2, 1, ran_out), Some(looked), "looked up again after");
    let withdrawn = Pref64 { lifetime: Duration::ZERO, ..advertised_prefix };
    prefixes.advertised(2, 1, withdrawn, ran_out);
    assert_eq!(prefixes.of(2, 1, ran_out), None, "withdrawn");
}

#[tokio::test(start_paused = true)]
async fn a_prefix_belongs_to_its_epoch_and_a_new_one_learns_its_own() {
    let mut prefixes = Prefixes::default();
    let old = Prefix::new(v6("2001:db8:aa::"), 96).unwrap();
    let now = Instant::now();
    prefixes.looked_up(2, 1, old, now);
    assert_eq!(prefixes.of(2, 2, now), None, "another epoch's");
    prefixes.keep_current(|index| (index == 2).then_some(2));
    assert_eq!(prefixes.of(2, 1, now), None, "forgotten with its epoch");
    let new = Prefix::new(v6("2001:db8:bb::"), 96).unwrap();
    prefixes.looked_up(2, 2, new, now);
    assert_eq!(prefixes.of(2, 2, now), Some(new));
}

#[tokio::test(start_paused = true)]
async fn an_advertisement_heard_is_its_interface_s_in_the_epoch_of_the_look_after_it_and_never_a_later_one() {
    let mut prefixes = Prefixes::default();
    let heard = Advertised { index: 2, pref64: pref64(&advertised("2001:db8:64::", 0, 225)).unwrap() };
    let at = Instant::now();
    prefixes.looked(&[(heard, at)], |index| (index == 2).then_some(1));
    assert_eq!(prefixes.of(2, 1, at), Some(heard.pref64.prefix));
    // The interface takes another epoch; the hearing still holds the same
    // advertisement, which is that epoch's no more.
    prefixes.looked(&[(heard, at)], |index| (index == 2).then_some(2));
    assert_eq!(prefixes.of(2, 2, at), None, "carried into a later epoch");
    // A new advertisement in the new epoch is its.
    let again = Instant::now() + Duration::from_secs(1);
    prefixes.looked(&[(heard, again)], |index| (index == 2).then_some(2));
    assert_eq!(prefixes.of(2, 2, again), Some(heard.pref64.prefix));
}

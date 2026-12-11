use super::*;

fn port(port: u16, address: &str) -> Port {
    Port { port, address: address.parse().unwrap() }
}

#[test]
fn each_port_is_told_once_in_order() {
    let held = [
        Held { port: port(8080, "0.0.0.0"), pid: 3 },
        Held { port: port(3000, "::"), pid: 4 },
        Held { port: port(3000, "0.0.0.0"), pid: 5 },
        Held { port: port(8080, "0.0.0.0"), pid: 6 },
    ];
    assert_eq!(told(&held), [port(3000, "0.0.0.0"), port(3000, "::"), port(8080, "0.0.0.0")]);
}

#[test]
fn no_more_ports_are_told_than_a_listing_carries() {
    let held: Vec<Held> = (1..=300).map(|p| Held { port: port(p, "127.0.0.1"), pid: 1 }).collect();
    assert_eq!(told(&held).len(), MAX_PORTS);
}

#[test]
fn one_process_is_watched_for_each_port_the_lowest_holding_it() {
    let held = [
        Held { port: port(3000, "::"), pid: 9 },
        Held { port: port(3000, "::"), pid: 4 },
        Held { port: port(4000, "::"), pid: 4 },
        Held { port: port(5000, "::"), pid: 12 },
    ];
    assert_eq!(watched(&held), BTreeSet::from([4, 12]));
}

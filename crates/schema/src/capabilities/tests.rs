//! The registry's reading, its constants and the capability check.

use std::collections::BTreeSet;

use super::constants::render;
use super::registry::Registry;
use super::removal::removed_capabilities;
use crate::breach::Rule;

fn registry(entries: &[(&str, &str)]) -> Registry {
    let lines: Vec<String> = entries
        .iter()
        .map(|(name, protocol)| format!("{{ name = \"{name}\", protocol = \"{protocol}\", release = \"0.1.2\" }},"))
        .collect();
    Registry::parse(&format!("capability = [\n{}\n]", lines.join("\n"))).unwrap()
}

#[test]
fn a_capability_listed_twice_or_badly_named_is_refused() {
    let twice = "capability = [{ name = \"a\", protocol = \"client\", release = \"0.1.2\" }, \
                 { name = \"a\", protocol = \"holder\", release = \"0.1.2\" }]";
    assert!(Registry::parse(twice).unwrap_err().to_string().contains("listed twice"));
    for (name, protocol, release) in [
        ("Sessions", "client", "0.1.2"),
        ("in_place", "client", "0.1.2"),
        ("a", "Client", "0.1.2"),
        ("a", "client", "0.1"),
        ("a", "client", "0.01.2"),
        ("a", "client", "v0.1.2"),
    ] {
        let text =
            format!("capability = [{{ name = \"{name}\", protocol = \"{protocol}\", release = \"{release}\" }}]");
        assert!(Registry::parse(&text).is_err(), "{name} {protocol} {release}");
    }
    let text = "capability = [{ name = \"in-place\", protocol = \"client\", release = \"0.10.0\" }]";
    assert_eq!(Registry::parse(text).unwrap().capabilities[0].release.to_string(), "0.10.0");
}

#[test]
fn the_constants_name_each_capability_and_list_each_protocol_s_in_order() {
    let rendered = render(&registry(&[("in-place", "client"), ("hand-over", "holder"), ("chat", "client")])).unwrap();
    assert!(rendered.contains("pub const IN_PLACE: &str = \"in-place\";"), "{rendered}");
    assert!(rendered.contains("pub const IN_PLACE_SINCE: &str = \"0.1.2\";"), "{rendered}");
    assert!(rendered.contains("pub const CLIENT_PROTOCOL: &[&str] = &[\n    IN_PLACE,\n    CHAT,\n];"), "{rendered}");
    assert!(rendered.contains("pub const HOLDER_PROTOCOL: &[&str] = &[\n    HAND_OVER,\n];"), "{rendered}");
}

#[test]
fn a_capability_whose_constant_is_a_protocol_s_list_is_refused() {
    let error = render(&registry(&[("client-protocol", "client")])).unwrap_err();
    assert!(error.to_string().contains("CLIENT_PROTOCOL"), "{error}");
}

#[test]
fn a_capability_whose_constant_is_another_s_release_is_refused() {
    let error = render(&registry(&[("chat", "client"), ("chat-since", "client")])).unwrap_err();
    assert!(error.to_string().contains("CHAT_SINCE"), "{error}");
}

#[test]
fn a_capability_removed_or_moved_within_a_major_is_refused_and_one_added_passes() {
    let released = registry(&[("in-place", "client"), ("chat", "client")]);
    let none = BTreeSet::new();
    let found = removed_capabilities(&released, &registry(&[("in-place", "client")]), &none);
    assert_eq!(
        found.iter().map(|breach| (breach.rule, breach.at.as_str())).collect::<Vec<_>>(),
        [(Rule::CapabilityRemoved, "chat")]
    );
    let moved = removed_capabilities(&released, &registry(&[("in-place", "client"), ("chat", "holder")]), &none);
    assert_eq!(moved.len(), 1, "{moved:?}");
    let added = registry(&[("in-place", "client"), ("chat", "client"), ("pins", "client")]);
    assert_eq!(removed_capabilities(&released, &added, &none), []);
}

#[test]
fn the_release_after_a_new_major_may_remove_its_protocol_s_capabilities() {
    let released = registry(&[("in-place", "client"), ("adopt", "holder")]);
    let after = BTreeSet::from(["client".to_string()]);
    let found = removed_capabilities(&released, &Registry { capabilities: vec![] }, &after);
    assert_eq!(found.iter().map(|breach| breach.at.as_str()).collect::<Vec<_>>(), ["adopt"]);
}

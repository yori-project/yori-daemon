use super::*;

#[test]
fn setup_refreshes_only_the_managed_instructions_with_layout_tools() {
    let home = Home::new();
    home.installs("codex");
    let file = ".codex/AGENTS.md";
    home.write(file, "mine\r\n<!-- yori-tools:begin -->\r\nold\r\n<!-- yori-tools:end -->\r\ntail");
    let mut wanted = Wanted::default();
    home.answers(&mut wanted, Answer::SetUp);
    let updated = home.read(file);
    for phrase in [
        "- To inspect, create, validate, or switch Yori window layouts, use",
        "yori layout list",
        "yori layout guide",
        "yori layout check",
        "yori layout switch",
        "list_layouts",
        "layout_guide",
        "check_layout",
        "switch_layout",
        "guide-1.md",
        "layout-schema-1.json",
        "layout.json",
        "hot reload",
        "read-only",
    ] {
        assert!(updated.contains(phrase), "{phrase} missing in {updated}");
    }
    assert!(!updated.replace("\r\n", "").contains('\n'));
    home.works(&mut wanted);
    assert_eq!(home.read(file), updated);
    home.answers(&mut wanted, Answer::Remove);
    assert_eq!(home.read(file), "mine\r\ntail");
}

#[test]
fn instruction_blocks_round_trip_and_broken_markers_are_left() {
    for original in ["", "mine", "mine\n", "mine\r\nmore\r\n"] {
        let updated = instructions::merge(original, Action::Install).unwrap();
        assert_eq!(instructions::merge(&updated, Action::Install).unwrap(), updated);
        assert_eq!(instructions::merge(&updated, Action::Remove).unwrap(), original);
    }
    for damaged in ["<!-- yori-tools:begin -->\nmine", "mine\n<!-- yori-helpers:end -->"] {
        for action in [Action::Install, Action::Remove] {
            assert_eq!(instructions::merge(damaged, action), Err(Reason::Unreadable));
        }
    }
}

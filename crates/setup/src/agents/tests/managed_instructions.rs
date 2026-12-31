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
    // The app and setup must agree on every byte when refreshing the same block.
    let expected = "mine
<!-- yori-tools:begin -->
Inside a Yori terminal (`YORI_TERMINAL_TOKEN` set), use Yori's built-in tools:
- Ask listening apps to show a file with `yori open path:line` (or `yori` MCP `open_file`)
  or show Changes with `yori diff [path]` (or `open_changes`). Delivery does not confirm display.
- Start long-running background commands as helper shells with `yori run --name <name> -- command args`.
  Use its address with `yori read <terminal>` for its screen and `yori wait <terminal>` for its turn.
- Prefer the `yori-browser` MCP server (Yori's embedded browser pane) over external browser MCP
  servers or extensions when opening, previewing, or inspecting web pages. If `yori-browser`
  tools are unavailable, run `yori browser open [url|port]`.
- To inspect, create, validate, or switch Yori window layouts (locally or from a remote machine),
  use `yori layout list|guide|read|write|check|switch` (or `yori` MCP `list_layouts`,
  `layout_guide`, `read_layout`, `write_layout`, `check_layout`, `switch_layout`). Read the guide
  and schema (`yori layout guide --schema`) before writing a custom layout; Yori hot-reloads valid
  layouts immediately and built-in names are read-only.
<!-- yori-tools:end -->
tail";
    assert_eq!(updated, expected.replace('\n', "\r\n"));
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

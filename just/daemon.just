# The daemon's own recipes and rules, named for it, imported by its
# justfile (which gives them their plain names) with the shared parts.
#
# Every recipe that compiles runs `zig` first: crates/vt's build script
# builds libghostty-vt from vendor/ghostty (named by .cargo/config.toml)
# with the Zig pinned in crates/zig/zig.env (into
# ~/.cache/yori/ghostty-vt/, once per Ghostty commit for every checkout
# and worktree; see crates/vt/build.rs). The script would install that Zig
# itself, but cargo hides its progress; `zig` shows it.

# The pins match the Ghostty submodule, `yori-vt` packages for crates.io
# without Ghostty's source, and `yori-pins` and `yori-zig` reach no Yori
# crate (pins-stand-alone, zig-stand-alone), all building nothing of
# `yori-vt`; the scenario harness's core and the daemon's end reach only
# what each is allowed (daemon-scenario-ends-apart); and `yori`, which
# ships, turns no `harness` feature on (ships-without-harness), and is
# linted on its own, warnings denied, without the features only tests and
# the scenario harness turn on (the daemon's `harness` and `test-hooks`,
# the client's and the network crate's `test-hooks`), so nothing shipped
# can use `Admission::keyed` or a test hook, and what only a test hook
# reads, which warns only in that build, fails it. The generated
# Protocol Buffers code and capability constants are what the schemas and
# the registry make, and every change since the last release's baseline
# is an addition within its protocol major (`yori-schema check`), the
# keeping helpers' example's too.
# The daemon's rules, which its `check` runs.
daemon-rules: pins-stand-alone zig-stand-alone daemon-scenario-ends-apart (ships-without-harness "yori") (daemon-yori-schema "check") (daemon-yori-schema "check" keeping-example)
    cargo run --locked --quiet --bin yori-pins -- check
    cargo run --locked --quiet --bin yori-pins -- package
    cargo clippy --locked -p yori -- -D warnings

# yori-schema, built as `just check` builds it (docs/engineering/testing.md,
# "One build"), run in `folder`, where `schemas.toml` says what it
# generates and checks (crates/schema/README.md): here, or the keeping
# helpers' example.
[private]
daemon-yori-schema command folder=".":
    cargo build --quiet --locked --workspace --bin yori-schema
    binary="$(realpath "${CARGO_TARGET_DIR:-target}")/debug/yori-schema" && cd {{ folder }} && "$binary" {{ command }}

# The keeping helpers' example (crates/proto/tests/keeping/example): its
# schemas, generated and checked as this repository's are.
keeping-example := "crates/proto/tests/keeping/example"

# Every schema's generated Rust and descriptors, and the capability
# constants, written again from the schemas and the registry. Never edit
# them by hand; after a rebase, run this rather than merge them.
# Generate the Protocol Buffers code and the capability constants.
daemon-protos: (daemon-yori-schema "generate") (daemon-yori-schema "generate" keeping-example)

# Run at each release, before its version is committed
# (docs/engineering/releases.md, "Each release"): `just check` compares
# every later change with what this writes.
# Make the schemas and capabilities as they are now the baseline.
daemon-schema-baseline: (daemon-yori-schema "baseline")

# Fail if `yori-pins` reaches any Yori crate, through a normal, build or
# dev dependency alike: its checks must never build `yori-vt`.
pins-stand-alone:
    cargo tree --locked -e normal,build,dev --prefix none -f '{p}' -p yori-pins | awk '/^yori-/ && $1 != "yori-pins" { print "yori-pins reaches " $1; found = 1 } END { exit found }'

# Fail, naming what was found, if the scenario harness's core or the
# daemon's end reaches a Yori crate beyond its allowlist, through a
# normal, build or dev dependency alike: the core, published, reaches no
# `yori-daemon`, `yori-app`, `yori-automation`, `yori-relay` or
# `yori-relay-client`; the daemon's end no `yori-app`, `yori-automation`
# or `yori-relay`, so each stands alone. A crate one comes to need is
# added here with the reason. `cargo tree` builds nothing.
daemon-scenario-ends-apart: (reaches-only "yori-scenario" "yori-net" "yori-proto" "yori-relay-protocol" "yori-release" "yori-scenario-macros" "yori-version" "yori-vt") (reaches-only "yori-daemon-scenarios" "yori-browser-tools" "yori-build-id" "yori-chat" "yori-client" "yori-daemon" "yori-install-folders" "yori-net" "yori-proto" "yori-relay-client" "yori-relay-protocol" "yori-release" "yori-sandbox" "yori-scenario" "yori-scenario-macros" "yori-setup" "yori-test-relay" "yori-version" "yori-vt")

# The static Linux build some tests install, made before the tests in
# `check` (scripts/test-builds.sh).
daemon-test-builds:
    scripts/test-builds.sh

# Tests too slow for `just check`, ignored and run in the coordinator's
# soak: the put folders' swap races, 2000 tries each (minutes on macOS),
# and typing beside a forward across a shaped link (`yori-net`'s
# `yielding` tests; the `measure_` ones beside them are run by hand).
daemon-slow-tests: zig
    scripts/capped.sh scripts/with-test-yori.sh cargo nextest run --locked --run-ignored only -E '(package(yori-daemon) & test(swapped_in_meanwhile)) | (package(yori-net) & test(/^yielding::/) & !test(/::measure_/))'

# The tests that need root, through passwordless sudo: each makes network
# namespaces of its own and removes them however it ends, and fails (never
# skips) where sudo asks for a password. Run in the coordinator's soak and
# before merging a change to how connections find and keep their paths
# (docs/engineering/daemon-testing.md, "Where tests run").
daemon-root-tests: zig
    scripts/capped.sh scripts/with-test-yori.sh cargo nextest run --locked --run-ignored only -E 'package(yori-net) & (test(=namespace::a_dialer_whose_real_address_disappears_goes_back_to_the_relay_then_direct_from_where_it_is_now) | test(=namespace::same_address::a_dialer_whose_network_changes_under_the_same_address_goes_on_from_a_new_socket_each_time) | test(=namespace::same_address::a_dialer_whose_route_moves_to_a_second_link_goes_direct_again_over_it_to_a_listener_bound_as_a_daemon_is) | test(=namespace::rebinding::a_relayed_dialer_whose_nat_forgets_its_mapping_takes_its_relay_over_idle_and_typing) | test(=namespace::dual_stack::a_take_over_from_a_machine_that_lost_ipv4_goes_to_a_dual_stack_relay_over_ipv6_and_udp) | test(=namespace::epochs::a_link_dropped_and_back_ends_its_epoch_and_a_router_swapped_at_the_same_address_ends_one_without_a_carrier_change) | test(=namespace::per_address::a_link_made_again_with_its_name_and_address_sends_nothing_from_the_old_sockets) | test(=namespace::per_address::a_relay_connection_over_tcp_whose_epoch_ends_sends_one_reset_from_its_port_then_nothing) | test(=namespace::per_address::a_carrier_flap_on_a_second_network_moves_nothing_on_the_first) | test(=namespace::send_rule::a_tunnel_taking_a_dialer_s_route_takes_its_relay_over_from_the_tunnel_and_ends_its_path_at_the_look) | test(=namespace::send_rule::a_policy_by_source_on_a_dialer_s_first_address_stops_everything_from_it_at_the_look_until_it_is_lifted) | test(=namespace::send_rule::a_tunnel_taking_a_listener_s_route_stops_its_path_and_its_relay_connection_from_the_first_address_at_the_look) | test(=namespace::send_rule::a_policy_by_source_on_a_listener_s_first_address_stops_its_path_and_its_relay_connection_until_it_is_lifted))'

# yori for x86_64 and aarch64 Linux, musl, with the pinned Zig as C
# compiler (and x86_64's linker), into ~/.local/share/yori/servers/linux-<arch>/. Not
# part of `install`. The first time, rustup fetches each target's standard
# library.
# Build the static Linux yori that `yori connect` installs on servers.
daemon-server-builds: zig
    scripts/server-builds.sh

# Build this machine's pinned browser tools package into ~/.cache/yori/browser-tools/ (`--all` for all platforms).
browser-tools *args:
    scripts/build-browser-tools.sh {{ args }}

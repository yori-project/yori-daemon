//! The settings for tests whose names every process a test starts shares
//! (testing.md, "Settings for tests"): the mark of a process a test
//! started (`YORI_TEST_STARTED`), set by a test for every `yori daemon`
//! and client it starts, and by nothing else, the ports it may listen
//! on (`YORI_TEST_ANY_PORT`), where its forwards listen
//! (`YORI_TEST_FORWARD_ADDRESS`), where it puts files (`YORI_PUT_BASE`) and
//! which systemd slice it runs in (`YORI_SLICE`). A test of another
//! repository names them from here, as a published crate. Only a process so
//! marked takes the settings for tests that change what it does for everyone (a
//! daemon's) or what it sends (a client's cut connection).

/// Set (to anything) by a test for every process it starts that takes
/// settings for tests, and by nothing else.
pub const TEST_STARTED_VAR: &str = "YORI_TEST_STARTED";

/// Set (to anything) only by the scenario harness and the tests: the
/// daemon listens on a port the OS picks on each of its listen addresses,
/// in place of `network.port`, and says which in `Net`. Never in `config.toml`,
/// where `port = 0` stays refused, so nobody's machine ends up on a port nobody
/// could dial.
pub const ANY_PORT_VAR: &str = "YORI_TEST_ANY_PORT";

/// Set only by the scenario harness and the tests, to a loopback address
/// other than `127.0.0.1`: a daemon's forwards listen there alone, in place
/// of this device's loopback, so on one host, where every machine of a run
/// shares the loopback, a forward finds its machine's port free here as on
/// a device of its own.
pub const FORWARD_ADDRESS_VAR: &str = "YORI_TEST_FORWARD_ADDRESS";

/// The folder a daemon makes each put's folder in, in place of its
/// runtime folder (`$XDG_RUNTIME_DIR/yori`), with the checks every put
/// base gets. It is there for tests: the CLI tests and the scenario
/// machines set it to a folder in their scratch home, so no test makes, or
/// looks for, anything in the real `XDG_RUNTIME_DIR`.
pub const PUT_BASE_VAR: &str = "YORI_PUT_BASE";

/// Names another systemd slice than `yori.slice` for a separate set of
/// Yori processes (the scenario harness gives each machine its own).
pub const SLICE_VAR: &str = "YORI_SLICE";

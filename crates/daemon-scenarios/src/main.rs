//! `yori-scenario`: list the daemon's scenarios, or run some of them, with
//! the daemon's end (`yori_daemon_scenarios::end`) through the core's runner
//! (`yori_scenario::runner::command_line`, whose doc says the exit codes).

use std::process::ExitCode;

fn main() -> ExitCode {
    yori_scenario::runner::command_line(yori_daemon_scenarios::end())
}

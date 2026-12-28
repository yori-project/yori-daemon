//! Setting up agents on a server during `yori connect` (Gate M10h, Q8 / T10h.4).
//!
//! Runs under the same confirmation as `yori connect` unless `--no-agents` was
//! passed. A failure is reported clearly and never undoes the install.

use super::super::Reached;
use yori_net::name::shown_lines as shown;

/// The plan line describing agent setup on the server.
pub(super) fn plan_line() -> String {
    "set up any coding agents installed there (`yori setup-agents`) so they can use Yori's tools and browser".into()
}

/// Run `yori setup-agents` on the server once its daemon is running. Non-fatal:
/// reports any problem without undoing the install.
pub(super) async fn set_up(run: &Reached<'_>) {
    let dest = run.dest();
    let res = run.session.run("\"$HOME/.local/bin/yori\" setup-agents", &[]).await;
    match res {
        Ok(out) if out.ok => {
            for line in out.stdout.lines().filter(|l| !l.trim().is_empty()) {
                println!("{dest}: {}", shown(line));
            }
        }
        Ok(out) => {
            let err = out.stderr.trim();
            if err.contains("nothing to set up") {
                return;
            }
            eprintln!(
                "yori: setting up agents on {dest} failed ({}); Yori is still installed — run `yori setup-agents` there once fixed",
                shown(err)
            );
        }
        Err(why) => {
            eprintln!("yori: setting up agents on {dest} failed ({why:#}); Yori is still installed");
        }
    }
}

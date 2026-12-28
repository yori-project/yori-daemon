//! Fetching the browser tools for a newly downloaded standalone `yori`
//! before it replaces the installed binary. Non-fatal: failing to fetch the
//! tools never blocks or undoes an update.

use std::path::Path;

pub(super) async fn prefetch_for(new_yori: &Path) {
    let out = tokio::process::Command::from(yori_daemon::platform::command::new(new_yori))
        .args(["browser", "tools", "--get"])
        .output()
        .await;
    match out {
        Ok(out) if out.status.success() => {}
        Ok(out) => {
            let why = String::from_utf8_lossy(&out.stderr);
            let why = why.trim();
            if !why.is_empty() {
                eprintln!("yori: couldn't prepare browser tools yet ({why}); run `yori browser tools --get` later");
            }
        }
        Err(err) => {
            eprintln!("yori: couldn't prepare browser tools yet ({err}); run `yori browser tools --get` later");
        }
    }
}

//! Looking at the server before anything is changed, and saying what it
//! is in one line.

use super::events::Events;
use super::remote;
use super::remote::probe::Facts;
use super::ssh;
use anyhow::{Result, bail};
use yori_net::name::shown_lines as shown;

/// Look at the server, changing nothing, and say what it is.
pub(super) async fn look_at(session: &ssh::Session, dest: &str, events: &Events) -> Result<Facts> {
    let facts = probe(session, dest).await?;
    let summary = described(&facts);
    println!("{dest}: {summary}");
    events.looked(&summary, &facts);
    Ok(facts)
}

/// Look at the server: [`remote::probe::PROBE`], which changes nothing.
async fn probe(session: &ssh::Session, dest: &str) -> Result<Facts> {
    let ran = session.script(remote::probe::PROBE, &[]).await?;
    if !ran.ok {
        bail!("couldn't look at {dest}: {}", shown(ran.stderr.trim()));
    }
    Facts::read(&ran.stdout)
}

/// What it is and has, in one line: `Linux x86_64, home /home/alice; no
/// yori there yet`.
fn described(f: &Facts) -> String {
    let yori = match (&f.yori, f.daemon_build(), &f.elsewhere) {
        (None, _, Some(_)) => "Yori runs there, but not from ~/.local/bin/yori".to_string(),
        (None, _, None) => "no yori there yet".to_string(),
        (Some(_), None, _) => "yori is there, its daemon not running".to_string(),
        (Some(_), Some(b), _) => {
            let n = f.running.len();
            let terminals = if n == 1 { "1 terminal".to_string() } else { format!("{n} terminals") };
            format!("yori {b} is there, its daemon running with {terminals}")
        }
    };
    shown(&format!("{} {}, home {}; {yori}", f.os, f.arch, f.home))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_server_is_described_before_the_plan() {
        let mut f = Facts { os: "Linux".into(), arch: "x86_64".into(), home: "/home/alice".into(), ..Facts::default() };
        assert_eq!(described(&f), "Linux x86_64, home /home/alice; no yori there yet");
        f.elsewhere = Some("/home/alice/bin/yori daemon".into());
        assert_eq!(described(&f), "Linux x86_64, home /home/alice; Yori runs there, but not from ~/.local/bin/yori");
        f.elsewhere = None;
        f.yori = Some("abc".into());
        f.daemon = Some("daemon 0.1.0 (build a) (pid 7)".into());
        f.running = vec!["alice/1".into()];
        assert_eq!(
            described(&f),
            "Linux x86_64, home /home/alice; yori 0.1.0 (build a) is there, its daemon running with 1 terminal"
        );
    }
}

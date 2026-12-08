//! `yori wait`: until each terminal waited on ends its
//! turn, needs its person, fails or exits, or the time runs out.

use super::{Ended, MOST_WAIT, client, failed, listed, needs_word, println_unless_json, refusal, state_word, usage};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use yori_client::orchestrate::{self, Refusal, Waited};
use yori_client::{Client, TerminalId, TerminalState};

/// `yori wait`.
pub async fn wait(
    on: Option<&str>,
    addresses: &[String],
    helpers: bool,
    timeout: u64,
    dials: &yori_client::Dials,
) -> Ended {
    if timeout == 0 || timeout > MOST_WAIT {
        return usage(format!("--timeout is 1 to {MOST_WAIT} seconds"));
    }
    if helpers == !addresses.is_empty() {
        return usage("say what to wait on: yori wait <terminal>…, or yori wait --helpers");
    }
    let c = match client(on, dials).await {
        Ok(c) => c,
        Err(e) => return e,
    };
    let began = Instant::now();
    let waited_on = match waited_on(&c, addresses, helpers).await {
        Ok(waited_on) => waited_on,
        Err(e) => return e,
    };
    for (id, shown) in &waited_on {
        if c.terminal(id.as_str()).is_some_and(|t| !orchestrate::reports(&t)) {
            eprintln!("yori: {shown} doesn't report its status: waiting until it ends");
        }
    }
    let ids: Vec<TerminalId> = waited_on.iter().map(|(id, _)| id.clone()).collect();
    let outcomes = match c.wait(&ids, Duration::from_secs(timeout)).await {
        Ok(o) => o,
        Err(e) => return failed(&e, ""),
    };
    let waited_secs = began.elapsed().as_secs_f64();
    let each: Vec<Value> =
        outcomes.iter().zip(&waited_on).map(|((id, w), (_, shown))| told(&c, id, w, shown, timeout)).collect();
    let overall = orchestrate::overall(outcomes.iter().map(|(_, w)| w));
    let json = match (helpers || each.len() > 1, each.first()) {
        (false, Some(one)) => {
            let mut one = one.clone();
            one["waited_secs"] = json!(waited_secs);
            one
        }
        _ => json!({
            "outcome": overall.outcome(),
            "address": Value::Null,
            "id": Value::Null,
            "waited_secs": waited_secs,
            "terminals": each,
        }),
    };
    Ended { code: overall.code(), json }
}

/// The terminals to wait on, each with its address as its machine writes
/// it: the caller's running helpers (`--helpers`), or those `addresses`
/// name; or how it ended.
async fn waited_on(c: &Client, addresses: &[String], helpers: bool) -> Result<Vec<(TerminalId, String)>, Ended> {
    let mut waited_on: Vec<(TerminalId, String)> = Vec::new();
    if helpers {
        let caller = match c.caller().await {
            Ok(Some(caller)) => caller,
            Ok(None) => return Err(usage("yori wait --helpers waits on the helpers of the terminal it runs in")),
            Err(e) => return Err(failed(&e, "")),
        };
        for s in c.sessions_now() {
            for t in s.terminals.iter().filter(|t| t.parent.as_ref() == Some(&caller.id)) {
                if matches!(t.state, TerminalState::Running | TerminalState::Unreachable) {
                    waited_on.push((t.id.clone(), format!("{}/{}", s.name, t.name)));
                }
            }
        }
    } else {
        for address in addresses {
            match listed(c, address) {
                Some((t, shown)) => waited_on.push((t.id, shown)),
                None => return Err(refusal(&Refusal::NotFound, address, None)),
            }
        }
    }
    Ok(waited_on)
}

/// How the wait on terminal `id` (`shown`) ended, said in words and given
/// back as its `--json` object.
fn told(c: &Client, id: &TerminalId, w: &Waited, shown: &str, timeout: u64) -> Value {
    let t = c.terminal(id.as_str());
    let a = t.as_ref().and_then(|t| t.agent.clone());
    let mut o = json!({
        "outcome": w.outcome(),
        "address": shown,
        "id": id.as_str(),
        "state": a.as_ref().map(|a| state_word(a.state)),
        "turn": a.as_ref().map(|a| a.turn),
    });
    match w {
        Waited::NeedsYou(needs) => o["needs"] = json!(needs.map(needs_word)),
        Waited::Exited(code) => o["code"] = json!(code),
        _ => {}
    }
    let words = match w {
        Waited::Finished => format!("{shown} finished its turn"),
        Waited::NeedsYou(Some(n)) => format!("{shown} needs you: {}", needs_word(*n)),
        Waited::NeedsYou(None) => format!("{shown} needs you"),
        Waited::Failed => format!("{shown} failed"),
        Waited::Exited(Some(code)) => format!("{shown} exited with code {code}"),
        Waited::Exited(None) => format!("{shown} ended"),
        Waited::TimedOut => format!("{shown} is still at it after {timeout} s"),
    };
    println_unless_json(&words);
    o
}

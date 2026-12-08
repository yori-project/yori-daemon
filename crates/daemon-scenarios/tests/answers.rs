//! `yori attach` in a terminal that answers what it is asked, run end to end:
//! the real binary in the harness's PTY, the person's terminal answering late
//! as over a slow link. Keys typed while the answers are on their way reach the
//! program exactly and in order, Ctrl-] d among them still detaches, and no
//! answer ever reaches the program, however late. (Not catalog scenarios: these
//! are not stories.)

use crate::run_with;
use std::time::Duration;
use yori_daemon_scenarios::InProcessMachines as _;
use yori_scenario::{Answering, Program, Role, RunOptions, Scenario, ScenarioFuture, World};

/// The first answer at once, the rest after the 2 s in which a terminal
/// that hasn't answered anything is given up on.
const LATE: Answering = Answering { first: Duration::ZERO, rest: Duration::from_millis(2500) };

fn keys_while_the_answers_come(w: &mut World) -> ScenarioFuture<'_> {
    Box::pin(async move {
        let m = w.machine("studio").in_process().await?;
        let alice = w.person("alice").answering(LATE).owner_on(&m).await?;
        let kai = w.person("kai").joins(&m, Role::Editor).await?;
        let t = alice.start(&m, "keys", Program::Shell).await?;
        // `cat -v` in a raw terminal shows every byte it gets.
        alice.types(&t, "stty raw -echo; echo raw-$((1+1)); cat -v\r").await?;
        alice.sees(&t, "raw-2").await?;
        kai.attach(&t).await?;
        // A, Alt-Enter, B, Alt-Backspace, C, Esc, then Ctrl-] d: each its
        // own press, all before her terminal has answered.
        for key in ["A", "\x1b\r", "B", "\x1b\x7f", "C", "\x1b"] {
            alice.types(&t, key).await?;
        }
        alice.detach(&t).await?;
        kai.sees(&t, "A^[^MB^[^?C^[").await?;
        // Back, while her terminal answers late again: nothing came between
        // the Esc and her next key (no `d`, nothing after detaching).
        alice.attach(&t).await?;
        alice.types(&t, "E").await?;
        kai.sees(&t, "A^[^MB^[^?C^[E").await?;
        // Once every answer is in, her next key follows E directly.
        alice.terminal_has_answered(&t).within(Duration::from_secs(10)).await?;
        alice.types(&t, "F").await?;
        kai.sees(&t, "A^[^MB^[^?C^[EF").await?;
        kai.never_saw(&t, "]4;")?;
        kai.never_saw(&t, "rgb:")?;
        Ok(())
    })
}

static KEYS_WHILE_THE_ANSWERS_COME: Scenario = Scenario {
    id: "S-998",
    name: "keys_while_the_answers_come",
    tags: &[],
    story: "keys typed while the answers come arrive exactly; no answer reaches the program",
    run: keys_while_the_answers_come,
};

#[test]
fn keys_typed_while_the_answers_come_arrive_exactly_and_no_answer_reaches_the_program() {
    let opts = RunOptions { timeout: Duration::from_secs(60), report_root: None, before_cleanup: None };
    let o = run_with(&KEYS_WHILE_THE_ANSWERS_COME, opts);
    assert!(o.passed, "{}\n{}", o.failure.as_deref().unwrap_or_default(), o.story);
}

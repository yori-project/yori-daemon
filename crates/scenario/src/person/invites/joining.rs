//! Joining with a key code from another machine: by the protocol, by the line
//! a person was given, or at the command line with `yori join`, and being
//! refused.

use super::{Invite, digits_after};
use crate::across;
use crate::cli::{Cli, CommandLineSetup, Purpose};
use crate::client::Client;
use crate::machine::Machine;
use crate::person::{Inner, Person, PersonBuilder, Swap, Terminal, an, valid_name};
use crate::wait::{CHECK_TIMEOUT, PROCESS_TIMEOUT};
use anyhow::{Context as _, Result, bail};
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use yori_net::code::KeyCode;
use yori_net::join::Joining;
use yori_net::quic::{Dialer, Timers};
use yori_proto::Role;

impl<'w> PersonBuilder<'w> {
    /// From the machine they're at (`on`), join the session `invite` is to
    /// with its key code, across the run's network: the code is proved to
    /// the inviting machine, both people compare the six digits their
    /// screens show and say yes when they match, and they are a member of
    /// that session with the invite's role. At the command line this is
    /// `yori join <code>` (studio found on the run's LAN by the code's
    /// tag), which then attaches them to the
    /// session's terminal (`t`'s session, by `t`), or lists a session of
    /// several, and every later `yori` command of theirs names the machine
    /// (`--on`).
    pub async fn joins_with(self, invite: &Invite, t: &Terminal) -> Result<Person> {
        let PersonBuilder { world, name, cli, at, yori, .. } = self;
        let steps = world.steps();
        let net = world.net().clone();
        let tracker = if cli { Some(world.tracker()?) } else { None };
        let what = format!(
            "joins {} on {} with its key code, across the network{}",
            invite.session,
            invite.machine.name(),
            if cli { ", at the yori command line" } else { "" }
        );
        let machine = invite.machine.clone();
        let person = steps
            .record(&name, what, async {
                let Some(at) = at else { bail!("say where {name} is first: `.on(&laptop).joins_with(..)`") };
                if !valid_name(&name) {
                    bail!("a person's name is lower case letters, not {name:?}");
                }
                if world.has_person(&name) {
                    bail!("there is already a person called {name}");
                }
                if t.machine != machine.name() || t.session != invite.session {
                    bail!("{t} isn't in {}", invite.session);
                }
                let link = net.between(&at, &machine)?;
                if machine.learns_its_endpoint().await?.is_none() {
                    bail!("{} doesn't listen for other machines (its `yori net` says so)", machine.name());
                }
                let address = link.address_of(&machine)?;
                let key = at.device_key()?.public();
                if let Some(tracker) = tracker {
                    let cli = Cli::new(&name, &at, steps.clone(), tracker, CommandLineSetup { answering: None, yori });
                    cli.set_on(machine.name());
                    join_at_the_command_line(&cli, &name, invite, t).await?;
                    return Ok(Person(Arc::new(Inner {
                        name: name.clone(),
                        machine: machine.clone(),
                        at,
                        key,
                        dialed: Some(address),
                        client: None,
                        cli: Some(cli),
                        added: None,
                        events: std::sync::Mutex::new(None),
                        steps: steps.clone(),
                        last_step: AtomicUsize::new(0),
                    })));
                }
                // As the client crate joins: dial, prove the code, compare.
                let dialer = Dialer::new(at.device_key()?, Timers::default());
                let code = KeyCode::parse(&invite.code)?;
                let joining = Joining::begin(&dialer, &[address.to_string()], &code, &name).await?;
                let digits = joining.code().digits();
                let (inviter, joined) =
                    tokio::join!(invite.by.confirms_join(invite, &name, Some(key), &digits), joining.confirm(true));
                inviter?;
                let joined = joined?;
                invite.by.is_told_joined(invite, &name).await?;
                let role = match joined.role {
                    yori_net::trust::TrustRole::Viewer => Role::Viewer,
                    yori_net::trust::TrustRole::Editor => Role::Editor,
                };
                if role != invite.role {
                    bail!("{name} joined as {} where the invite said {}", an(role), an(invite.role));
                }
                let stream = across::dial(&at, &machine, address).await?;
                let client = Client::connect(stream, &name, (role, None), steps.clone(), CHECK_TIMEOUT).await?;
                Ok(Person(Arc::new(Inner {
                    name: name.clone(),
                    machine: machine.clone(),
                    at,
                    key,
                    dialed: Some(address),
                    client: Some(Swap::new(client)),
                    cli: None,
                    added: None,
                    events: std::sync::Mutex::new(None),
                    steps: steps.clone(),
                    last_step: AtomicUsize::new(0),
                })))
            })
            .await?;
        world.add_person(person.clone());
        Ok(person)
    }

    /// At the command line of the machine they're at (`on`), run the `yori
    /// join <code> --at <address>` line `inviter`'s app copied from its
    /// Share dialog, to join `t`'s session on
    /// `machine`: its key code, at the address the run's network gives
    /// them for `machine`, which the dialog's "or another address of
    /// studio they can reach" stands for (each machine of a run reaches
    /// another at a front of its own link). They compare the six digits
    /// with the inviter's app, which asks in its Share dialog, and each
    /// says yes when they match; then the window attaches to `t`.
    pub async fn joins_with_the_line(
        self,
        line: &str,
        machine: &Machine,
        inviter: &Person,
        t: &Terminal,
    ) -> Result<Person> {
        let PersonBuilder { world, name, cli, at, yori, .. } = self;
        let steps = world.steps();
        let net = world.net().clone();
        let tracker = if cli { Some(world.tracker()?) } else { None };
        let what =
            format!("runs the copied `{line}` at the yori command line, at their own address of {}", machine.name());
        let person = steps
            .record(&name, what, async {
                let Some(at) = at else { bail!("say where {name} is first: `.cli().on(&kai_box)`") };
                let Some(tracker) = tracker else { bail!("{name} runs the line at the command line: `.cli()`") };
                if !valid_name(&name) {
                    bail!("a person's name is lower case letters, not {name:?}");
                }
                let words: Vec<&str> = line.split_whitespace().collect();
                let ["yori", "join", code, "--at", _] = words.as_slice() else {
                    bail!("{line:?} isn't a `yori join <code> --at <address>` line");
                };
                KeyCode::parse(code).with_context(|| format!("{line:?} has no key code"))?;
                let link = net.between(&at, machine)?;
                if machine.learns_its_endpoint().await?.is_none() {
                    bail!("{} doesn't listen for other machines (its `yori net` says so)", machine.name());
                }
                let address = link.address_of(machine)?;
                let key = at.device_key()?.public();
                let cli = Cli::new(&name, &at, steps.clone(), tracker, CommandLineSetup { answering: None, yori });
                cli.set_on(machine.name());
                let args: Vec<String> =
                    ["join", code, "--at", &address.to_string(), "--name", &name].map(str::to_string).to_vec();
                cli.begin_step();
                let window = cli.open(&args, Purpose::Shows(t.name().to_string())).await?;
                let asks = "does the screen of whoever invited you show ";
                let digits = cli.wait_for(PROCESS_TIMEOUT, |v| digits_after(&v.windows[window].printed(), asks)).await;
                let Some(digits) = digits else {
                    bail!(
                        "{name}'s `yori join` showed no code to compare\n{}",
                        cli.with(|v| v.windows[window].printed())
                    )
                };
                cli.press_window(window, "y\r")?;
                let Some(answering) = inviter.added_client() else {
                    bail!("{inviter} answers {name}'s join in a client an end adds, and has none");
                };
                answering.answers_the_join(inviter, &name, &digits).await?;
                let attached = cli
                    .wait_for(CHECK_TIMEOUT, |v| {
                        v.windows[window].status().is_some_and(|s| s.names(t.name())).then_some(())
                    })
                    .await;
                if attached.is_none() {
                    bail!("{name}'s `yori join` didn't attach to {t}\n{}", cli.describe(t.name()));
                }
                Ok(Person(Arc::new(Inner {
                    name: name.clone(),
                    machine: machine.clone(),
                    at,
                    key,
                    dialed: Some(address),
                    client: None,
                    cli: Some(cli),
                    added: None,
                    events: std::sync::Mutex::new(None),
                    steps: steps.clone(),
                    last_step: AtomicUsize::new(0),
                })))
            })
            .await?;
        world.add_person(person.clone());
        Ok(person)
    }

    /// From the machine they're at (`on`), try to join `machine` with the
    /// key code `code` (as typed), across the run's network, and be
    /// refused, told why (`reason`, part of it): nothing is recorded, and
    /// they aren't in the world afterwards.
    pub async fn is_refused_joining(self, machine: &Machine, code: &str, reason: &str) -> Result<()> {
        let PersonBuilder { world, name, at, .. } = self;
        let steps = world.steps();
        let net = world.net().clone();
        let what = format!("tries to join {} with a key code, and is refused: {reason:?}", machine.name());
        steps
            .record(&name, what, async {
                let Some(at) = at else { bail!("say where {name} is first: `.on(&desk)`") };
                let link = net.between(&at, machine)?;
                if machine.learns_its_endpoint().await?.is_none() {
                    bail!("{} doesn't listen for other machines (its `yori net` says so)", machine.name());
                }
                let dialer = Dialer::new(at.device_key()?, Timers::default());
                let code = KeyCode::parse(code)?;
                let address = link.address_of(machine)?.to_string();
                match Joining::begin(&dialer, &[address], &code, &name).await {
                    Ok(_) => bail!("{} took {name}'s key code", machine.name()),
                    Err(e) if format!("{e:#}").contains(reason) => Ok(()),
                    Err(e) => bail!("{name} was refused, but not saying {reason:?}: {e:#}"),
                }
            })
            .await
    }
}

/// `yori join <code>` (found on the run's LAN by the code's tag) in a
/// window that then shows `t`: both
/// people compare the digits their windows show, and type `y` when they
/// match.
async fn join_at_the_command_line(cli: &Cli, name: &str, invite: &Invite, t: &Terminal) -> Result<()> {
    // Found on the run's LAN by the code's tag: no
    // address typed; the run's LAN gives the link's.
    let args = vec!["join".to_string(), invite.code.clone(), "--name".into(), name.into()];
    cli.begin_step();
    let window = cli.open(&args, Purpose::Shows(t.name().to_string())).await?;
    let asks = "does the screen of whoever invited you show ";
    let digits = cli.wait_for(PROCESS_TIMEOUT, |v| digits_after(&v.windows[window].printed(), asks)).await;
    let Some(digits) = digits else {
        bail!("{name}'s `yori join` showed no code to compare\n{}", cli.with(|v| v.windows[window].printed()))
    };
    cli.press_window(window, "y\r")?;
    invite.by.confirms_join(invite, name, None, &digits).await?;
    invite.by.is_told_joined(invite, name).await?;
    // Attached: the window's title is the CLI's status for the session. A
    // session of several terminals is listed instead, and `yori join` ends
    // having joined it (S-103 joins one so).
    let joined = format!("joined {} on {}", invite.session, invite.machine.name());
    let attached = cli
        .wait_for(CHECK_TIMEOUT, |v| {
            let w = &v.windows[window];
            let listed = w.exited.is_some() && w.printed().contains(&joined);
            (listed || w.status().is_some_and(|s| s.names(t.name()) && s.driver.is_some())).then_some(())
        })
        .await;
    match attached {
        Some(()) => Ok(()),
        None => bail!("{name}'s `yori join` didn't attach to {t}\n{}", cli.describe(t.name())),
    }
}

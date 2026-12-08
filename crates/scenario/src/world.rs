//! One scenario run: its scratch root, machines and people, and the
//! transcript of everything they did and saw.

use crate::end_hooks::{EndHooks, end_hooks};
use crate::extension::Extensions;
use crate::lan::Lan;
use crate::machine::runtime::AddedKind;
use crate::machine::{FromTheRun, Machine, MachineBuilder};
use crate::net::{self, Net};
use crate::person::{Person, PersonBuilder};
use crate::run_release_host::RunReleaseHost;
use crate::scratch::Scratch;
use crate::transcript::{Steps, Transcript};
use crate::watchdog::{Tracker, Watchdog};
use anyhow::{Context as _, Result, bail};
use std::path::Path;
use std::sync::Arc;

/// One run. Create machines with [`World::machine`] and people with
/// [`World::person`]; [`World::finish`] stops everything it started.
/// Dropping a world that wasn't finished kills its daemons at once.
pub struct World {
    title: String,
    steps: Arc<Steps>,
    scratch: Scratch,
    watchdog: Option<Arc<Watchdog>>,
    machines: Vec<Machine>,
    people: Vec<Person>,
    /// The network between the machines.
    net: Net,
    /// The run's LAN, made with its first machine.
    lan: Option<Lan>,
    /// The run's release host, which every machine's processes fetch
    /// releases from, started with its first machine.
    release_host: Option<RunReleaseHost>,
    /// Its servers reached by SSH, and the run's ssh.
    servers: Vec<crate::server::Server>,
    ssh: Option<crate::server::SshSetup>,
    /// What its ends add to it (the display its apps open their windows
    /// on, the run's relay), each ended with it.
    extensions: Extensions,
    /// Its end's hooks: what it checks of its machines' daemons' files,
    /// how it places a machine's build, which scenarios may wait.
    hooks: &'static EndHooks,
    /// The runner deletes the scratch root itself, after its hook.
    runner_cleans_up: bool,
    finished: bool,
    /// The home relay of every machine made from now on, as its
    /// `config.toml` writes it; none until an end's relay starts.
    relay: Option<String>,
}

impl World {
    /// A new world with a fresh scratch root under `/tmp/yori-<random>`,
    /// and its watchdog, so the root is removed even if the harness dies.
    /// Refused until this process's end gave its hooks
    /// ([`crate::use_end_hooks`]).
    pub fn new(title: &str) -> Result<World> {
        let hooks = end_hooks()?;
        // Every machine, app and `yori` of a run is on the short timers, as
        // the harness itself (`yori_proto::timers`; daemon-testing.md, "Timers in
        // tests").
        yori_proto::timers::use_short();
        // Before anything is made: a seed asked for that can't be had stops the run.
        let seed = net::run_seed()?;
        let scratch = Scratch::new()?;
        let watchdog = match Watchdog::start(scratch.root()) {
            Ok(w) => w,
            Err(e) => {
                scratch.remove();
                return Err(e);
            }
        };
        let steps = Arc::new(Steps::new());
        Ok(World {
            title: title.into(),
            net: Net::with(seed, Some(steps.clone())),
            lan: None,
            release_host: None,
            servers: Vec::new(),
            ssh: None,
            steps,
            scratch,
            watchdog: Some(Arc::new(watchdog)),
            machines: Vec::new(),
            people: Vec::new(),
            extensions: Extensions::default(),
            hooks,
            runner_cleans_up: false,
            finished: false,
            relay: None,
        })
    }

    /// A new machine called `name`: `w.machine("studio").await?` runs the
    /// real daemon binary; an end may add another kind (the daemon's end's
    /// `.in_process()`, which runs it inside the harness, for people with
    /// exact roles).
    pub fn machine(&mut self, name: &str) -> MachineBuilder<'_> {
        MachineBuilder::new(self, name)
    }

    /// A new person called `name`: `.owner_on(&m)` or `.joins(&m, role)`.
    pub fn person(&mut self, name: &str) -> PersonBuilder<'_> {
        PersonBuilder::new(self, name)
    }

    /// Every machine made from now on has the home relay `written` (a
    /// relay as `network.relay` writes it: `host:port#<pin>`).
    pub fn machines_know_the_relay_as(&mut self, written: String) {
        self.relay = Some(written);
    }

    /// The network between this run's machines: a loopback shim, so
    /// `w.net().between(&laptop, &studio)?` is the only path between them,
    /// and `.latency(d)?`, `.loss(pct)?`, `.partition()?`, `.heal()?` and
    /// `.partitions_for(d).await?` change it. Its seed is in
    /// the story and the report.
    pub fn net(&self) -> &Net {
        &self.net
    }

    /// The run's LAN, once it has a machine.
    #[cfg(test)]
    pub(crate) fn lan(&self) -> Option<&Lan> {
        self.lan.as_ref()
    }

    /// A scenario that can't run until machines can dial each other (the QUIC
    /// transport) calls this first: until then the run ends here as pending,
    /// neither passed nor failed (`crate::across`).
    pub fn needs_the_transport(&self) -> Result<()> {
        crate::across::transport_exists()
    }

    /// A scenario whose story needs `tasks` (roadmap task ids) calls
    /// this first: while any of them isn't built (its end's `UNBUILT`,
    /// [`crate::Waiting`]), the run ends here as pending, neither passed nor
    /// failed, saying what it waits for (`crate::pending`); once all are,
    /// this does nothing. Only a scenario its end's `MAY_PEND` lists with
    /// exactly these tasks may be pending.
    pub fn needs(&self, tasks: &[&str]) -> Result<()> {
        let waiting: Vec<(String, String)> = tasks
            .iter()
            .filter_map(|t| self.hooks.waiting.unbuilt(t).map(|what| (t.to_string(), what.to_string())))
            .collect();
        if waiting.is_empty() { Ok(()) } else { Err(crate::Pending::on(waiting).into()) }
    }

    /// The scratch root every machine's home is in.
    pub fn root(&self) -> &Path {
        self.scratch.root()
    }

    /// The watchdog's process id (until the world has finished).
    pub fn watchdog_pid(&self) -> Option<u32> {
        self.watchdog.as_deref().and_then(Watchdog::pid)
    }

    /// Everything so far: steps, machines, and what each person was shown.
    pub fn transcript(&self) -> Transcript {
        Transcript {
            title: self.title.clone(),
            steps: self.steps.snapshot(),
            machines: self.machines.iter().map(Machine::record).collect(),
            people: self.people.iter().map(Person::record).collect(),
            root: self.scratch.root().to_path_buf(),
            net: self.net.record(),
            programs: crate::runner::programs::prepared().to_vec(),
        }
    }

    /// Stop everything this world started: people hang up, every terminal
    /// is ended, daemons stop, the watchdog exits. Files stay until the
    /// world is dropped (or, under [`crate::run`], until after its hook).
    pub async fn finish(&mut self) -> Result<()> {
        if self.finished {
            return Ok(());
        }
        self.finished = true;
        for p in &self.people {
            p.leave();
        }
        // CLI people's windows are processes: wait until they're reaped.
        for p in &self.people {
            p.gone().await;
        }
        let mut first_error = None;
        // Its servers go first: an ssh connection to one ends with it.
        for s in &self.servers {
            if let Err(e) = s.stop().await {
                first_error.get_or_insert(e.context(format!("removing the server {}", s.name())));
            }
        }
        for m in &self.machines {
            if let Err(e) = m.stop().await {
                first_error.get_or_insert(e.context(format!("stopping {}", m.name())));
            }
        }
        self.net.close();
        if let Some(lan) = &self.lan {
            lan.close();
        }
        if let Err(e) = self.extensions.finish().await {
            first_error.get_or_insert(e);
        }
        if let Some(w) = self.watchdog.take() {
            w.finish().await;
        }
        match first_error {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// `from` and `to` as a pairing leaves them, set up by
    /// the harness before anyone uses them: `to` lets `from`'s device key
    /// in as one of its owners (`yori trust add` there, the `TrustAdd` it
    /// sends), and `from` dials `to` from now on (`yori machines add`
    /// here, `MachineAdd`) at the one address the run's link gives it, so
    /// everything between them goes through the link.
    pub async fn pairs(&self, from: &Machine, to: &Machine) -> Result<()> {
        let what = format!(
            "pairs {} with {}: {} lets it in, and it dials {} through the run's link",
            from.name(),
            to.name(),
            to.name(),
            to.name()
        );
        let link = self.net.between(from, to);
        self.steps
            .record(from.name(), what, async {
                let link = link?;
                if from.name() == to.name() {
                    bail!("{} needn't pair with itself", from.name());
                }
                let key = from.device_key()?.public().to_string();
                to.runs_yori(&["trust", "add", "--device", &key, "--name", from.name()]).await?;
                if to.learns_its_endpoint().await?.is_none() {
                    bail!("{} doesn't listen for other machines once it trusts {}", to.name(), from.name());
                }
                let at = link.address_of(to)?.to_string();
                let key = to.device_key()?.public().to_string();
                from.runs_yori(&["machines", "add", to.name(), &at, "--key", &key]).await?;
                Ok(())
            })
            .await
    }

    /// The run failed: each app person's app keeps a shot of its window
    /// and its last state for the report, before anything stops.
    pub(crate) async fn keep_evidence(&self) {
        for p in &self.people {
            p.keep_evidence().await;
        }
    }

    /// The steps of this run, which its story tells: an end records its
    /// own in them.
    pub fn steps(&self) -> Arc<Steps> {
        self.steps.clone()
    }

    pub(crate) async fn add_machine(
        &mut self,
        name: &str,
        added: Option<AddedKind>,
        settings: crate::machine::Settings,
    ) -> Result<Machine> {
        if self.finished {
            bail!("this world has finished");
        }
        if self.machines.iter().any(|m| m.name() == name) {
            bail!("there is already a machine called {name}");
        }
        let home = self.scratch.make_home(name).await?;
        self.scratch.check_inside(&home)?;
        let lan = match &self.lan {
            Some(lan) => lan.clone(),
            None => self.lan.insert(Lan::start(self.net.clone()).await?).clone(),
        };
        if self.release_host.is_none() {
            let root = self.scratch.root().join("run-releases");
            self.release_host = Some(RunReleaseHost::start(root, self.steps.clone()).await?);
        }
        let settings = crate::machine::Settings {
            lan: Some(lan.address()),
            relay: self.relay.clone(),
            releases: Some(self.run_release_host()?.releases_for(name)),
            ..settings
        };
        let machine = Machine::start(name, home, (added, settings), self.shared_with_machines()).await?;
        self.machines.push(machine.clone());
        lan.add(&machine);
        // Listed first, so it is stopped at the end whatever this says.
        machine.listened_only_on_loopback().await?;
        Ok(machine)
    }

    /// The run's release host, which every process of its machines fetches
    /// releases from (`YORI_RELEASES`). Started with the run's first
    /// machine.
    pub fn run_release_host(&self) -> Result<RunReleaseHost> {
        self.release_host.clone().context("the run's release host starts with its first machine: make one first")
    }

    /// A server reached by SSH from `from` (`crate::server`).
    pub(crate) async fn add_server(&mut self, name: &str, from: &Machine) -> Result<crate::server::Server> {
        if self.finished {
            bail!("this world has finished");
        }
        if self.machine_named(name) || self.servers.iter().any(|s| s.name() == name) {
            bail!("there is already a machine called {name}");
        }
        let link = self.net.link(from.name(), name)?;
        let tracker = self.tracker()?;
        let root = self.scratch.root().to_path_buf();
        let server = crate::server::start(name, from, &root, &mut self.ssh, link, self.steps.clone(), tracker).await?;
        self.servers.push(server.clone());
        Ok(server)
    }

    /// The world's watchdog, for code that starts processes away from the
    /// world (a CLI person's windows, an end's own processes): each is
    /// guarded by its process group.
    pub fn tracker(&self) -> Result<Tracker> {
        match &self.watchdog {
            Some(dog) if !self.finished => Ok(dog.tracker()),
            _ => bail!("this world has finished"),
        }
    }

    pub(crate) fn machine_named(&self, name: &str) -> bool {
        self.machines.iter().any(|m| m.name() == name)
    }

    pub(crate) fn has_person(&self, name: &str) -> bool {
        self.people.iter().any(|p| p.has_name(name))
    }

    pub(crate) fn add_person(&mut self, p: Person) {
        self.people.push(p);
    }

    /// From now on the runner deletes the scratch root, not `Drop`.
    pub(crate) fn hand_cleanup_to_runner(&mut self) {
        self.runner_cleans_up = true;
    }

    /// What a machine of this run shares with it.
    fn shared_with_machines(&self) -> FromTheRun {
        let (checks, builds) = (self.hooks.checks.clone(), self.hooks.builds.clone());
        FromTheRun { steps: self.steps.clone(), watchdog: self.watchdog.clone(), checks, builds }
    }

    /// Which of its end's scenarios may wait for a later task.
    pub(crate) fn waiting(&self) -> crate::Waiting {
        self.hooks.waiting
    }

    /// Its extensions, for [`World::extension`].
    pub(crate) fn extensions(&mut self) -> &mut Extensions {
        &mut self.extensions
    }

    pub(crate) fn remove_files(&self) {
        self.scratch.remove();
    }
}

impl Drop for World {
    fn drop(&mut self) {
        if !self.finished {
            // No waiting in a destructor: hang up and SIGKILL the daemons.
            // In-process terminals end when this process exits and their
            // terminals close; `finish` is the way to end them sooner.
            for p in &self.people {
                p.leave();
                p.kill_added();
            }
            for s in &self.servers {
                s.kill_now();
            }
            self.extensions.kill_now();
            for m in &self.machines {
                m.kill_now();
            }
            self.net.close();
            if let Some(lan) = &self.lan {
                lan.close();
            }
        }
        if !self.runner_cleans_up {
            self.scratch.remove();
        }
    }
}

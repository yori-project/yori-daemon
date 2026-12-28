//! The step that sets up the agents installed here: Yori's MCP servers, how to
//! use its tools, and the hook that lets it reopen a chat.
//!
//! To support another agent, add it to `agents/agents.toml`. An agent whose
//! file has a new shape needs that shape in the module of its part.

mod files;
mod hooks;
mod instructions;
mod json;
mod servers;
mod title;

use crate::guard;

use crate::{Environment, Item, PartKey, PartSpec, Parts, Presence, Reason, Step};
use serde::Deserialize;
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};

pub const ID: &str = "agents";
/// Raise it only when the step does something not agreed to, and give what is
/// new that number in [`Kind::since`].
pub const REVISION: u32 = 1;
pub const TITLE: &str = "Connect your agents";
pub const LINE: &str =
    "They can open pages in Yori's browser, show you files, and pick up their chats after a restart.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Install,
    Remove,
}

/// One of Yori's MCP servers.
#[derive(Debug)]
struct Server {
    name: &'static str,
    args: &'static [&'static str],
    /// A flag the person may have added, which is kept.
    optional_flag: Option<&'static str>,
}

const TOOLS: Server = Server { name: "yori", args: &["mcp"], optional_flag: Some("--orchestrate") };
const BROWSER: Server = Server { name: "yori-browser", args: &["browser", "mcp"], optional_flag: None };

/// What a part is. Its name is what the record keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Tools,
    Browser,
    Instructions,
    Hook,
    Title,
}

impl Kind {
    const ALL: [Kind; 5] = [Kind::Tools, Kind::Browser, Kind::Instructions, Kind::Hook, Kind::Title];

    fn name(self) -> &'static str {
        match self {
            Kind::Tools => "tools",
            Kind::Browser => "browser",
            Kind::Instructions => "instructions",
            Kind::Hook => "chat-hook",
            Kind::Title => "tab-title",
        }
    }

    fn named(name: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|kind| kind.name() == name)
    }

    /// The revision that introduced it.
    fn since(self) -> u32 {
        1
    }
}

#[derive(Debug, Deserialize)]
struct Catalog {
    agent: Vec<Agent>,
}

#[derive(Debug, Deserialize)]
struct Agent {
    id: String,
    name: String,
    program: String,
    #[serde(default)]
    shared_folder: bool,
    folder: String,
    folder_var: Option<String>,
    instructions: String,
    server: Option<ServerFile>,
    hook: Option<HookFile>,
    title: Option<TitleFile>,
}

#[derive(Debug, Deserialize)]
struct ServerFile {
    file: String,
    home_file: Option<String>,
    #[serde(flatten)]
    schema: servers::Schema,
}

#[derive(Debug, Deserialize)]
struct HookFile {
    file: String,
    shape: hooks::Shape,
}

#[derive(Debug, Deserialize)]
struct TitleFile {
    folder: String,
    file: String,
    key: String,
    value: serde_json::Value,
    needs: String,
}

/// Whose agents, and which `yori` they are to run.
#[derive(Debug, Clone)]
pub struct Place {
    home: PathBuf,
    /// `YORI_HOME/bin/yori`, which stays when Yori is updated.
    yori: String,
    /// The person's own environment, as their terminals have it.
    environment: Environment,
    /// Files outside this folder are never changed, in tests.
    inside: Option<PathBuf>,
}

impl Place {
    /// The person's real home. Refused for a scratch or preview home of Yori,
    /// and for a `yori` in a build tree, which will go.
    pub fn real(yori: &Path, environment: Environment) -> io::Result<Place> {
        let home = guard::real()?;
        if !guard::stable(yori) {
            return Err(io::Error::other(format!("{} isn't an installed yori", yori.display())));
        }
        Place { home, yori: String::new(), environment, inside: None }.running(yori)
    }

    /// A stand-in home, for tests: nothing outside it is changed.
    pub fn stand_in(home: &Path, yori: &Path, environment: Environment) -> io::Result<Place> {
        let home = home.canonicalize()?;
        Place { inside: Some(home.clone()), home, yori: String::new(), environment }.running(yori)
    }

    fn running(self, yori: &Path) -> io::Result<Place> {
        let yori = yori.to_str().filter(|_| yori.is_absolute());
        let yori = yori.ok_or_else(|| io::Error::other("yori's path isn't absolute UTF-8"))?.to_string();
        Ok(Place { yori, ..self })
    }

    fn has_program(&self, name: &str) -> bool {
        let path = self.environment.get("PATH").map(OsString::as_os_str).unwrap_or(OsStr::new(""));
        std::env::split_paths(path).any(|folder| folder.is_absolute() && is_program(&folder.join(name)))
    }
}

fn is_program(path: &Path) -> bool {
    let Ok(meta) = path.metadata() else { return false };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        const ANYONE_RUNS: u32 = 0o111;
        meta.is_file() && meta.permissions().mode() & ANYONE_RUNS != 0
    }
    #[cfg(not(unix))]
    meta.is_file()
}

/// The names of the variables that move an agent's settings, and `PATH`: what
/// a caller may say of its own environment.
pub fn variables() -> Vec<String> {
    let moved = catalog().into_iter().filter_map(|agent| agent.folder_var);
    moved.chain(["PATH".to_string()]).collect()
}

fn catalog() -> Vec<Agent> {
    let catalog: Catalog = toml::from_str(include_str!("agents/agents.toml")).expect("the shipped catalog is read");
    catalog.agent
}

/// The step, for one place.
#[derive(Debug)]
pub struct Agents {
    place: Place,
    catalog: Vec<Agent>,
}

impl Agents {
    pub fn at(place: Place) -> Agents {
        Agents { place, catalog: catalog() }
    }

    fn agent(&self, id: &str) -> Option<&Agent> {
        self.catalog.iter().find(|agent| agent.id == id)
    }

    fn is_installed(&self, agent: &Agent) -> bool {
        self.place.has_program(&agent.program) || (!agent.shared_folder && self.folder(agent).0.is_dir())
    }

    /// The agent's settings folder, and whether the person moved it.
    fn folder(&self, agent: &Agent) -> (PathBuf, bool) {
        let named = agent.folder_var.as_ref().and_then(|name| self.place.environment.get(name)).map(PathBuf::from);
        match named.filter(|folder| folder.is_absolute()) {
            Some(folder) => (folder, true),
            None => (self.place.home.join(&agent.folder), false),
        }
    }

    fn item(&self, agent: &Agent) -> Item {
        let (folder, moved) = self.folder(agent);
        let server = agent.server.as_ref().map(|server| match &server.home_file {
            Some(name) if !moved => self.place.home.join(name),
            _ => folder.join(&server.file),
        });
        let hook = agent.hook.as_ref().map(|hook| folder.join(&hook.file));
        let title = agent.title.as_ref().map(|title| self.place.home.join(&title.folder).join(&title.file));
        let files = [
            (Kind::Tools, server.clone()),
            (Kind::Browser, server),
            (Kind::Instructions, Some(folder.join(&agent.instructions))),
            (Kind::Hook, hook),
            (Kind::Title, title),
        ];
        let parts = files.into_iter().filter_map(|(kind, file)| {
            let key = PartKey { item: agent.id.clone(), part: kind.name().into(), file: file? };
            Some(PartSpec { key, since: kind.since() })
        });
        Item { id: agent.id.clone(), name: agent.name.clone(), parts: parts.collect() }
    }

    fn edited(&self, key: &PartKey, text: &str, action: Action) -> Result<String, Reason> {
        let Some((agent, kind)) = self.part(key) else { return Ok(text.into()) };
        let yori = &self.place.yori;
        match (kind, &agent.server, &agent.hook, &agent.title) {
            (Kind::Tools, Some(server), ..) => server.schema.merge(text, action, &TOOLS, yori),
            (Kind::Browser, Some(server), ..) => server.schema.merge(text, action, &BROWSER, yori),
            (Kind::Instructions, ..) => instructions::merge(text, action),
            (Kind::Hook, _, Some(hook), _) => hooks::merge(hook.shape, text, action, yori),
            (Kind::Title, .., Some(title)) => title::merge(&title.key, &title.value, text, action),
            _ => Ok(text.into()),
        }
    }

    fn is_there(&self, key: &PartKey, text: &str) -> Result<bool, Reason> {
        let Some((agent, kind)) = self.part(key) else { return Ok(false) };
        match (kind, &agent.server, &agent.hook, &agent.title) {
            (Kind::Tools, Some(server), ..) => server.schema.is_there(text, &TOOLS),
            (Kind::Browser, Some(server), ..) => server.schema.is_there(text, &BROWSER),
            (Kind::Instructions, ..) => Ok(instructions::is_there(text)),
            (Kind::Hook, _, Some(hook), _) => hooks::is_there(hook.shape, text),
            (Kind::Title, .., Some(title)) => title::is_there(&title.key, &title.value, text),
            _ => Ok(false),
        }
    }

    fn part(&self, key: &PartKey) -> Option<(&Agent, Kind)> {
        Some((self.agent(&key.item)?, Kind::named(&key.part)?))
    }

    /// The settings folder of the agent a part belongs to. That of a file which
    /// stays where it is under the home, whatever the person moves, is the
    /// agent's own there; any other file is in its folder.
    fn settings_folder(&self, key: &PartKey) -> Option<PathBuf> {
        let (agent, kind) = self.part(key)?;
        let home_file = agent.server.as_ref().and_then(|server| server.home_file.as_ref());
        let stays = kind == Kind::Title || home_file.is_some_and(|file| key.file == self.place.home.join(file));
        if stays { Some(self.place.home.join(&agent.folder)) } else { key.file.parent().map(Path::to_path_buf) }
    }

    fn has_what_it_needs(&self, key: &PartKey) -> Result<(), Reason> {
        match self.part(key) {
            Some((Agent { title: Some(title), .. }, Kind::Title)) if !self.place.has_program(&title.needs) => {
                Err(Reason::NeedsProgram(title.needs.clone()))
            }
            _ => Ok(()),
        }
    }

    /// The folder of an agent that is installed but has never run.
    fn make_folder_for(&self, file: &Path) -> Result<(), Reason> {
        let Some(folder) = file.parent().filter(|folder| !folder.exists()) else { return Ok(()) };
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.recursive(true).create(folder).map_err(|_| Reason::NotWritable)
    }
}

impl Step for Agents {
    /// The agents installed here, each with what it takes.
    fn items(&self) -> Vec<Item> {
        self.catalog.iter().filter(|agent| self.is_installed(agent)).map(|agent| self.item(agent)).collect()
    }

    /// The edit itself, made to an empty file: what a run writes and nothing
    /// of what is there.
    fn adds(&self, key: &PartKey) -> Result<String, Reason> {
        self.has_what_it_needs(key)?;
        let now = files::read(&key.file)?.unwrap_or_default();
        self.edited(key, &now, Action::Install)?;
        self.edited(key, "", Action::Install)
    }
}

impl Parts for Agents {
    fn knows(&self, key: &PartKey) -> bool {
        self.part(key).is_some()
    }

    fn look(&self, key: &PartKey) -> Result<Presence, Reason> {
        let Some(text) = files::read(&key.file)? else {
            let is_there = self.settings_folder(key).is_some_and(|folder| folder.is_dir());
            return Ok(if is_there { Presence::Absent } else { Presence::Uninstalled });
        };
        Ok(if self.is_there(key, &text)? { Presence::Ours } else { Presence::Absent })
    }

    fn write(&self, key: &PartKey, _revision: u32) -> Result<(), Reason> {
        self.has_what_it_needs(key)?;
        self.make_folder_for(&key.file)?;
        files::change(&key.file, self.place.inside.as_deref(), |text| self.edited(key, text, Action::Install))
    }

    fn take_out(&self, key: &PartKey) -> Result<(), Reason> {
        if files::read(&key.file)?.is_none() {
            return Ok(());
        }
        files::change(&key.file, self.place.inside.as_deref(), |text| self.edited(key, text, Action::Remove))
    }
}

#[cfg(test)]
mod tests;

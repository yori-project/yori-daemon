//! The systemd user manager: found from the environment, Yori's processes
//! started in scopes of its slice, and the slice's memory guard set and
//! read back.

use super::cgroups::read;
use super::{MEMORY_SHARE, SLICE, SLICE_VAR, imp};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use yori_proto::MemoryGuard;

/// A systemd user manager to start Yori's processes in scopes of [`SLICE`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Systemd {
    run: PathBuf,
    ctl: PathBuf,
    runtime_dir: OsString,
    slice: String,
}

impl Systemd {
    /// The user manager this process's environment reaches, or why there is none.
    pub fn from_env() -> Result<Systemd, String> {
        Systemd::find(|k| std::env::var_os(k))
    }

    /// The user manager the environment `env` reaches: it needs
    /// `XDG_RUNTIME_DIR` (a clean environment has none, and then this says
    /// so), cgroup v2, the manager's private socket, and `systemd-run` and
    /// `systemctl`. `YORI_SLICE` names another slice than [`SLICE`].
    pub fn find(env: impl Fn(&str) -> Option<OsString>) -> Result<Systemd, String> {
        let slice = match env(SLICE_VAR) {
            None => SLICE.to_string(),
            Some(s) => {
                let s = s.to_string_lossy().into_owned();
                if !is_slice_name(&s) {
                    return Err(format!("{SLICE_VAR}={s:?} isn't a systemd slice name"));
                }
                if !is_yori_slice(&s) {
                    return Err(format!(
                        "{SLICE_VAR}={s:?} isn't one of Yori's own slices: it must start with \"yori\" \
                         (its memory is capped)"
                    ));
                }
                s
            }
        };
        imp::supported()?;
        let runtime_dir = env("XDG_RUNTIME_DIR")
            .filter(|d| !d.is_empty())
            .ok_or("XDG_RUNTIME_DIR isn't set, so there is no systemd user manager to ask")?;
        let private = Path::new(&runtime_dir).join("systemd/private");
        if !private.exists() {
            return Err(format!("no systemd user manager runs ({} doesn't exist)", private.display()));
        }
        let path = env("PATH").unwrap_or_default();
        let find = |name: &str| {
            std::env::split_paths(&path)
                .chain([PathBuf::from("/usr/bin"), PathBuf::from("/bin")])
                .map(|d| d.join(name))
                .find(|p| p.is_absolute() && p.is_file())
                .ok_or(format!("{name} isn't installed"))
        };
        Ok(Systemd { run: find("systemd-run")?, ctl: find("systemctl")?, runtime_dir, slice })
    }

    /// The slice Yori's processes run in.
    pub fn slice(&self) -> &str {
        &self.slice
    }

    /// A command that runs `program` in a new transient scope `<unit>-<random>.scope`
    /// in the slice; `systemd-run` execs it in place, so its pid is the
    /// program's. `delegate`: the scope's cgroup is the program's to divide
    /// (a holder's is). Add the program's arguments to it.
    pub fn scoped(&self, unit: &str, delegate: bool, program: &Path) -> std::process::Command {
        let mut cmd = crate::platform::command::new(&self.run);
        cmd.env("XDG_RUNTIME_DIR", &self.runtime_dir)
            .args(["--user", "--scope", "--quiet", "--collect"])
            .arg(format!("--slice={}", self.slice))
            .arg(format!("--unit={unit}-{}", random_hex()));
        if delegate {
            // Its terminals' cgroups are capped one by one; systemd's
            // default TasksMax for the scope would otherwise be shared by
            // all of them (and a terminal starved by it reports no hit).
            cmd.arg("--property=Delegate=yes").arg("--property=TasksMax=infinity");
        }
        cmd.arg("--").arg(program);
        cmd
    }

    /// `systemctl --user` with the manager's runtime dir.
    fn systemctl(&self, args: &[&str]) -> Result<String, String> {
        let out = crate::platform::command::new(&self.ctl)
            .env("XDG_RUNTIME_DIR", &self.runtime_dir)
            .arg("--user")
            .args(args)
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|e| format!("running systemctl: {e}"))?;
        if !out.status.success() {
            let said = String::from_utf8_lossy(&out.stderr);
            return Err(format!("systemctl --user {} failed: {}", args.join(" "), said.trim()));
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    /// Give the slice its memory guard: its `MemoryMax`, set to
    /// [`MEMORY_SHARE`]% of RAM for this boot (`systemctl --user
    /// set-property --runtime`) only if nothing set it: a user's own
    /// setting (a unit file, a drop-in, or `systemctl --user set-property`,
    /// for this boot or for good) is kept, even `MemoryMax=infinity`
    /// ([`Systemd::own_memory_max`]). Blocks for up to three `systemctl`
    /// calls. What is really in force is [`Systemd::memory_guard`].
    pub fn guard_memory(&self) -> Result<(), String> {
        if self.own_memory_max()?.is_some() {
            return Ok(());
        }
        let max = self.systemctl(&["show", &self.slice, "--property=MemoryMax", "--value"])?;
        if max == "infinity" {
            let share = format!("MemoryMax={MEMORY_SHARE}%");
            self.systemctl(&["set-property", "--runtime", &self.slice, &share])?;
        }
        Ok(())
    }

    /// The `MemoryMax` the slice's own unit file or drop-ins set, if any
    /// (the last one wins; an empty one undoes those before it). Every
    /// `systemctl --user set-property` is a drop-in, at runtime or not, so
    /// this tells a value somebody set (even `infinity`) from the default.
    /// A Yori daemon's own 80% from earlier this boot counts too, and is
    /// kept. Blocks for a `systemctl` call.
    pub fn own_memory_max(&self) -> Result<Option<String>, String> {
        let shown = self.systemctl(&["show", &self.slice, "--property=FragmentPath", "--property=DropInPaths"])?;
        Ok(memory_max_set_by(&shown))
    }

    /// The memory guard in force now, read from the slice's own cgroup
    /// (its `memory.max`, with the memory controller enabled for it), never
    /// from what systemd was asked. Blocks for a `systemctl` call.
    pub fn memory_guard(&self) -> MemoryGuard {
        let none = |why: String| MemoryGuard::None { why };
        let group = match self.systemctl(&["show", &self.slice, "--property=ControlGroup", "--value"]) {
            Ok(g) if !g.is_empty() => g,
            Ok(_) => return none(format!("nothing runs in {} yet, so no MemoryMax is in force", self.slice)),
            Err(e) => return none(e),
        };
        let dir = Path::new("/sys/fs/cgroup").join(group.trim_start_matches('/'));
        let controllers = read(&dir.join("cgroup.controllers")).unwrap_or_default();
        if !controllers.split_whitespace().any(|c| c == "memory") {
            return none(format!("the memory controller isn't enabled for {}", self.slice));
        }
        match read(&dir.join("memory.max")).map(|m| m.trim().to_string()) {
            Ok(m) if m == "max" => match self.own_memory_max() {
                Ok(Some(own)) => none(format!("your own MemoryMax={own} for {} is kept", self.slice)),
                _ => none(format!("{} has no MemoryMax", self.slice)),
            },
            Ok(m) => match m.parse::<u64>() {
                Ok(max) => MemoryGuard::Slice { slice: self.slice.clone(), max, ram: ram() },
                Err(_) => none(format!("{}'s memory.max reads {m:?}", self.slice)),
            },
            Err(e) => none(e),
        }
    }
}

/// [`Systemd::own_memory_max`] from `systemctl show`'s `FragmentPath=` and
/// `DropInPaths=` lines (`shown`): the files they name, read in the order
/// systemd applies them (the unit file, then its drop-ins).
pub(super) fn memory_max_set_by(shown: &str) -> Option<String> {
    let (mut fragment, mut drop_ins) = (Vec::new(), Vec::new());
    for line in shown.lines() {
        if let Some(path) = line.strip_prefix("FragmentPath=") {
            fragment.extend(path.split_whitespace().map(PathBuf::from));
        } else if let Some(paths) = line.strip_prefix("DropInPaths=") {
            drop_ins.extend(paths.split_whitespace().map(PathBuf::from));
        }
    }
    let mut set = None;
    for file in fragment.iter().chain(&drop_ins) {
        // One that can't be read sets nothing we can know of.
        if let Some(value) = read(file).ok().and_then(|unit| memory_max_in(&unit)) {
            set = Some(value);
        }
    }
    set.filter(|v| !v.is_empty())
}

/// The last `MemoryMax=` in the `[Slice]` section of the unit file (or
/// drop-in) `unit`, trimmed: `Some("")` for an empty one (which undoes
/// earlier ones), `None` if it sets none.
pub(super) fn memory_max_in(unit: &str) -> Option<String> {
    let mut in_slice = false;
    let mut set = None;
    for line in unit.lines().map(str::trim) {
        if line.starts_with('[') {
            in_slice = line == "[Slice]";
        } else if in_slice
            && let Some((key, value)) = line.split_once('=')
            && key.trim() == "MemoryMax"
        {
            set = Some(value.trim().to_string());
        }
    }
    set
}

/// A unit name of a slice: letters, digits and `:_.-`, ending `.slice`
/// (dashes nest it: `a-b.slice` is inside `a.slice`).
pub(super) fn is_slice_name(s: &str) -> bool {
    let Some(stem) = s.strip_suffix(".slice") else { return false };
    !stem.is_empty()
        && s.len() <= 200
        && !stem.starts_with('-')
        && !stem.ends_with('-')
        && !stem.contains("--")
        && stem.chars().all(|c| c.is_ascii_alphanumeric() || ":_.-".contains(c))
}

/// One of Yori's own slices (`yori….slice`): the memory guard is only ever
/// set on those, never on someone else's (`app.slice`, say).
pub(super) fn is_yori_slice(s: &str) -> bool {
    is_slice_name(s) && s.starts_with("yori")
}

/// This machine's RAM in bytes (0 if unknown).
fn ram() -> u64 {
    imp::ram()
}

/// 8 random hex digits, for unit names.
pub(super) fn random_hex() -> String {
    use std::io::Read as _;
    let mut bytes = [0u8; 4];
    if std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes)).is_err() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        bytes = (nanos.subsec_nanos() ^ std::process::id()).to_le_bytes();
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

//! `yori connect --events <file>`: alongside everything it
//! prints and asks, one JSON object a line appended to `<file>` as it goes,
//! for the app's add-a-machine card to follow. The file is made `0600` if
//! it is missing, never truncated, and each line is written whole and
//! flushed. Without `--events` nothing is written and nothing changes.
//!
//! Each object has `"event"`, and the fields of its kind:
//! `reaching`, `looked`, `plan`, `question`, `answer`, `step` (`begin` and
//! `done` around each step), and last exactly one of `done` and `failed`.

use super::remote::probe::Facts;
use super::shown;
use anyhow::{Context as _, Result};
use serde_json::{Value, json};
use std::cell::Cell;
use std::fs::File;
use std::io::Write as _;
use std::path::Path;

/// Where the events go: nowhere without `--events`.
pub struct Events {
    file: Option<File>,
    /// A write failed, and it was said once.
    broken: Cell<bool>,
}

/// What a run that failed took back on the server, in words (`nothing of
/// Yori was left on alice@studio`): the outermost context of its error, so
/// what it prints is as before, and `failed` says it as `undone`.
#[derive(Debug)]
pub struct Undone(pub String);

impl std::fmt::Display for Undone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// How a run that succeeded ended: `done`'s fields.
#[derive(Debug, Clone, PartialEq)]
pub struct Finished {
    /// `installed`, `updated`, `same` or `removed`.
    pub result: &'static str,
    /// The server, as this home names it.
    pub name: String,
    /// Its key's fingerprint, short, as printed (`6cf2…d7c8`).
    pub fingerprint: Option<String>,
    /// The QUIC round trip of the last step, in milliseconds.
    pub rtt_ms: Option<f64>,
    /// The line said when its UDP port wasn't reachable.
    pub warning: Option<String>,
}

/// The steps a `step` event names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Copy,
    Start,
    Restart,
    Trust,
    Record,
    Dial,
}

impl Step {
    /// What a step's `begin` says when it prints no line of its own.
    fn label(self) -> &'static str {
        match self {
            Step::Copy => "copying yori",
            Step::Start => "starting its daemon",
            Step::Restart => "restarting its daemon",
            Step::Trust => "trusting this machine",
            Step::Record => "recording it here",
            Step::Dial => "connecting to it",
        }
    }

    fn word(self) -> &'static str {
        match self {
            Step::Copy => "copy",
            Step::Start => "start",
            Step::Restart => "restart",
            Step::Trust => "trust",
            Step::Record => "record",
            Step::Dial => "dial",
        }
    }
}

impl Events {
    /// No `--events`: nothing is written.
    pub fn none() -> Events {
        Events { file: None, broken: Cell::new(false) }
    }

    /// Append to `path` (made `0600` if missing, never truncated), or
    /// nothing without one.
    pub fn open(path: Option<&Path>) -> Result<Events> {
        use std::os::unix::fs::OpenOptionsExt as _;
        let Some(path) = path else { return Ok(Events::none()) };
        let file = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .open(path)
            .with_context(|| format!("opening {} to write the events to", path.display()))?;
        Ok(Events { file: Some(file), broken: Cell::new(false) })
    }

    /// Whether events are written (`--events` was given).
    pub fn on(&self) -> bool {
        self.file.is_some()
    }

    /// One line: `{"event": event, …fields}`, written whole and flushed. A
    /// write that fails is said once, and the run goes on without them.
    fn write(&self, event: &str, fields: Value) {
        let Some(mut file) = self.file.as_ref() else { return };
        let mut object = serde_json::Map::new();
        object.insert("event".into(), event.into());
        if let Value::Object(fields) = fields {
            object.extend(fields);
        }
        // Keep the published event format independent of JSON insertion order.
        let mut value = Value::Object(object);
        value.sort_all_objects();
        let mut line = value.to_string();
        line.push('\n');
        if let Err(e) = file.write_all(line.as_bytes()).and_then(|()| file.flush())
            && !self.broken.replace(true)
        {
            eprintln!("yori: couldn't write to the events file ({e}); going on without it");
        }
    }

    /// Before ssh is run: where it goes, as its config resolves it.
    pub fn reaching(&self, dest: &str, host: &str, port: u16) {
        self.write("reaching", json!({ "dest": dest, "host": shown(host), "port": port }));
    }

    /// Once it has looked: `summary` is the line it printed after the
    /// destination.
    pub fn looked(&self, summary: &str, f: &Facts) {
        self.write(
            "looked",
            json!({
                "summary": summary,
                "system": shown(&format!("{} {}", f.os, f.arch)),
                // Its daemon's build when it runs, else what its binary says
                // of itself.
                "yori": f.daemon_build().map(shown).or_else(|| f.version.as_deref().map(shown)),
                "running": f.daemon.is_some(),
                "terminals": f.running.len(),
            }),
        );
    }

    /// The plan, before it asks: `kind` is `install`, `update`, `same` or
    /// `uninstall`; `items` its numbered lines, as printed (without their
    /// numbers); `note` the line after them.
    pub fn plan(&self, kind: &str, items: &[String], note: Option<&str>) {
        self.write("plan", json!({ "kind": kind, "items": items, "note": note }));
    }

    /// As it asks: `id` is `go-on` or `linger`.
    pub fn question(&self, id: &str, text: &str) {
        self.write("question", json!({ "id": id, "text": text }));
    }

    /// Once it is answered (with no terminal, a no).
    pub fn answer(&self, id: &str, yes: bool) {
        self.write("answer", json!({ "id": id, "yes": yes }));
    }

    /// A step begins; `text` is the line it printed for that, if any.
    /// A step begins; `text` is the line it printed for that, else the
    /// step's own short label.
    pub fn begin(&self, step: Step, text: Option<&str>) {
        let text = text.unwrap_or(step.label());
        self.write("step", json!({ "step": step.word(), "state": "begin", "text": text }));
    }

    /// A step is done; `text` is the line it printed for that, if any.
    pub fn did(&self, step: Step, text: Option<&str>) {
        self.write("step", json!({ "step": step.word(), "state": "done", "text": text }));
    }

    /// The run ended well.
    pub fn done(&self, f: &Finished) {
        self.write(
            "done",
            json!({
                "result": f.result,
                "name": f.name,
                "fingerprint": f.fingerprint,
                "rtt_ms": f.rtt_ms,
                "warning": f.warning,
            }),
        );
    }

    /// The run ended with `e` (Ctrl-C too): `why` is the error, in words,
    /// and `undone` what it took back.
    pub fn failed(&self, e: &anyhow::Error) {
        let (why, undone) = failure(e);
        self.write("failed", json!({ "why": why, "undone": undone }));
    }
}

/// An error in words, as `yori` prints it, and apart from it what the run
/// took back ([`Undone`], its outermost context), if it said.
fn failure(e: &anyhow::Error) -> (String, Option<String>) {
    let undone = e.downcast_ref::<Undone>().map(|u| u.0.clone());
    let mut chain: Vec<String> = e.chain().map(|c| c.to_string()).collect();
    if undone.is_some() && chain.first() == undone.as_ref() && chain.len() > 1 {
        chain.remove(0);
    }
    (chain.join(": "), undone)
}

#[cfg(test)]
mod golden;

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    pub(in crate::connect) fn scratch() -> std::path::PathBuf {
        let mut template = *b"/tmp/yori-ev-XXXXXX\0";
        // SAFETY: a writable NUL-terminated template that outlives the call.
        let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
        assert!(!made.is_null(), "mkdtemp: {}", std::io::Error::last_os_error());
        std::path::PathBuf::from(std::str::from_utf8(&template[..template.len() - 1]).unwrap())
    }

    fn lines(path: &Path) -> Vec<Value> {
        std::fs::read_to_string(path).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    #[test]
    fn without_a_file_nothing_is_written_and_nothing_fails() {
        let events = Events::open(None).unwrap();
        assert!(!events.on());
        events.reaching("alice@studio", "studio", 22);
        events.failed(&anyhow::anyhow!("no"));
    }

    #[test]
    fn each_event_is_one_json_line_appended_to_a_private_file() {
        let dir = scratch();
        let path = dir.join("events");
        let events = Events::open(Some(&path)).unwrap();
        assert!(events.on());
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600, "made 0600");
        events.reaching("alice@studio", "10.0.0.2", 2222);
        // Flushed as it goes: there before the run ends.
        assert_eq!(
            lines(&path),
            [json!({"event": "reaching", "dest": "alice@studio", "host": "10.0.0.2", "port": 2222})]
        );
        events.question("go-on", "Go on?");
        events.answer("go-on", true);
        events.begin(Step::Copy, Some("copying yori to alice@studio (1.0 MB)"));
        events.did(Step::Copy, None);
        drop(events);
        let said = lines(&path);
        assert_eq!(said.len(), 5);
        assert_eq!(said[1], json!({"event": "question", "id": "go-on", "text": "Go on?"}));
        assert_eq!(said[2], json!({"event": "answer", "id": "go-on", "yes": true}));
        assert_eq!(
            said[3],
            json!({"event": "step", "step": "copy", "state": "begin", "text": "copying yori to alice@studio (1.0 MB)"})
        );
        assert_eq!(said[4], json!({"event": "step", "step": "copy", "state": "done", "text": null}));

        // Never truncated: a second run appends, and a file that was there
        // keeps its mode.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
        let again = Events::open(Some(&path)).unwrap();
        again.done(&Finished {
            result: "installed",
            name: "studio".into(),
            fingerprint: Some("6cf2…d7c8".into()),
            rtt_ms: Some(2.2),
            warning: None,
        });
        let said = lines(&path);
        assert_eq!(said.len(), 6);
        assert_eq!(
            said[5],
            json!({"event": "done", "result": "installed", "name": "studio", "fingerprint": "6cf2…d7c8",
                   "rtt_ms": 2.2, "warning": null})
        );
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o640);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_file_that_cant_be_opened_is_an_error_before_anything_runs() {
        let dir = scratch();
        let e = Events::open(Some(&dir.join("missing").join("events"))).err().expect("refused");
        assert!(format!("{e:#}").contains("to write the events to"), "{e:#}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn what_was_looked_at_says_its_system_its_yori_and_its_terminals() {
        let dir = scratch();
        let path = dir.join("events");
        let events = Events::open(Some(&path)).unwrap();
        let mut f = Facts { os: "Linux".into(), arch: "x86_64".into(), home: "/home/alice".into(), ..Facts::default() };
        events.looked("Linux x86_64, home /home/alice; no yori there yet", &f);
        f.yori = Some("abc".into());
        f.daemon = Some("daemon 0.1.0 (build a) (pid 7)".into());
        f.running = vec!["alice/1".into()];
        events.looked("…", &f);
        let said = lines(&path);
        assert_eq!(
            said[0],
            json!({"event": "looked", "summary": "Linux x86_64, home /home/alice; no yori there yet",
                   "system": "Linux x86_64", "yori": null, "running": false, "terminals": 0})
        );
        assert_eq!(said[1]["yori"], "0.1.0 (build a)");
        assert_eq!(said[1]["running"], true);
        assert_eq!(said[1]["terminals"], 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_failure_says_why_and_apart_from_it_what_was_taken_back() {
        let e = anyhow::anyhow!("starting its daemon on alice@studio failed: no")
            .context(Undone("nothing of Yori was left on alice@studio".into()));
        // What it prints is as before.
        assert_eq!(
            format!("{e:#}"),
            "nothing of Yori was left on alice@studio: starting its daemon on alice@studio failed: no"
        );
        assert_eq!(
            failure(&e),
            (
                "starting its daemon on alice@studio failed: no".into(),
                Some("nothing of Yori was left on alice@studio".into())
            )
        );
        let e = anyhow::anyhow!("stopped (Ctrl-C)").context("nothing was changed on alice@studio");
        assert_eq!(failure(&e), ("nothing was changed on alice@studio: stopped (Ctrl-C)".into(), None));
    }
}

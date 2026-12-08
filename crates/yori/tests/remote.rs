//! `yori exec`, `yori file` and `yori put`,
//! `yori key`, `yori net` and `yori trust`, and `--on` and
//! `yori machines`, against real daemons in scratch homes: what each
//! prints and the exit code it gives. Every daemon listens, once it trusts
//! someone, on 127.0.0.1 only, on a port the OS picks.
//! Every file touched is inside the scratch home (its key and trust store
//! too); the daemon is stopped on drop, and its holders, which have nothing
//! left to run once it has gone, exit by themselves.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};
use support::{eventually_blocking, holds};
use yori_daemon::holder::builds::Shared;

use crate::support;

/// How long a condition may take: a daemon or a process start on a loaded
/// machine is given a minute (testing.md, Sharing the machine).
const WAIT: Duration = Duration::from_secs(60);

/// A scratch home `/tmp/yori-XXXXXX` with a daemon of its own.
struct Machine {
    home: PathBuf,
    builds: PathBuf,
    daemon: Option<Child>,
}

impl Machine {
    fn start() -> Machine {
        let mut template = *b"/tmp/yori-XXXXXX\0";
        // SAFETY: a writable NUL-terminated template that outlives the call.
        let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
        assert!(!made.is_null(), "mkdtemp: {}", std::io::Error::last_os_error());
        let home = PathBuf::from(std::str::from_utf8(&template[..template.len() - 1]).unwrap());
        // The copies a daemon keeps for its holders go on disk, not in /tmp.
        let builds = Path::new(env!("CARGO_TARGET_TMPDIR")).join(home.file_name().unwrap());
        std::fs::create_dir_all(&builds).unwrap();
        std::os::unix::fs::symlink(&builds, home.join("builds")).unwrap();
        // Its build's copy, a link to one made once for this process: the
        // daemon finds it checks out, and listens without copying itself.
        let exe = Path::new(env!("CARGO_BIN_EXE_yori"));
        let shared = Shared::for_this_process(Path::new(env!("CARGO_TARGET_TMPDIR")), exe).unwrap();
        shared.place(&home).unwrap();
        std::fs::create_dir(home.join("tmp")).unwrap();
        // Private, as a put base must be (one others may write to is refused).
        std::fs::set_permissions(home.join("tmp"), std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        // Loopback only, never a real network.
        std::fs::write(home.join("config.toml"), "[network]\nlisten = [\"127.0.0.1\"]\nlan = false\n").unwrap();
        let mut m = Machine { home, builds, daemon: None };
        let mut child = m.cmd().arg("daemon").stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap();
        let (said, listening) = std::sync::mpsc::channel();
        let stderr = child.stderr.take().unwrap();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if line.contains("listening on") {
                    let _ = said.send(());
                }
            }
        });
        m.daemon = Some(child);
        listening.recv_timeout(WAIT).expect("the daemon didn't start listening");
        m
    }

    /// `yori` with only the scratch home in its environment, in the home.
    fn cmd(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_yori"));
        cmd.env_clear()
            .envs([yori_proto::timers::short_env()])
            .env("YORI_HOME", &self.home)
            .env("HOME", &self.home)
            .env("TMPDIR", self.home.join("tmp"))
            .env("PATH", "/usr/bin:/bin")
            .env("SHELL", "/bin/sh")
            .env("USER", "test")
            // A port the OS picks, said in `yori net`.
            .env("YORI_TEST_ANY_PORT", "1")
            .env(yori_daemon::TEST_STARTED_VAR, "1")
            .current_dir(&self.home)
            .stdin(Stdio::null());
        cmd
    }

    fn yori(&self, args: &[&str]) -> Output {
        self.cmd().args(args).output().unwrap()
    }

    /// `yori args…` with `input` on its stdin.
    fn yori_with(&self, args: &[&str], input: &[u8]) -> Output {
        let mut child =
            self.cmd().args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(input).unwrap();
        child.wait_with_output().unwrap()
    }

    /// The pids of this home's holders, by their sockets.
    fn holders(&self) -> Vec<u32> {
        let Ok(entries) = std::fs::read_dir(self.home.join("holders")) else { return Vec::new() };
        entries.filter_map(|e| e.ok()?.file_name().to_str()?.strip_suffix(".sock")?.parse().ok()).collect()
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        let holders = self.holders();
        if let Some(mut d) = self.daemon.take() {
            let _ = d.kill();
            let _ = d.wait();
        }
        // Each `yori holder --home <this home>` left is killed, and its
        // program with it, as `limits.rs`'s machines do (one running a
        // test's `cat` never exits by itself, so none is waited for
        // first). Only this home's: never any other holder.
        let want = format!(" holder --home {} ", self.home.display());
        for pid in self.holders() {
            let args = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
            let args = String::from_utf8_lossy(&args).replace('\0', " ");
            if args.contains(&want) {
                // SAFETY: kill has no memory effects; the pid is this test's holder.
                unsafe { libc::kill(pid as i32, libc::SIGKILL) };
            }
        }
        // SAFETY: kill with signal 0 only asks whether the process exists.
        let gone = || holds(!holders.iter().any(|&p| unsafe { libc::kill(p as i32, 0) } == 0));
        let _ = eventually_blocking(WAIT, gone);
        let _ = std::fs::remove_dir_all(&self.home);
        let _ = std::fs::remove_dir_all(&self.builds);
    }
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

#[test]
fn yori_exec_prints_both_outputs_and_passes_the_exit_code_on() {
    let m = Machine::start();
    let out = m.yori(&["exec", "--", "sh", "-c", "echo out; echo err >&2; exit 3"]);
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    assert_eq!(text(&out.stdout), "out\n");
    assert_eq!(text(&out.stderr), "err\n");
    // In the folder it is run in; with input only when asked.
    std::fs::create_dir(m.home.join("work")).unwrap();
    let out = m.cmd().args(["exec", "--", "pwd"]).current_dir(m.home.join("work")).output().unwrap();
    assert!(text(&out.stdout).trim_end().ends_with("/work"), "{out:?}");
    let out = m.yori_with(&["exec", "--stdin", "--", "cat"], b"piped in\n");
    assert_eq!(text(&out.stdout), "piped in\n", "{out:?}");
    let out = m.yori_with(&["exec", "--", "cat"], b"never read\n");
    assert_eq!(text(&out.stdout), "", "{out:?}");
    // Ended at its timeout: 124, and it says so.
    let out = m.yori(&["exec", "--timeout", "1", "--", "sleep", "30"]);
    assert_eq!(out.status.code(), Some(124), "{out:?}");
    assert!(text(&out.stderr).contains("ran past its timeout"), "{out:?}");
    // For agents: one JSON object.
    let out = m.yori(&["exec", "--json", "--env", "WHO=kai", "--", "sh", "-c", "echo $WHO; exit 2"]);
    assert_eq!(out.status.code(), Some(2));
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["stdout"], "kai\n");
    assert_eq!(json["code"], 2);
    assert_eq!(json["timed_out"], false);
    // A refusal says why and changes nothing.
    let out = m.yori(&["exec", "--timeout", "0", "--", "true"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("at least 1 second"), "{out:?}");
}

#[test]
fn yori_file_writes_reads_edits_and_lists_and_never_overwrites_a_change() {
    let m = Machine::start();
    let out = m.yori_with(&["file", "write", "notes.md"], b"hello world\n");
    assert!(out.status.success(), "{out:?}");
    assert!(text(&out.stdout).starts_with("wrote "), "{out:?}");
    assert_eq!(std::fs::read(m.home.join("notes.md")).unwrap(), b"hello world\n");
    let out = m.yori(&["file", "edit", "notes.md", "--old", "world", "--new", "kai"]);
    assert!(out.status.success(), "{out:?}");
    let out = m.yori(&["file", "read", "notes.md"]);
    assert_eq!(text(&out.stdout), "hello kai\n");
    // An edit whose old text isn't there is refused, and nothing changes.
    let out = m.yori(&["file", "edit", "notes.md", "--old", "kai", "--new", "x", "--old", "absent", "--new", "y"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("isn't in"), "{out:?}");
    assert_eq!(std::fs::read(m.home.join("notes.md")).unwrap(), b"hello kai\n");
    // Only if unchanged: the stamp from a read, stale once someone wrote it.
    let read: serde_json::Value =
        serde_json::from_slice(&m.yori(&["file", "read", "--json", "notes.md"]).stdout).unwrap();
    assert_eq!(read["text"], "hello kai\n");
    let stamp = read["stamp"].as_str().unwrap().to_string();
    std::fs::write(m.home.join("notes.md"), b"someone else's\n").unwrap();
    let out = m.yori_with(&["file", "write", "notes.md", "--if-unchanged", &stamp], b"mine\n");
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("changed since it was read"), "{out:?}");
    assert_eq!(std::fs::read(m.home.join("notes.md")).unwrap(), b"someone else's\n");
    // Listed, hidden files too.
    std::fs::write(m.home.join(".hidden"), b"").unwrap();
    let ls: serde_json::Value = serde_json::from_slice(&m.yori(&["file", "ls", "--json"]).stdout).unwrap();
    let names: Vec<&str> = ls["entries"].as_array().unwrap().iter().map(|e| e["name"].as_str().unwrap()).collect();
    assert!(names.contains(&"notes.md") && names.contains(&".hidden"), "{names:?}");
}

#[test]
fn yori_key_prints_this_machines_name_fingerprint_and_key_and_makes_a_new_one_only_when_told_to() {
    let m = Machine::start();
    let out = m.yori(&["key"]);
    assert!(out.status.success(), "{out:?}");
    let said = text(&out.stdout);
    let lines: Vec<&str> = said.lines().collect();
    assert_eq!(lines.len(), 3, "{said}");
    let fingerprint = lines[1].strip_prefix("fingerprint ").expect("a fingerprint line");
    assert_eq!(fingerprint.len(), 19, "four groups of four: {fingerprint}");
    let key = lines[2].strip_prefix("key         ").expect("a key line");
    assert_eq!(key.len(), 52, "{key}");
    let json: serde_json::Value = serde_json::from_slice(&m.yori(&["key", "--json"]).stdout).unwrap();
    assert_eq!(json["key"], key);
    assert_eq!(json["fingerprint"], fingerprint.replace(' ', ""));
    // A new key: asked first, and anything but y is a no.
    let out = m.yori_with(&["key", "--new"], b"n\n");
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(text(&out.stdout).contains("every machine that trusts this one must pair with it again"), "{out:?}");
    assert!(text(&out.stderr).contains("nothing was changed"), "{out:?}");
    assert_eq!(serde_json::from_slice::<serde_json::Value>(&m.yori(&["key", "--json"]).stdout).unwrap()["key"], key);
    let out = m.yori(&["key", "--new", "--yes", "--json"]);
    assert!(out.status.success(), "{out:?}");
    let new: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_ne!(new["key"], key);
}

#[test]
fn yori_trust_adds_lists_names_and_removes_a_device_saying_what_ends_first() {
    let m = Machine::start();
    let out = m.yori(&["trust", "ls"]);
    assert_eq!(text(&out.stdout), "nobody may connect to this machine over the network\n", "{out:?}");
    // 32 zero bytes: a weak key anyone could sign for, refused.
    let zeros = "a".repeat(52);
    let out = m.yori(&["trust", "add", "--device", &zeros, "--name", "laptop"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(text(&out.stderr).contains("isn't an Ed25519 public key"), "{out:?}");
    let out = m.yori(&["trust", "add", "--device", "not-a-key", "--name", "laptop"]);
    assert!(text(&out.stderr).contains("a device key is 52 letters and digits"), "{out:?}");
    // A real key: another home's.
    let other = Machine::start();
    let key: serde_json::Value = serde_json::from_slice(&other.yori(&["key", "--json"]).stdout).unwrap();
    let key = key["key"].as_str().unwrap();
    let out = m.yori(&["trust", "add", "--device", key, "--name", "studio"]);
    assert!(out.status.success(), "{out:?}");
    assert!(text(&out.stdout).contains("studio ("), "{out:?}");
    let ls: serde_json::Value = serde_json::from_slice(&m.yori(&["trust", "ls", "--json"]).stdout).unwrap();
    let devices = ls["devices"].as_array().unwrap();
    let studio = devices.iter().find(|d| d["key"] == key).expect("trusted");
    assert_eq!((studio["name"].as_str(), studio["added"].as_str()), (Some("studio"), Some("ssh")));
    let fingerprint = studio["fingerprint"].as_str().unwrap().to_string();
    // Named by 8 hex digits of its fingerprint; fewer are refused.
    let out = m.yori(&["trust", "name", &fingerprint[..8], "desk"]);
    assert!(out.status.success(), "{out:?}");
    let out = m.yori(&["trust", "name", &fingerprint[..4], "x"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("at least 8 hex digits"), "{out:?}");
    // Removing says what will end, asks, and only y goes on.
    let out = m.yori_with(&["trust", "rm", "desk"], b"\n");
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(text(&out.stdout).contains("will no longer be trusted here (not connected now)"), "{out:?}");
    assert!(text(&m.yori(&["trust", "ls"]).stdout).contains("desk"));
    let out = m.yori(&["trust", "rm", "desk", "--yes"]);
    assert!(out.status.success(), "{out:?}");
    assert!(text(&out.stdout).contains("is no longer trusted here"), "{out:?}");
    let out = m.yori(&["trust", "rm", "desk", "--yes"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("no device or member is called"), "{out:?}");
    // Written to trust.json, privately.
    use std::os::unix::fs::PermissionsExt as _;
    let mode = std::fs::metadata(m.home.join("trust.json")).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
}

#[test]
fn yori_net_says_why_this_machine_doesnt_listen_and_what_it_couldnt_use() {
    let m = Machine::start();
    let out = m.yori(&["net"]);
    assert!(out.status.success(), "{out:?}");
    assert!(text(&out.stdout).starts_with("not listening: nothing to let in"), "{out:?}");
    let json: serde_json::Value = serde_json::from_slice(&m.yori(&["net", "--json"]).stdout).unwrap();
    assert_eq!(json["listening"], serde_json::json!([]));
    assert_eq!(json["connections"], serde_json::json!([]));
}

#[test]
fn yori_put_to_a_terminal_that_isnt_there_is_refused() {
    let m = Machine::start();
    std::fs::write(m.home.join("shot.png"), b"\x89PNG").unwrap();
    let out = m.yori(&["put", "shot.png", "--to", "nope/1"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("no session called"), "{out:?}");
    let out = m.yori(&["put", "-", "--to", "nope/1"]);
    assert!(text(&out.stderr).contains("--name"), "{out:?}");
}

/// `yori key --json`'s key.
fn key_of(m: &Machine) -> String {
    let json: serde_json::Value = serde_json::from_slice(&m.yori(&["key", "--json"]).stdout).unwrap();
    json["key"].as_str().unwrap().to_string()
}

#[test]
fn another_machine_is_reached_with_on_by_its_key_and_an_unknown_one_is_refused_listing_the_known() {
    let laptop = Machine::start();
    let studio = Machine::start();
    let (laptop_key, studio_key) = (key_of(&laptop), key_of(&studio));
    assert!(studio.yori(&["trust", "add", "--device", &laptop_key, "--name", "laptop"]).status.success());
    let net: serde_json::Value = serde_json::from_slice(&studio.yori(&["net", "--json"]).stdout).unwrap();
    let at = net["listening"][0].as_str().expect("listening once it trusts someone").to_string();
    assert!(at.starts_with("127.0.0.1:"), "{at}");

    // Recorded on the laptop, by its key; adding it over and over is the same.
    let out = laptop.yori(&["machines", "add", "studio", &at, "--key", &studio_key]);
    assert!(text(&out.stdout).starts_with("this home dials studio ("), "{out:?}");
    let out = laptop.yori(&["machines"]);
    assert!(text(&out.stdout).contains("online (direct,"), "{out:?}");

    // Commands go there with --on: exec in studio's home, files from there.
    let out = laptop.yori(&["exec", "--on", "studio", "--", "sh", "-c", "echo far; pwd; exit 4"]);
    assert_eq!(out.status.code(), Some(4), "{out:?}");
    // `pwd` says the folder resolved (the Mac's /tmp is a link to /private/tmp).
    let resolved = std::fs::canonicalize(&studio.home).unwrap();
    assert_eq!(text(&out.stdout), format!("far\n{}\n", resolved.display()));
    let out = laptop.yori_with(&["file", "write", "--on", "studio", "notes.md"], b"from the laptop\n");
    assert!(out.status.success(), "{out:?}");
    assert_eq!(std::fs::read(studio.home.join("notes.md")).unwrap(), b"from the laptop\n");
    let out = laptop.yori(&["file", "read", "notes.md", "--on", "studio"]);
    assert_eq!(text(&out.stdout), "from the laptop\n");
    let out = laptop.yori(&["ls", "--on", "studio"]);
    assert!(text(&out.stdout).starts_with("no sessions"), "{out:?}");
    let out = laptop.yori(&["ls", "--all"]);
    assert!(text(&out.stdout).contains("this machine: no sessions\nstudio: no sessions"), "{out:?}");

    // An unknown machine is refused, listing those there are; nothing falls back.
    let out = laptop.yori(&["ls", "--on", "stu"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stderr).contains("no machine is called \"stu\" (the machines this home dials: studio)"),
        "{out:?}"
    );

    // A machine that doesn't trust this one says so.
    let other = Machine::start();
    other.yori(&["machines", "add", "studio", &at, "--key", &studio_key]);
    let out = other.yori(&["ls", "--on", "studio"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("studio refused this machine: this machine doesn't trust your key"), "{out:?}");
    // `yori machines` says so too, never "online" (its handshake alone
    // succeeds), and the home keeps what studio said: even unchecked, it
    // is listed as not trusting this one.
    let listed = text(&other.yori(&["machines"]).stdout);
    assert!(listed.contains("doesn't trust this machine: it said \"this machine doesn't trust your key"), "{listed}");
    let listed = text(&other.yori(&["machines", "--no-check"]).stdout);
    assert!(listed.contains("doesn't trust this machine") && listed.contains("when it was last reached"), "{listed}");

    // An address that answers with another key is refused, saying so.
    other.yori(&["machines", "add", "wrong", &at, "--key", &laptop_key]);
    let out = other.yori(&["ls", "--on", "wrong"]);
    assert!(text(&out.stderr).contains("isn't the machine you know as wrong"), "{out:?}");

    // This machine's own key is no machine to dial; removed, it is dialed no more.
    let out = laptop.yori(&["machines", "add", "me", &at, "--key", &laptop_key]);
    assert!(text(&out.stderr).contains("this machine's own key"), "{out:?}");
    // Asked first, saying its chats go at once: nobody at
    // a terminal to say yes, nothing changes.
    let out = laptop.yori(&["machines", "rm", "studio"]);
    assert!(!out.status.success(), "{out:?}");
    let asked =
        "This home stops dialing studio, and this home's chats of its sessions are deleted at once. Go on? [y/N]";
    assert!(text(&out.stdout).contains(asked), "{out:?}");
    assert!(text(&out.stderr).contains("nothing was changed"), "{out:?}");
    assert!(laptop.yori(&["machines", "rm", "studio", "--yes"]).status.success());
    assert!(text(&laptop.yori(&["ls", "--on", "studio"]).stderr).contains("dials no machines yet"));
}

#[test]
fn a_yes_piped_in_ahead_of_time_never_pairs() {
    // `printf 'y\n' | yori pair` on both sides: nobody is there to compare
    // the codes, so neither side says yes, and nothing is paired.
    let (studio, laptop) = (Machine::start(), Machine::start());
    let mut window = studio
        .cmd()
        .args(["pair"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    window.stdin.take().unwrap().write_all(b"y\ny\ny\n").unwrap();
    let at = eventually_blocking(WAIT, || {
        let net: serde_json::Value = serde_json::from_slice(&studio.yori(&["net", "--json"]).stdout).unwrap();
        net["listening"][0].as_str().map(str::to_string).ok_or(net)
    })
    .unwrap_or_else(|net| panic!("studio never listened with its window open: {net}"));
    let out = laptop.yori_with(&["pair", &at], b"y\n");
    let said = text(&out.stdout) + &text(&out.stderr);
    assert!(!out.status.success(), "{said}");
    assert!(said.contains("stdin isn't a terminal"), "{said}");
    assert!(said.contains("nothing was paired"), "{said}");
    // Studio's window says so too: read until it has, then closed.
    let out = window.stdout.take().unwrap();
    let (lines, read) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            let _ = lines.send(line);
        }
    });
    let mut shown = String::new();
    let deadline = Instant::now() + WAIT;
    while !shown.contains("nothing was paired") && Instant::now() < deadline {
        if let Ok(line) = read.recv_timeout(Duration::from_millis(100)) {
            shown.push_str(&line);
            shown.push('\n');
        }
    }
    let _ = window.kill();
    let _ = window.wait();
    assert!(shown.contains("stdin isn't a terminal") && !shown.contains("owner of this machine now"), "{shown}");
    assert!(text(&studio.yori(&["trust", "ls"]).stdout).contains("nobody may connect"));
    assert!(text(&laptop.yori(&["machines"]).stdout).contains("dials no machines yet"));
}

#[test]
fn yori_machines_ssh_sets_shows_and_clears_an_address_and_a_bad_one_changes_nothing() {
    let laptop = Machine::start();
    let studio = Machine::start();
    // An address nothing answers at, held while the test runs (never a
    // fixed port, which something else could be listening on).
    let nobody = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let at = nobody.local_addr().unwrap().to_string();
    let out = laptop.yori(&["machines", "add", "studio", &at, "--key", &key_of(&studio)]);
    assert!(out.status.success(), "{out:?}");
    let list = || -> serde_json::Value {
        let out = laptop.yori(&["machines", "--json", "--no-check"]);
        serde_json::from_slice(&out.stdout).unwrap()
    };
    assert_eq!(list()[0]["ssh"], serde_json::Value::Null, "none until one is set");
    let out = laptop.yori(&["machines", "--no-check"]);
    assert!(text(&out.stdout).contains("\tno ssh address\t"), "{out:?}");

    let out = laptop.yori(&["machines", "ssh", "studio", "alice@studio", "--port", "2222"]);
    assert_eq!(
        text(&out.stdout),
        "this home opens studio in an editor over ssh as alice@studio, port 2222 from now on\n"
    );
    assert_eq!(list()[0]["ssh"], serde_json::json!({"address": "alice@studio", "port": 2222}));
    let out = laptop.yori(&["machines", "--no-check"]);
    assert!(text(&out.stdout).contains("\tssh alice@studio, port 2222\t"), "{out:?}");
    let out = laptop.yori(&["machines", "ssh", "studio", "ci-box"]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(list()[0]["ssh"], serde_json::json!({"address": "ci-box", "port": null}));

    // Refused saying why, nothing changed: what ssh would read as an
    // option, a space, port 0, a machine not dialed, and both or neither.
    for (args, why) in [
        (&["machines", "ssh", "studio", "--", "-oProxyCommand=sh"][..], "can't start with a dash"),
        (&["machines", "ssh", "studio", "alice@studio box"][..], "no spaces"),
        (&["machines", "ssh", "studio", "alice@studio", "--port", "0"][..], "1 to 65535"),
        (&["machines", "ssh", "kai", "alice@kai"][..], "no machine is called \"kai\""),
        (&["machines", "ssh", "studio", "alice@studio", "--clear"][..], "cannot be used with"),
        (&["machines", "ssh", "studio"][..], "required"),
    ] {
        let out = laptop.yori(args);
        assert!(!out.status.success(), "{args:?}: {out:?}");
        assert!(text(&out.stderr).contains(why), "{args:?}: {}", text(&out.stderr));
        assert_eq!(list()[0]["ssh"], serde_json::json!({"address": "ci-box", "port": null}), "{args:?}");
    }

    let out = laptop.yori(&["machines", "ssh", "studio", "--clear"]);
    assert_eq!(text(&out.stdout), "studio has no SSH address here now\n");
    assert_eq!(list()[0]["ssh"], serde_json::Value::Null);
}

/// A session called after `folder` on `m`, running `cat`, started over its
/// own socket and left running (its holder keeps it).
fn start_cat_in(m: &Machine, folder: &str) {
    let dir = m.home.join(folder);
    std::fs::create_dir_all(&dir).unwrap();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        use yori_proto::{ClientMsg, Greeting, Hello, PROTOCOL_VERSION, ServerMsg};
        let stream = tokio::net::UnixStream::connect(m.home.join("daemon.sock")).await.unwrap();
        let (r, w) = tokio::io::split(stream);
        let (mut rd, mut wr) = (yori_proto::reader(r), yori_proto::writer(w));
        yori_proto::send_hello(&mut wr, &Hello { version: PROTOCOL_VERSION, name: "bob".into() }).await.unwrap();
        let greeting = yori_proto::recv_greeting(&mut rd).await.unwrap();
        assert!(matches!(greeting, Some(Greeting::Welcome(_))), "{greeting:?}");
        let create = ClientMsg::Create {
            id: 1,
            name: None,
            command: Some(vec!["/bin/cat".into()]),
            cwd: Some(dir.display().to_string()),
            cols: 80,
            rows: 24,
            keep: Some(false),
            conversation: None,
        };
        yori_proto::send_on(&mut wr, 0, &create).await.unwrap();
        loop {
            let got: Option<(u16, ServerMsg)> = yori_proto::recv_on(&mut rd).await.unwrap();
            match got {
                Some((_, ServerMsg::Created { .. })) => break,
                Some((_, ServerMsg::Error { message, .. })) => panic!("{message}"),
                Some(_) => {}
                None => panic!("the daemon hung up"),
            }
        }
    });
}

/// A `yori` running with its stdin and stdout piped: what it printed so
/// far, read on a thread of its own (questions end without a newline).
struct Running {
    child: Child,
    printed: std::sync::Arc<std::sync::Mutex<String>>,
}

impl Running {
    fn start(m: &Machine, args: &[&str]) -> Running {
        let mut child =
            m.cmd().args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let printed = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        for out in [
            Box::new(child.stdout.take().unwrap()) as Box<dyn std::io::Read + Send>,
            Box::new(child.stderr.take().unwrap()),
        ] {
            let printed = printed.clone();
            std::thread::spawn(move || {
                let mut out = out;
                let mut buf = [0u8; 4096];
                while let Ok(n) = out.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    printed.lock().unwrap().push_str(&String::from_utf8_lossy(&buf[..n]));
                }
            });
        }
        Running { child, printed }
    }

    /// Wait until it has printed `text`; all it printed.
    fn until(&self, text: &str) -> String {
        eventually_blocking(WAIT, || {
            let printed = self.printed.lock().unwrap().clone();
            if printed.contains(text) { Ok(printed) } else { Err(printed) }
        })
        .unwrap_or_else(|printed| panic!("never printed {text:?}; printed:\n{printed}"))
    }

    fn answer(&mut self, line: &str) {
        let stdin = self.child.stdin.as_mut().unwrap();
        stdin.write_all(line.as_bytes()).unwrap();
        stdin.flush().unwrap();
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The six digits after `says` in `printed`.
fn digits_after(printed: &str, says: &str) -> String {
    let at = printed.rfind(says).unwrap() + says.len();
    printed[at..]
        .chars()
        .take_while(|c| c.is_ascii_digit() || matches!(c, ' ' | '·'))
        .filter(char::is_ascii_digit)
        .collect()
}

#[test]
fn yori_invite_on_another_machine_confirms_the_join_here_and_trust_role_changes_it_there() {
    // The laptop owns studio; Alice at the laptop invites to studio's
    // session with `--on`, the join is asked and confirmed at her laptop,
    // and she changes the member's role there.
    let laptop = Machine::start();
    let studio = Machine::start();
    let kai_box = Machine::start();
    assert!(studio.yori(&["trust", "add", "--device", &key_of(&laptop), "--name", "laptop"]).status.success());
    let net: serde_json::Value = serde_json::from_slice(&studio.yori(&["net", "--json"]).stdout).unwrap();
    let at = net["listening"][0].as_str().expect("listening once it trusts someone").to_string();
    assert!(laptop.yori(&["machines", "add", "studio", &at, "--key", &key_of(&studio)]).status.success());
    start_cat_in(&studio, "pair");

    // A session that isn't there is studio's to refuse.
    let out = laptop.yori(&["invite", "nosuch", "--on", "studio"]);
    assert!(text(&out.stderr).contains("no session called \"nosuch\""), "{out:?}");

    let mut inviting = Running::start(&laptop, &["invite", "pair", "--role", "editor", "--on", "studio"]);
    let printed = inviting.until("They run: ");
    assert!(printed.contains("key code for pair on studio, as an editor, for 10 minutes, one join:"), "{printed}");
    let line = printed.lines().find_map(|l| l.strip_prefix("They run: ")).unwrap().to_string();
    let words: Vec<&str> = line.split_whitespace().collect();
    assert_eq!((words[0], words[1], words[3], words[4]), ("yori", "join", "--at", at.as_str()), "{line}");
    assert!(printed.contains("(or another address of studio they can reach)"), "{printed}");
    let code = words[2].to_string();
    // Made on studio, waited on from the laptop.
    let listed: serde_json::Value =
        serde_json::from_slice(&laptop.yori(&["invite", "ls", "--json", "--on", "studio"]).stdout).unwrap();
    assert_eq!((listed[0]["role"].as_str(), listed[0]["waiting"].as_bool()), (Some("editor"), Some(true)), "{listed}");
    assert_eq!(
        text(&laptop.yori(&["invite", "ls"]).stdout),
        "no live invites; make one with `yori invite <session>`\n"
    );

    // Kai joins at kai-box: both compare the digits, and say yes.
    let mut joining = Running::start(&kai_box, &["join", &code, "--at", &at, "--name", "kai"]);
    let theirs = digits_after(&joining.until("does the screen of whoever invited you show "), "you show ");
    joining.answer("y\n");
    let asked = inviting.until("does their screen show ");
    assert!(asked.contains("wants to join pair as an editor"), "{asked}");
    assert_eq!(digits_after(&asked, "does their screen show "), theirs);
    inviting.answer("y\n");
    inviting.until("joined pair as an editor");
    joining.until("as an editor: `yori ls --on");

    // His role changed from the laptop, on studio.
    let out = laptop.yori(&["trust", "role", "kai", "--session", "pair", "viewer", "--on", "studio"]);
    assert_eq!(text(&out.stdout), "kai is a viewer (they watch) in pair on studio now\n", "{out:?}");
    let trust: serde_json::Value = serde_json::from_slice(&studio.yori(&["trust", "ls", "--json"]).stdout).unwrap();
    assert_eq!(trust["members"][0]["sessions"][0]["role"], "viewer", "{trust}");
    let trust: serde_json::Value =
        serde_json::from_slice(&laptop.yori(&["trust", "ls", "--json", "--on", "studio"]).stdout).unwrap();
    assert_eq!(trust["members"][0]["name"], "kai", "{trust}");
    for (args, why) in [
        (vec!["trust", "role", "kai", "--session", "nosuch", "editor", "--on", "studio"], "no session called"),
        (vec!["trust", "role", "nobody", "--session", "pair", "editor", "--on", "studio"], "no device or member"),
        (vec!["trust", "role", "kai", "--session", "pair", "owner", "--on", "studio"], "invalid value 'owner'"),
    ] {
        let out = laptop.yori(&args);
        assert!(!out.status.success() && text(&out.stderr).contains(why), "{args:?}: {out:?}");
    }

    // Another invite, taken away from the laptop with `invite rm --on`.
    let second = Running::start(&laptop, &["invite", "pair", "--on", "studio"]);
    second.until("They run: ");
    let listed: serde_json::Value =
        serde_json::from_slice(&laptop.yori(&["invite", "ls", "--json", "--on", "studio"]).stdout).unwrap();
    let id = listed[0]["id"].as_str().unwrap().to_string();
    let out = laptop.yori(&["invite", "rm", &id, "--on", "studio"]);
    assert!(text(&out.stdout).contains("was taken away"), "{out:?}");
    second.until("lets nobody in any more");
}

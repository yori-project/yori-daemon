//! Exec, files and put: an owner runs a command,
//! reads and edits a file, and puts a file next to a terminal on a machine
//! without a terminal of their own: on that machine through the protocol,
//! as the CLI uses it, and from another machine over QUIC, as a device the
//! machine trusts, where a member who joined with a key
//! code is refused what takes an owner (or the driver).

use crate::prelude::*;

/// S-026: exec on a machine, and from another machine.
#[scenario(id = "S-026", tags = ["fast", "exec", "protocol"])]
async fn exec_on_a_machine(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").await?;
    let alice = w.person("alice").owner_on(&studio).await?;
    // Her app checks the daemon can run commands before it asks.
    alice.is_told_the_daemon_can("exec")?;

    // Its input reaches it, and its two outputs and its exit code come
    // back, through the user's login shell (whose PATH finds `printf`).
    let script = "read x; printf 'out-%s\\n' \"$x\"; echo err-$((1+2)) >&2; exit 3";
    let run = alice.starts_running_with(&studio, &["sh", "-c", script], None, Some("42\n")).await?;
    alice.sees_it_exit_with(&run, 3).await?;
    alice.was_shown(&run, "out-42\n").await?;
    alice.was_shown_on_stderr(&run, "err-3\n").await?;

    // More output than an exec's bound flows under the channel's credit up
    // to the bound, and the rest is cut; the command still ends normally.
    let big = alice.runs(&studio, &["sh", "-c", "head -c 1500000 /dev/zero; echo done >&2"]).await?;
    alice.sees_its_output_cut(&big).await?;
    alice.was_shown_on_stderr(&big, "done").await?;
    alice.sees_it_exit_with(&big, 0).await?;

    // One that runs past its timeout is ended, with what it started.
    let slow =
        alice.starts_running_with(&studio, &["sh", "-c", "echo $$; sleep 300 & sleep 300"], Some(1), None).await?;
    alice.was_shown(&slow, "\n").await?;
    let pid = alice.pid_of(&slow)?;
    // Its second, then a check's time to see it ended.
    alice.sees_it_time_out(&slow).within(Duration::from_secs(1) + CHECK_TIMEOUT).await?;
    studio.processes_of_run(&slow, pid).are_all_gone()?;

    // From another machine: Carol, at a laptop studio
    // trusts as a device, runs a command there over QUIC, with its input
    // and its exit code passed back, in studio's home (her folder on the
    // laptop means nothing there).
    let laptop = w.machine("laptop").await?;
    alice.trusts_the_machine(&laptop).await?;
    let carol = w.person("carol").on(&laptop).connects_to(&studio).await?;
    let script = "read x; printf 'far-%s\\n' \"$x\"; exit 5";
    let far = carol.starts_running_with(&studio, &["sh", "-c", script], None, Some("7\n")).await?;
    carol.sees_it_exit_with(&far, 5).await?;
    carol.was_shown(&far, "far-7\n").await?;

    // Kai, a member by key code (an editor of one session there), is
    // refused: running commands takes an owner of the machine.
    let pair = alice.start(&studio, "pair", Program::Shell).await?;
    let invite = alice.invites(&pair, Role::Editor).await?;
    let desk = w.machine("desk").in_process().await?;
    let kai = w.person("kai").on(&desk).joins_with(&invite, &pair).await?;
    kai.tries_to_run(&studio, &["sh", "-c", "echo not-for-kai"]).await?;
    kai.is_refused("only an owner of this machine can run commands").await?;

    // One still running when her app goes away ends with it.
    let left = alice.starts_running(&studio, &["sh", "-c", "echo $$; sleep 300 & exec sleep 300"]).await?;
    alice.was_shown(&left, "\n").await?;
    let pid = alice.pid_of(&left)?;
    alice.hangs_up().await?;
    studio.processes_of_run(&left, pid).end_soon().await?;
    Ok(())
}

/// S-027: file edit on a machine, and from another machine.
#[scenario(id = "S-027", tags = ["fast", "files", "protocol"])]
async fn file_edit_on_a_machine(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").await?;
    let alice = w.person("alice").owner_on(&studio).await?;
    let bob = w.person("bob").owner_on(&studio).await?;
    alice.is_told_the_daemon_can("files")?;

    // A file written (relative to the user's home), read and edited.
    alice.writes_file(&studio, "notes.md", b"hello world\n").await?;
    alice.sees_file(&studio, "notes.md", b"hello world\n").await?;
    alice.edits_file(&studio, "notes.md", &[("world", "kai"), ("kai", "kai and vera")]).await?;
    alice.sees_file(&studio, "notes.md", b"hello kai and vera\n").await?;

    // All or none: one edit whose old text isn't there refuses them all.
    alice.tries_to_edit_file(&studio, "notes.md", &[("hello", "bye"), ("absent", "x")]).await?;
    alice.is_refused("isn't in").await?;
    alice.sees_file(&studio, "notes.md", b"hello kai and vera\n").await?;

    // A write only if unchanged since she read it never overwrites Bob's
    // change made meanwhile.
    let seen = alice.reads_file(&studio, "notes.md").await?;
    bob.writes_file(&studio, "notes.md", b"bob was here\n").await?;
    alice.tries_to_write_file(&studio, "notes.md", b"alice's\n", seen.stamp()).await?;
    alice.is_refused("changed since it was read").await?;
    alice.sees_file(&studio, "notes.md", b"bob was here\n").await?;

    // A file bigger than a channel's credit goes both ways under it.
    let big: Vec<u8> = (0..3 << 20).map(|i: u32| (i % 251) as u8).collect();
    alice.writes_file(&studio, "big.bin", &big).await?;
    alice.sees_file(&studio, "big.bin", &big).await?;

    // The folder lists its files, hidden ones too.
    alice.writes_file(&studio, ".hidden", b"").await?;
    alice.sees_listed(&studio, ".", &["notes.md", "big.bin", ".hidden"]).await?;

    // From another machine: Carol, at a laptop studio
    // trusts, writes, edits and reads a file there over QUIC (a relative
    // path is from studio's home), and Alice, at studio, sees her edit.
    let laptop = w.machine("laptop").await?;
    alice.trusts_the_machine(&laptop).await?;
    let carol = w.person("carol").on(&laptop).connects_to(&studio).await?;
    carol.writes_file(&studio, "far.md", b"from afar\n").await?;
    carol.edits_file(&studio, "far.md", &[("afar", "the laptop")]).await?;
    carol.sees_file(&studio, "far.md", b"from the laptop\n").await?;
    alice.sees_file(&studio, "far.md", b"from the laptop\n").await?;

    // Kai, a member by key code (an editor of one session there), is
    // refused: files take an owner of the machine, and the file stays as it
    // was.
    let pair = alice.start(&studio, "pair", Program::Shell).await?;
    let invite = alice.invites(&pair, Role::Editor).await?;
    let desk = w.machine("desk").in_process().await?;
    let kai = w.person("kai").on(&desk).joins_with(&invite, &pair).await?;
    kai.tries_to_edit_file(&studio, "far.md", &[("laptop", "kai")]).await?;
    kai.is_refused("only an owner of this machine can edit files").await?;
    alice.sees_file(&studio, "far.md", b"from the laptop\n").await?;
    Ok(())
}

/// S-028: put on a machine, and from another machine.
#[scenario(id = "S-028", tags = ["fast", "files", "protocol"])]
async fn put_on_a_machine(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").in_process().await?;
    let alice = w.person("alice").owner_on(&studio).await?;
    let kai = w.person("kai").joins(&studio, Role::Editor).await?;
    let vera = w.person("vera").joins(&studio, Role::Viewer).await?;
    alice.is_told_the_daemon_can("put")?;

    let t = alice.start(&studio, "pair", Program::Shell).await?;
    alice.attach(&t).await?;
    alice.drives(&t).await?;

    // She puts a file: it lands in a private folder for the terminal, and
    // the program there reads it at the path she is given.
    let notes = alice.puts(&t, "notes.txt", b"pasted-42\n").await?;
    studio.has_private_file(&notes)?;
    alice.types(&t, &format!("cat {notes}\r")).await?;
    alice.sees(&t, "pasted-42").await?;
    // The same name again keeps the first; the second takes the next name.
    let again = alice.puts(&t, "notes.txt", b"second\n").await?;
    alice.types(&t, &format!("cat {again} {notes}\r")).await?;
    alice.sees(&t, "second\npasted-42").await?;

    // Kai, an editor, may put a file only while he drives the terminal.
    kai.attach(&t).await?;
    kai.tries_to_put(&t, "kai.txt", b"x").await?;
    kai.is_refused("only an owner or the driver").await?;
    alice.hands_over(&t, &kai).await?;
    kai.drives(&t).await?;
    let kais = kai.puts(&t, "kai.txt", b"from-kai\n").await?;
    kai.types(&t, &format!("cat {kais}\r")).await?;
    alice.sees(&t, "from-kai").await?;

    // Vera, a viewer, never may.
    vera.attach(&t).await?;
    vera.tries_to_put(&t, "vera.txt", b"x").await?;
    vera.is_refused("only an owner or the driver").await?;

    // Once it has ended it stays listed and takes no more
    // files; its folder goes when it is removed.
    alice.ends(&t).await?;
    alice.sees_ended(&t).await?;
    alice.tries_to_put(&t, "late.txt", b"x").await?;
    alice.is_refused("has ended").await?;
    studio.has_private_file(&notes)?;
    alice.removes(&t).await?;
    studio.has_no_file_at(&notes).await?;
    studio.has_no_file_at(&kais).await?;

    // From another machine: Carol, at a laptop a server
    // trusts, puts a file next to a terminal there over QUIC, and the shell
    // there reads it. (A process machine: its key is in its home.)
    let server = w.machine("server").await?;
    let laptop = w.machine("laptop").await?;
    let sam = w.person("sam").owner_on(&server).await?;
    sam.trusts_the_machine(&laptop).await?;
    let carol = w.person("carol").on(&laptop).connects_to(&server).await?;
    let far = carol.start(&server, "far", Program::Shell).await?;
    carol.attach(&far).await?;
    carol.drives(&far).await?;
    let pasted = carol.puts(&far, "far.txt", b"from-the-laptop\n").await?;
    server.has_private_file(&pasted)?;
    carol.types(&far, &format!("cat {pasted}\r")).await?;
    carol.sees(&far, "from-the-laptop").await?;
    // Ken, a member there by key code (an editor), invited by Carol from
    // her laptop, is refused a put while he doesn't drive.
    let invite = carol.invites(&far, Role::Editor).await?;
    let desk = w.machine("desk").in_process().await?;
    let ken = w.person("ken").on(&desk).joins_with(&invite, &far).await?;
    ken.attach(&far).await?;
    ken.tries_to_put(&far, "ken.txt", b"x").await?;
    ken.is_refused("only an owner or the driver").await?;
    carol.ends(&far).await?;
    carol.sees_ended(&far).await?;
    Ok(())
}

//! Files and folders created, renamed, uploaded and deleted through the
//! client crate (M5w: S-231, S-232), on the owner's own machine and on one
//! across the network, by its owners alone.

use super::forwards::paired_on_the_lan;
use crate::prelude::*;
use std::path::{Path, PathBuf};
use yori_client::{Client, Error};

/// S-231: an owner creates a file and a folder, renames and moves both and
/// uploads a new file, on their own machine and on one they paired with;
/// whatever would land on something already there is refused with its path as
/// a value and replaces nothing.
#[scenario(id = "S-231", tags = ["network", "protocol"])]
async fn an_owner_creates_renames_and_uploads_files_here_and_on_another_machine_replacing_none(
    w: &mut World,
) -> Result<()> {
    let (studio, laptop, _bob, _alice) = paired_on_the_lan(w).await?;
    let here = Client::connect(studio.home()).await?;
    changes_replacing_nothing(&Project::new(&here, &studio, "here")?).await?;
    let across = Client::connect_to(laptop.home(), "studio").await?;
    changes_replacing_nothing(&Project::new(&across, &studio, "across")?).await
}

/// S-232: an owner deletes a file, a symlink (what it leads to is untouched),
/// an empty folder, and a full one only when asked to with everything in it;
/// `/` and the home are refused; an editor of a session there is refused
/// every file operation, changing nothing.
#[scenario(id = "S-232", tags = ["network", "protocol"])]
async fn an_owner_deletes_files_and_folders_never_a_home_and_a_member_changes_none(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").await?;
    let bob = w.person("bob").owner_on(&studio).await?;
    let pair = bob.start(&studio, "pair", Program::Shell).await?;
    bob.attach(&pair).await?;
    let owner = Client::connect(studio.home()).await?;
    let project = Project::new(&owner, &studio, "project")?;
    project.is_filled()?;
    a_member_changes_nothing(w, &bob, &pair, &project).await?;
    deletes_entries(&project).await?;
    deletes_a_full_folder_only_when_asked_to(&project).await?;
    deletes_no_home(&owner, &studio).await?;
    bob.types(&pair, "echo still-$((40+2))\r").await?;
    bob.sees(&pair, "still-42").await
}

/// A folder in the home of a machine, which `owner` is a client of.
struct Project<'a> {
    owner: &'a Client,
    /// Its name there: what is asked for is relative to the home.
    name: &'a str,
    /// Where it is, as the answers say it.
    folder: PathBuf,
}

impl<'a> Project<'a> {
    fn new(owner: &'a Client, machine: &Machine, name: &'a str) -> Result<Project<'a>> {
        Ok(Project { owner, name, folder: machine.home().canonicalize()?.join(name) })
    }

    fn asked(&self, entry: &str) -> String {
        format!("{}/{entry}", self.name)
    }

    fn at(&self, entry: &str) -> PathBuf {
        self.folder.join(entry)
    }

    /// Give it a file, an empty folder, a full one and a symlink to that.
    fn is_filled(&self) -> Result<()> {
        std::fs::create_dir_all(self.at("full/deeper"))?;
        std::fs::create_dir(self.at("empty"))?;
        std::fs::write(self.at("file"), "")?;
        std::fs::write(self.at("full/kept"), "kept")?;
        std::os::unix::fs::symlink(self.at("full"), self.at("link"))?;
        Ok(())
    }

    /// What is in it, by name.
    fn entries(&self) -> Result<Vec<String>> {
        let entries: std::io::Result<Vec<_>> = std::fs::read_dir(&self.folder)?.collect();
        let mut names: Vec<_> = entries?.iter().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        Ok(names)
    }

    fn has(&self, entries: &[&str]) -> Result<()> {
        let found = self.entries()?;
        anyhow::ensure!(found == entries, "{found:?}, not {entries:?}, in {}", self.folder.display());
        Ok(())
    }

    /// `entry`, a file in it, holds exactly `text`.
    fn holds(&self, entry: &str, text: &str) -> Result<()> {
        let held = std::fs::read_to_string(self.at(entry))?;
        anyhow::ensure!(held == text, "{entry} holds {held:?}, not {text:?}");
        Ok(())
    }

    /// `done` answered that `entry` is where it was put, and it is there.
    fn put_at(&self, done: Result<PathBuf, Error>, entry: &str) -> Result<()> {
        let told = done?;
        anyhow::ensure!(told == self.at(entry), "told {}, not {entry}", told.display());
        anyhow::ensure!(told.exists(), "nothing is at {}", told.display());
        Ok(())
    }

    /// `done` was refused since something is at `entry` already.
    fn already_has<T: std::fmt::Debug>(&self, done: Result<T, Error>, entry: &str) -> Result<()> {
        let refused = matches!(&done, Err(Error::AlreadyExists(at)) if *at == self.at(entry));
        anyhow::ensure!(refused, "not told something is at {entry}: {done:?}");
        Ok(())
    }
}

async fn changes_replacing_nothing(project: &Project<'_>) -> Result<()> {
    creates(project).await?;
    uploads(project).await?;
    renames(project).await
}

async fn creates(project: &Project<'_>) -> Result<()> {
    let owner = project.owner;
    project.put_at(owner.create_folder(project.asked("docs/drafts"), true).await, "docs/drafts")?;
    project.already_has(owner.create_folder(project.asked("docs"), false).await, "docs")?;
    project.put_at(owner.create_file(project.asked("notes.md")).await.map(|file| file.path), "notes.md")?;
    project.holds("notes.md", "")?;
    project.already_has(owner.create_file(project.asked("notes.md")).await, "notes.md")
}

async fn uploads(project: &Project<'_>) -> Result<()> {
    let upload = |text: &'static str| project.owner.write_file_create_new(project.asked("shot.png"), text);
    project.put_at(upload("a picture").await.map(|file| file.path), "shot.png")?;
    project.already_has(upload("another").await, "shot.png")?;
    project.holds("shot.png", "a picture")
}

async fn renames(project: &Project<'_>) -> Result<()> {
    let rename = |from: &str, to: &str| project.owner.rename_path(project.asked(from), project.asked(to));
    project.already_has(rename("notes.md", "shot.png").await, "shot.png")?;
    project.holds("shot.png", "a picture")?;
    project.put_at(rename("notes.md", "docs/readme.md").await, "docs/readme.md")?;
    project.put_at(rename("docs", "papers").await, "papers")?;
    project.holds("papers/readme.md", "")?;
    project.has(&["papers", "shot.png"])
}

/// Kai, let into `pair` as an editor from a machine of their own, is
/// refused every file operation as an owner's alone.
async fn a_member_changes_nothing(w: &mut World, bob: &Person, pair: &Terminal, project: &Project<'_>) -> Result<()> {
    let desk = w.machine("desk").await?;
    let invite = bob.invites(pair, Role::Editor).await?;
    let _kai = w.person("kai").cli().on(&desk).joins_with(&invite, pair).await?;
    let member = Client::connect_to(desk.home(), "studio").await?;
    let before = project.entries()?;
    for (what, error) in refused_a_member(&member, project).await {
        let refused = matches!(&error, Some(Error::Refused(why)) if why.contains("only an owner"));
        anyhow::ensure!(refused, "{what}: not refused as an owner's: {error:?}");
    }
    anyhow::ensure!(project.entries()? == before, "a member changed a file");
    project.holds("full/kept", "kept")
}

/// What `member` is told for each file operation, tried in `project`.
async fn refused_a_member(member: &Client, project: &Project<'_>) -> [(&'static str, Option<Error>); 7] {
    let at = |entry: &str| project.asked(entry);
    [
        ("creating a file", member.create_file(at("new")).await.err()),
        ("creating a folder", member.create_folder(at("new"), true).await.err()),
        ("renaming", member.rename_path(at("file"), at("new")).await.err()),
        ("deleting", member.delete_path(at("file"), false).await.err()),
        ("deleting a folder", member.delete_path(at("full"), true).await.err()),
        ("uploading", member.write_file_create_new(at("new"), "x").await.err()),
        ("reading", member.read_file_full(at("full/kept")).await.err()),
    ]
}

async fn deletes_entries(project: &Project<'_>) -> Result<()> {
    project.owner.delete_path(project.asked("file"), false).await?;
    // With everything in it or not, a symlink to a folder is a symlink.
    project.owner.delete_path(project.asked("link"), true).await?;
    project.holds("full/kept", "kept")?;
    project.owner.delete_path(project.asked("empty"), false).await?;
    project.has(&["full"])
}

async fn deletes_a_full_folder_only_when_asked_to(project: &Project<'_>) -> Result<()> {
    let full = project.owner.delete_path(project.asked("full"), false).await;
    let not_empty = matches!(&full, Err(Error::NotEmpty(at)) if *at == project.at("full"));
    anyhow::ensure!(not_empty, "not told it isn't empty: {full:?}");
    project.holds("full/kept", "kept")?;
    project.owner.delete_path(project.asked("full"), true).await?;
    project.has(&[])
}

async fn deletes_no_home(owner: &Client, machine: &Machine) -> Result<()> {
    // `/` never with everything in it: were it not refused, it is real.
    for (path, recursive) in [(Path::new("/"), false), (machine.home(), true)] {
        let refused = owner.delete_path(path, recursive).await;
        anyhow::ensure!(matches!(refused, Err(Error::Refused(_))), "{} not refused: {refused:?}", path.display());
    }
    anyhow::ensure!(machine.home().join("project").exists(), "the home was touched");
    Ok(())
}

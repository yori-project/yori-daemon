//! A disk for the relay's tests: it records each
//! file operation and its sync, can fail any of them, can say a file
//! can't be read now, and gives every state a power loss could leave of
//! what it recorded (each operation up to the sync that covers it kept;
//! any after it lost or kept), each as a disk of its own to start a relay
//! on.
//!
//! What a sync covers: a file's sync, the last write of that file; a
//! folder's sync, every rename, removal, new folder and new file in it (a
//! rename both in the folder it left and the one it entered). A write is
//! lasting once both its data and, for a file it made, its name are. A
//! write that isn't and is lost leaves its file there, empty, when its
//! name lasted, as a file system that kept the name and not the data does;
//! else no file at all.

use crate::chat_relay::disk::{Disk, Entry, Read};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// One file operation, as recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    Write(PathBuf, Vec<u8>),
    SyncFile(PathBuf),
    Rename(PathBuf, PathBuf),
    Link(PathBuf, PathBuf),
    SyncDir(PathBuf),
    MakeDir(PathBuf),
    Remove(PathBuf),
}

impl Op {
    /// What kind of operation it is, in words.
    fn kind(&self) -> &'static str {
        match self {
            Op::Write(..) => "a write",
            Op::SyncFile(_) => "a file's sync",
            Op::Rename(..) => "a rename",
            Op::Link(..) => "a link",
            Op::SyncDir(_) => "a folder's sync",
            Op::MakeDir(_) => "a new folder",
            Op::Remove(_) => "a removal",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Node {
    File(Vec<u8>),
    Dir,
}

type Tree = BTreeMap<PathBuf, Node>;

/// Which operations fail.
pub enum Failing {
    None,
    /// The one this many operations from when it was set.
    At(usize),
    /// Every one this says.
    When(Box<dyn Fn(&Op) -> bool + Send>),
}

pub struct FakeDisk {
    state: Mutex<State>,
}

/// A state a power loss could leave: a disk with it lasting, and the
/// latest point it could be left at (how many of the operations recorded
/// were done by then).
pub struct PowerLoss {
    pub disk: FakeDisk,
    pub upto: usize,
}

struct State {
    /// What a power loss can't take: the disk when recording began.
    base: Tree,
    /// What reads see now.
    tree: Tree,
    /// Every operation done since recording began, in order.
    done: Vec<Op>,
    failing: Failing,
    /// Operations since `failing` was set.
    counted: usize,
    unreadable: BTreeSet<PathBuf>,
}

impl FakeDisk {
    /// An empty disk but for the folder `root`.
    pub fn new(root: &Path) -> FakeDisk {
        let tree: Tree = root.ancestors().map(|level| (level.to_path_buf(), Node::Dir)).collect();
        FakeDisk::of(tree)
    }

    fn of(tree: Tree) -> FakeDisk {
        let state = State {
            base: tree.clone(),
            tree,
            done: Vec::new(),
            failing: Failing::None,
            counted: 0,
            unreadable: BTreeSet::new(),
        };
        FakeDisk { state: Mutex::new(state) }
    }

    /// Everything so far reaches the disk: what is recorded from now on
    /// starts here.
    pub fn settle(&self) {
        let mut state = self.state.lock().unwrap();
        state.base = state.tree.clone();
        state.done.clear();
    }

    /// The operations done since recording began.
    pub fn done(&self) -> Vec<Op> {
        self.state.lock().unwrap().done.clone()
    }

    /// The operations asked of it since `failing` was last set, those
    /// that failed among them.
    pub fn attempted(&self) -> usize {
        self.state.lock().unwrap().counted
    }

    pub fn fail(&self, failing: Failing) {
        let mut state = self.state.lock().unwrap();
        (state.failing, state.counted) = (failing, 0);
    }

    /// `path` can't be read now (or, with `false`, can again).
    pub fn unreadable(&self, path: &Path, unreadable: bool) {
        let mut state = self.state.lock().unwrap();
        match unreadable {
            true => drop(state.unreadable.insert(path.to_path_buf())),
            false => drop(state.unreadable.remove(path)),
        }
    }

    /// The names in the folder `dir`, sorted.
    pub fn names(&self, dir: &Path) -> Vec<String> {
        let state = self.state.lock().unwrap();
        let mut names: Vec<String> = children(&state.tree, dir).map(|path| name_of(path)).collect();
        names.sort();
        names
    }

    /// Put `bytes` at `path`, lasting, as something outside the relay
    /// would.
    pub fn put(&self, path: &Path, bytes: &[u8]) {
        let mut state = self.state.lock().unwrap();
        state.tree.insert(path.to_path_buf(), Node::File(bytes.to_vec()));
        state.base = state.tree.clone();
    }

    /// Every state a power loss could leave of what was recorded, each a
    /// disk with it all lasting, the same state once, with the latest
    /// point it could be left at.
    pub fn power_losses(&self) -> Vec<PowerLoss> {
        let state = self.state.lock().unwrap();
        let mut found: Vec<(Tree, usize)> = Vec::new();
        for upto in 0..=state.done.len() {
            let done = &state.done[..upto];
            let open: Vec<usize> = (0..upto).filter(|at| !lasting(&state.base, done, *at)).collect();
            assert!(open.len() <= 14, "{} operations unsynced at once: too many states", open.len());
            for kept in 0..(1u32 << open.len()) {
                let keeps = |at: usize| open.iter().position(|o| *o == at).is_none_or(|bit| kept & (1 << bit) != 0);
                let tree = replay(&state.base, done, keeps);
                match found.iter_mut().find(|(seen, _)| *seen == tree) {
                    Some(seen) => seen.1 = upto,
                    None => found.push((tree, upto)),
                }
            }
        }
        found.into_iter().map(|(tree, upto)| PowerLoss { disk: FakeDisk::of(tree), upto }).collect()
    }

    /// Record `op`, unless it fails: then the error, and nothing changed.
    fn record(&self, op: Op) -> std::io::Result<()> {
        let mut state = self.state.lock().unwrap();
        let fails = match &state.failing {
            Failing::None => false,
            Failing::At(at) => *at == state.counted,
            Failing::When(when) => when(&op),
        };
        state.counted += 1;
        if fails {
            // As a real disk's error, it names no path: the relay's own
            // context does.
            return Err(std::io::Error::other(format!("a failure the test asked for ({})", op.kind())));
        }
        apply(&mut state.tree, &op)?;
        state.done.push(op);
        Ok(())
    }
}

impl Disk for FakeDisk {
    /// Recorded as the write, then the file's sync, each of which may fail.
    fn write_synced(&self, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
        self.record(Op::Write(path.to_path_buf(), bytes.to_vec()))?;
        self.record(Op::SyncFile(path.to_path_buf()))
    }

    fn rename(&self, from: &Path, to: &Path) -> std::io::Result<()> {
        self.record(Op::Rename(from.to_path_buf(), to.to_path_buf()))
    }

    fn link(&self, from: &Path, to: &Path) -> std::io::Result<()> {
        self.record(Op::Link(from.to_path_buf(), to.to_path_buf()))
    }

    fn sync_dir(&self, dir: &Path) -> std::io::Result<()> {
        self.record(Op::SyncDir(dir.to_path_buf()))
    }

    fn make_dir(&self, dir: &Path) -> std::io::Result<()> {
        self.record(Op::MakeDir(dir.to_path_buf()))
    }

    fn remove(&self, path: &Path) -> std::io::Result<()> {
        self.record(Op::Remove(path.to_path_buf()))
    }

    fn read(&self, path: &Path, most: u64) -> Read {
        let state = self.state.lock().unwrap();
        if state.unreadable.contains(path) {
            return Read::Unreadable("the test says it can't be read now".into());
        }
        match state.tree.get(path) {
            None => Read::Missing,
            Some(Node::Dir) => Read::NoFile("it isn't a regular file".into()),
            Some(Node::File(bytes)) if bytes.len() as u64 > most => Read::NoFile("it is too big".into()),
            Some(Node::File(bytes)) => Read::Bytes(bytes.clone()),
        }
    }

    fn list(&self, dir: &Path) -> std::io::Result<Vec<Entry>> {
        let state = self.state.lock().unwrap();
        if state.tree.get(dir) != Some(&Node::Dir) {
            return Err(std::io::ErrorKind::NotFound.into());
        }
        let entry = |path: &PathBuf| Entry { name: name_of(path), is_dir: state.tree[path] == Node::Dir };
        Ok(children(&state.tree, dir).map(entry).collect())
    }
}

/// Whether the operation at `at` of `done` was made lasting by a sync
/// after it, on a disk that was `base` when they began.
fn lasting(base: &Tree, done: &[Op], at: usize) -> bool {
    let synced_dir = |dir: &Path| synced_after(done, at, dir);
    match &done[at] {
        Op::Write(path, _) => {
            // The last write of `path` before its sync, and none after it.
            let later = &done[at + 1..];
            let synced = later.iter().position(|op| matches!(op, Op::SyncFile(p) if p == path));
            let rewritten = later.iter().position(|op| matches!(op, Op::Write(p, _) if p == path));
            let data = synced.is_some_and(|synced| rewritten.is_none_or(|again| synced < again));
            data && name_lasting(base, done, at, path)
        }
        Op::Rename(from, to) => synced_dir(parent(from)) && synced_dir(parent(to)),
        Op::MakeDir(path) | Op::Remove(path) | Op::Link(_, path) => synced_dir(parent(path)),
        Op::SyncFile(_) | Op::SyncDir(_) => true,
    }
}

/// Whether the folder `dir` is synced after the operation at `at`.
fn synced_after(done: &[Op], at: usize, dir: &Path) -> bool {
    done[at + 1..].iter().any(|op| matches!(op, Op::SyncDir(d) if d == dir))
}

/// Whether the name of the file the write at `at` wrote lasts: it was
/// there before (on the disk, or by an earlier write), or its folder was
/// synced after it made it.
fn name_lasting(base: &Tree, done: &[Op], at: usize, path: &Path) -> bool {
    let made_before = done[..at].iter().any(|op| matches!(op, Op::Write(p, _) if p == path));
    base.contains_key(path) || made_before || synced_after(done, at, parent(path))
}

/// `base` with `done` applied, each operation `keeps` says kept. A write
/// lost leaves its file empty where its name lasted, and none where it
/// didn't.
fn replay(base: &Tree, done: &[Op], keeps: impl Fn(usize) -> bool) -> Tree {
    let mut tree = base.clone();
    for (at, op) in done.iter().enumerate() {
        let kept = keeps(at);
        // A lost operation is one the disk never saw; one it can't apply
        // (in a folder a lost operation never made) is the same.
        let _ = match op {
            Op::Write(path, _) if !kept && name_lasting(base, done, at, path) => {
                apply(&mut tree, &Op::Write(path.clone(), Vec::new()))
            }
            op if kept => apply(&mut tree, op),
            _ => Ok(()),
        };
    }
    tree
}

fn apply(tree: &mut Tree, op: &Op) -> std::io::Result<()> {
    let is_dir = |tree: &Tree, path: &Path| tree.get(path) == Some(&Node::Dir);
    match op {
        Op::Write(path, bytes) => {
            if !is_dir(tree, parent(path)) || is_dir(tree, path) {
                return Err(std::io::ErrorKind::NotFound.into());
            }
            tree.insert(path.clone(), Node::File(bytes.clone()));
        }
        Op::SyncFile(path) | Op::SyncDir(path) if !tree.contains_key(path) => {
            return Err(std::io::ErrorKind::NotFound.into());
        }
        Op::SyncFile(_) | Op::SyncDir(_) => {}
        Op::MakeDir(path) if tree.contains_key(path) => return Err(std::io::ErrorKind::AlreadyExists.into()),
        Op::MakeDir(path) if !is_dir(tree, parent(path)) => return Err(std::io::ErrorKind::NotFound.into()),
        Op::MakeDir(path) => drop(tree.insert(path.clone(), Node::Dir)),
        Op::Remove(path) => remove_under(tree, path)?,
        Op::Rename(from, to) => rename(tree, from, to)?,
        Op::Link(from, to) => link(tree, from, to)?,
    }
    Ok(())
}

fn remove_under(tree: &mut Tree, path: &Path) -> std::io::Result<()> {
    if !tree.contains_key(path) {
        return Err(std::io::ErrorKind::NotFound.into());
    }
    tree.retain(|at, _| !at.starts_with(path));
    Ok(())
}

/// `from` named `to`, with everything in it: over a file, or an empty
/// folder, as a rename may be.
fn rename(tree: &mut Tree, from: &Path, to: &Path) -> std::io::Result<()> {
    if !tree.contains_key(from) || tree.get(parent(to)) != Some(&Node::Dir) {
        return Err(std::io::ErrorKind::NotFound.into());
    }
    if tree.get(to) == Some(&Node::Dir) && children(tree, to).next().is_some() {
        return Err(std::io::Error::other("the folder renamed over isn't empty"));
    }
    let moved: Vec<(PathBuf, Node)> =
        tree.iter().filter(|(at, _)| at.starts_with(from)).map(|(a, n)| (a.clone(), n.clone())).collect();
    tree.retain(|at, _| !at.starts_with(from) && !at.starts_with(to));
    for (at, node) in moved {
        tree.insert(to.join(at.strip_prefix(from).expect("under it")), node);
    }
    Ok(())
}

/// `to` names the file `from` names, unless something has that name.
fn link(tree: &mut Tree, from: &Path, to: &Path) -> std::io::Result<()> {
    let Some(Node::File(bytes)) = tree.get(from).cloned() else { return Err(std::io::ErrorKind::NotFound.into()) };
    if tree.contains_key(to) {
        return Err(std::io::ErrorKind::AlreadyExists.into());
    }
    if tree.get(parent(to)) != Some(&Node::Dir) {
        return Err(std::io::ErrorKind::NotFound.into());
    }
    tree.insert(to.to_path_buf(), Node::File(bytes));
    Ok(())
}

fn children<'a>(tree: &'a Tree, dir: &'a Path) -> impl Iterator<Item = &'a PathBuf> {
    tree.keys().filter(move |at| at.parent() == Some(dir))
}

fn parent(path: &Path) -> &Path {
    path.parent().expect("a path in a folder")
}

fn name_of(path: &Path) -> String {
    path.file_name().expect("a name").to_string_lossy().into_owned()
}

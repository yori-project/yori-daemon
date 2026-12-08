//! A commit's tree read from its own objects (`git ls-tree`, `git cat-file
//! --batch`), never from `git archive`, which applies the local
//! configuration's line endings. The git fence makes git read the
//! commit's own objects, whatever replace refs the checkout holds.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{ChildStdout, Stdio};

use crate::git_fence::{git, run_git};
use crate::tree_hash::{Mode, TreeEntry};

/// A commit's files, and the bytes of its `.gitattributes` files, which
/// decide what an archive of it holds.
pub struct CommitTree {
    pub entries: Vec<TreeEntry>,
    /// (path, bytes) of each `.gitattributes`.
    pub attributes: Vec<(String, Vec<u8>)>,
}

/// One file `git ls-tree` listed.
struct ListedFile {
    mode: Mode,
    object: String,
    path: Vec<u8>,
}

/// Read `commit`'s tree from the objects of the repository at `checkout`.
pub fn read_commit_tree(checkout: &Path, commit: &str) -> Result<CommitTree, String> {
    let listing = run_git(git(checkout).args(["ls-tree", "-r", "-z", "--full-tree", commit]))?;
    let files = listing.split(|&b| b == 0).filter(|r| !r.is_empty()).map(listed_file).collect::<Result<Vec<_>, _>>()?;
    read_blobs(checkout, files)
}

/// `<mode> SP <type> SP <object> TAB <path>`, refusing what a pinned tree
/// can't hold: a link (`120000`), a submodule (`160000`).
fn listed_file(record: &[u8]) -> Result<ListedFile, String> {
    let shown = String::from_utf8_lossy(record);
    let tab = record.iter().position(|&b| b == b'\t').ok_or_else(|| format!("git ls-tree printed {shown}"))?;
    let (head, path) = (String::from_utf8_lossy(&record[..tab]), record[tab + 1..].to_vec());
    let fields: Vec<&str> = head.split(' ').collect();
    let [mode, _kind, object] = fields[..] else { return Err(format!("git ls-tree printed {shown}")) };
    let mode = match mode {
        "100644" => Mode::Plain,
        "100755" => Mode::Executable,
        other => {
            let path = String::from_utf8_lossy(&path);
            return Err(format!("{path} has mode {other}: a pinned tree holds only plain files"));
        }
    };
    Ok(ListedFile { mode, object: object.to_string(), path })
}

/// Every listed file's bytes, through one `git cat-file --batch`, hashed
/// one file at a time.
fn read_blobs(checkout: &Path, files: Vec<ListedFile>) -> Result<CommitTree, String> {
    let mut command = git(checkout);
    command.args(["cat-file", "--batch"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|e| format!("running git cat-file in {}: {e}", checkout.display()))?;
    let objects: String = files.iter().map(|f| format!("{}\n", f.object)).collect();
    let mut stdin = child.stdin.take().expect("cat-file's input is piped");
    // Written from another thread, so neither pipe fills while the other waits.
    let writer = std::thread::spawn(move || stdin.write_all(objects.as_bytes()));
    let mut output = BufReader::new(child.stdout.take().expect("cat-file's output is piped"));
    let read = read_all(&mut output, files);
    if read.is_err() {
        // Its input is then refused too, so the writer ends.
        let _ = child.kill();
    }
    let _ = writer.join();
    let status = child.wait().map_err(|e| format!("waiting for git cat-file in {}: {e}", checkout.display()))?;
    let tree = read?;
    if !status.success() {
        return Err(format!("git cat-file failed in {} ({status})", checkout.display()));
    }
    Ok(tree)
}

/// The listed files' entries, read in the order their objects were asked for.
fn read_all(output: &mut BufReader<ChildStdout>, files: Vec<ListedFile>) -> Result<CommitTree, String> {
    let mut tree = CommitTree { entries: Vec::new(), attributes: Vec::new() };
    for file in files {
        let bytes = read_object(output, &file.object)?;
        if file.path == b".gitattributes" || file.path.ends_with(b"/.gitattributes") {
            tree.attributes.push((String::from_utf8_lossy(&file.path).into_owned(), bytes.clone()));
        }
        tree.entries.push(TreeEntry::new(&file.path, file.mode, &bytes)?);
    }
    Ok(tree)
}

/// One object of `cat-file --batch`'s output: `<object> blob <size>\n`,
/// then its bytes and a newline.
fn read_object(output: &mut BufReader<ChildStdout>, object: &str) -> Result<Vec<u8>, String> {
    let mut header = String::new();
    output.read_line(&mut header).map_err(|e| format!("reading git cat-file's output: {e}"))?;
    let size = header
        .trim_end()
        .strip_prefix(&format!("{object} blob "))
        .and_then(|size| size.parse::<usize>().ok())
        .ok_or_else(|| format!("git cat-file answered {} for {object}", header.trim_end()))?;
    let mut bytes = vec![0; size + 1];
    output.read_exact(&mut bytes).map_err(|e| format!("reading {object} from git cat-file: {e}"))?;
    bytes.pop();
    Ok(bytes)
}

#[cfg(test)]
mod tests;

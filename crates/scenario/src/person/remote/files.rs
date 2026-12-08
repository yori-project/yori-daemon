//! Files on a machine, through the daemon: writing, reading, editing and
//! listing them, and putting a file next to a terminal, with the transfers
//! that carry the bytes.

use super::size;
use crate::Machine;
use crate::client::{self, Reply, TransferEnd};
use crate::person::{Person, Terminal};
use crate::wait::CHECK_TIMEOUT;
use anyhow::{Result, anyhow, bail};
use yori_proto::{ClientMsg, Entry, FileInfo, Replace, Stamp};

/// A file a person read: what the daemon said it is, and its bytes.
#[derive(Debug, Clone)]
pub struct FileRead {
    /// The file as the daemon found it (its path resolved).
    pub file: FileInfo,
    /// What was read of it.
    pub bytes: Vec<u8>,
    /// It had more than a read sends.
    pub cut: bool,
}

impl FileRead {
    /// Its size and modification time, for a write "only if unchanged since".
    pub fn stamp(&self) -> Stamp {
        self.file.stamp()
    }
}

impl Person {
    /// Write `bytes` to the file at `path` on `machine` (absolute, or from
    /// its user's home). Fails if refused.
    pub async fn writes_file(&self, machine: &Machine, path: &str, bytes: &[u8]) -> Result<FileInfo> {
        let what = format!("writes {} to {path} on {}", size(bytes.len()), machine.name());
        self.step(what, async {
            match self.upload(machine, write(path, bytes.len(), None), bytes).await? {
                TransferEnd::Written(file) => Ok(file),
                TransferEnd::Failed(e) => bail!("{self} couldn't write {path}: {e}"),
                other => bail!("{self}'s write of {path} ended {other:?}"),
            }
        })
        .await
    }

    /// Ask to write `bytes` to `path`, only if it is still as `unchanged`
    /// says, without expecting it to work; follow with `is_refused`.
    pub async fn tries_to_write_file(
        &self,
        machine: &Machine,
        path: &str,
        bytes: &[u8],
        unchanged: Stamp,
    ) -> Result<()> {
        let what = format!("tries to write {path} on {}, only if it is unchanged since {unchanged}", machine.name());
        self.step(what, async {
            let c = self.client_on(machine)?;
            self.begin_step();
            let id = c.send_request(write(path, bytes.len(), Some(unchanged)))?;
            // Refused at once (on channel 0), or `Ready`: then it goes on.
            if let Some(Reply::Opened) = c.answer(id, CHECK_TIMEOUT).await {
                c.upload(id, bytes, CHECK_TIMEOUT).await?;
            }
            Ok(())
        })
        .await
    }

    /// Read the file at `path` on `machine`. Fails if refused.
    pub async fn reads_file(&self, machine: &Machine, path: &str) -> Result<FileRead> {
        self.step(format!("reads {path} on {}", machine.name()), self.read(machine, path)).await
    }

    /// Read `path` on `machine` and find exactly `bytes` there.
    pub async fn sees_file(&self, machine: &Machine, path: &str, bytes: &[u8]) -> Result<FileRead> {
        let what = match std::str::from_utf8(bytes) {
            Ok(text) if bytes.len() <= 64 => format!("reads {path} on {} and finds {text:?}", machine.name()),
            _ => format!("reads {path} on {} and finds the {} written", machine.name(), size(bytes.len())),
        };
        self.step(what, async {
            let read = self.read(machine, path).await?;
            if read.bytes != bytes {
                let found = String::from_utf8_lossy(&read.bytes[..read.bytes.len().min(200)]).into_owned();
                bail!("{self} found {} in {path}, not what was expected: {found:?}", size(read.bytes.len()));
            }
            Ok(read)
        })
        .await
    }

    /// Make the replacements `edits` (old, new) in `path` on `machine`, in
    /// order, all or none. Fails if refused.
    pub async fn edits_file(&self, machine: &Machine, path: &str, edits: &[(&str, &str)]) -> Result<FileInfo> {
        let what = format!("edits {path} on {}: {}", machine.name(), described(edits));
        self.step(what, async {
            let c = self.client_on(machine)?;
            self.begin_step();
            match c.request(edit(path, edits), CHECK_TIMEOUT).await? {
                Some(Reply::Edited(file)) => Ok(file),
                Some(Reply::Error(e)) => bail!("{self} couldn't edit {path}: {e}"),
                Some(other) => bail!("{self} was answered {other:?} to editing {path}"),
                None => bail!("{self} got no answer to editing {path} within {}", client::secs(CHECK_TIMEOUT)),
            }
        })
        .await
    }

    /// Ask to edit `path` without expecting it to work; follow with `is_refused`.
    pub async fn tries_to_edit_file(&self, machine: &Machine, path: &str, edits: &[(&str, &str)]) -> Result<()> {
        let what = format!("tries to edit {path} on {}: {}", machine.name(), described(edits));
        self.step(what, async {
            let c = self.client_on(machine)?;
            self.begin_step();
            c.send_request(edit(path, edits))?;
            Ok(())
        })
        .await
    }

    /// List the folder at `path` on `machine` and find each of `names` in it.
    pub async fn sees_listed(&self, machine: &Machine, path: &str, names: &[&str]) -> Result<Vec<Entry>> {
        let what = format!("lists {path} on {} and finds {}", machine.name(), names.join(", "));
        self.step(what, async {
            let c = self.client_on(machine)?;
            self.begin_step();
            let list = |id| ClientMsg::ListFolder { id, path: path.into() };
            let entries = match c.request(list, CHECK_TIMEOUT).await? {
                Some(Reply::Listing(entries)) => entries,
                Some(Reply::Error(e)) => bail!("{self} couldn't list {path}: {e}"),
                Some(other) => bail!("{self} was answered {other:?} to listing {path}"),
                None => bail!("{self} got no answer to listing {path} within {}", client::secs(CHECK_TIMEOUT)),
            };
            let missing: Vec<&&str> = names.iter().filter(|n| !entries.iter().any(|e| e.name == **n)).collect();
            if !missing.is_empty() {
                let listed: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
                bail!("{self} didn't find {missing:?} in {path}; it lists {listed:?}");
            }
            Ok(entries)
        })
        .await
    }

    /// Put a file called `name` holding `bytes` next to `t`, on its
    /// machine: the path it landed at. Fails if refused.
    pub async fn puts(&self, t: &Terminal, name: &str, bytes: &[u8]) -> Result<String> {
        self.step(format!("puts {name} ({}) next to {t}", size(bytes.len())), async {
            self.0.machine.grant(&*self.client_for(t)?, &t.session)?;
            match self.upload(&self.0.machine, put(t, name, bytes.len()), bytes).await? {
                TransferEnd::Written(file) => Ok(file.path),
                TransferEnd::Failed(e) => bail!("{self} couldn't put {name} next to {t}: {e}"),
                other => bail!("{self}'s put of {name} ended {other:?}"),
            }
        })
        .await
    }

    /// Ask to put a file next to `t` without expecting it to work; follow
    /// with `is_refused`.
    pub async fn tries_to_put(&self, t: &Terminal, name: &str, bytes: &[u8]) -> Result<()> {
        self.step(format!("tries to put {name} next to {t}"), async {
            let c = self.client_for(t)?;
            self.0.machine.grant(&c, &t.session)?;
            self.begin_step();
            let id = c.send_request(put(t, name, bytes.len()))?;
            if let Some(Reply::Opened) = c.answer(id, CHECK_TIMEOUT).await {
                c.upload(id, bytes, CHECK_TIMEOUT).await?;
            }
            Ok(())
        })
        .await
    }

    /// Send the upload `ask` makes, then its bytes within the credit, and
    /// wait for how it ended.
    async fn upload(&self, machine: &Machine, ask: impl FnOnce(u64) -> ClientMsg, bytes: &[u8]) -> Result<TransferEnd> {
        let c = self.client_on(machine)?;
        self.begin_step();
        let id = c.send_request(ask)?;
        match c.answer(id, CHECK_TIMEOUT).await {
            Some(Reply::Opened) => {}
            Some(Reply::Error(e)) => bail!("{self} was refused: {e}"),
            Some(other) => bail!("{self} was answered {other:?}"),
            None => bail!("{self} got no answer within {}", client::secs(CHECK_TIMEOUT)),
        }
        c.upload(id, bytes, CHECK_TIMEOUT).await?;
        self.transfer_end(id).await
    }

    async fn read(&self, machine: &Machine, path: &str) -> Result<FileRead> {
        let c = self.client_on(machine)?;
        self.begin_step();
        let id = c.send_request(|id| ClientMsg::ReadFile { id, path: path.into() })?;
        match c.answer(id, CHECK_TIMEOUT).await {
            Some(Reply::Opened) => {}
            Some(Reply::Error(e)) => bail!("{self} couldn't read {path}: {e}"),
            Some(other) => bail!("{self} was answered {other:?} to reading {path}"),
            None => bail!("{self} got no answer to reading {path} within {}", client::secs(CHECK_TIMEOUT)),
        }
        let cut = match self.transfer_end(id).await? {
            TransferEnd::Read { cut } => cut,
            TransferEnd::Failed(e) => bail!("{self}'s read of {path} failed: {e}"),
            other => bail!("{self}'s read of {path} ended {other:?}"),
        };
        let t = c.with(|v| v.transfers.get(&id).cloned()).ok_or_else(|| anyhow!("the read was forgotten"))?;
        let file = t.file.ok_or_else(|| anyhow!("the read said nothing of the file"))?;
        Ok(FileRead { file, bytes: t.stdout, cut })
    }

    /// How transfer `id` ended, once it has.
    async fn transfer_end(&self, id: u64) -> Result<TransferEnd> {
        let c = self.protocol()?;
        let ended = c.wait_for(CHECK_TIMEOUT, |v| v.transfers.get(&id).and_then(|t| t.end.clone())).await;
        ended.ok_or_else(|| anyhow!("it didn't end within {}", client::secs(CHECK_TIMEOUT)))
    }
}

fn write(path: &str, len: usize, unchanged: Option<Stamp>) -> impl FnOnce(u64) -> ClientMsg {
    let path = path.to_string();
    move |id| ClientMsg::WriteFile { id, path, size: len as u64, unchanged }
}

fn put(t: &Terminal, name: &str, len: usize) -> impl FnOnce(u64) -> ClientMsg {
    let (terminal, name) = (t.address.clone(), name.to_string());
    move |id| ClientMsg::Put { id, terminal, name, size: len as u64 }
}

fn edit(path: &str, edits: &[(&str, &str)]) -> impl FnOnce(u64) -> ClientMsg {
    let path = path.to_string();
    let edits = edits.iter().map(|(old, new)| Replace { old: old.to_string(), new: new.to_string() }).collect();
    move |id| ClientMsg::EditFile { id, path, edits, unchanged: None }
}

/// `"world" → "kai", "a" → "b"`.
fn described(edits: &[(&str, &str)]) -> String {
    edits.iter().map(|(old, new)| format!("{old:?} → {new:?}")).collect::<Vec<_>>().join(", ")
}

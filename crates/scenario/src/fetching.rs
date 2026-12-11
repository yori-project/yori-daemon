//! Fetching a release for a run (how each side gets the other's program):
//! which release, which of its files and the program its
//! signature must name come as data from the end that runs it; what is
//! fetched is kept in the cache between runs and checked again on every
//! use. A run fetches only from its program's published releases, checked
//! with the key built into `yori-release` ([`Source::published`]), never a
//! stand-in, so a run that passes ran what people run.
//!
//! - **A named version** comes from the cache when its signed list there
//!   still checks, so a run with no network uses it; otherwise it is fetched.
//! - **The latest** is resolved once, by the version its signature says
//!   (`yori_release::fetch_sums_pinned`), and everything after is fetched
//!   by that version: a release published meanwhile can't mix two. Without
//!   a network it can't be known.
//! - **Each file** is fetched under a temporary name in its folder and
//!   renamed into place once it checks, so two runners at once never read
//!   half a file, and a runner killed mid-fetch leaves no name in the cache.
//!   Each is a build a run starts, so it is handed out executable, a kept
//!   one too: a release's list doesn't say a file's mode.

use anyhow::{Context as _, Result};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use yori_release::{Program, PublicKey, SIGNATURE, SUMS, Sums, Which};

/// Where releases are fetched from, and the key their lists are checked
/// with.
pub struct Source {
    releases: String,
    key: PublicKey,
}

impl Source {
    /// `program`'s published releases, checked with the key built into
    /// `yori-release`: the only source a run fetches from.
    pub fn published(program: Program) -> Result<Source> {
        Ok(Source { releases: program.releases().to_string(), key: yori_release::built_in_key()? })
    }
}

/// What a run fetches: which program's releases, which release, and which
/// of its files.
pub struct Wanted {
    /// The program whose releases these are, which their signature names.
    pub program: Program,
    /// A named release, or the latest.
    pub which: Which,
    /// The names of the files it needs from the release.
    pub files: Vec<String>,
}

/// A release fetched and checked: its signed list, and each file asked for,
/// in the cache.
pub struct Fetched {
    /// Its signed list, with the version its signature says.
    pub sums: Sums,
    /// The folder in the cache that holds it: the list, its signature and
    /// each file asked for.
    folder: PathBuf,
    files: Vec<(String, PathBuf)>,
}

impl Fetched {
    /// Where the file `name` is, if it was asked for.
    pub fn file(&self, name: &str) -> Option<&Path> {
        self.files.iter().find(|(file, _)| file == name).map(|(_, path)| path.as_path())
    }

    /// The names of the files asked for, each in [`Fetched::folder`].
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.files.iter().map(|(name, _)| name.as_str())
    }

    /// The folder in the cache that holds its signed list, the list's
    /// signature and each file asked for, by the names the release gives
    /// them.
    pub fn folder(&self) -> &Path {
        &self.folder
    }
}

/// `wanted`, from `source`, kept in `cache` (the program's own folder:
/// [`cache_of`]), each release in a folder named by its version.
pub async fn fetched(source: &Source, cache: &Path, wanted: &Wanted) -> Result<Fetched> {
    let sums = match &wanted.which {
        Which::Version(version) => kept_or_fetched_list(source, wanted.program, version, cache).await?,
        Which::Latest => latest_list(source, wanted.program, cache).await?,
    };
    let folder = cache.join(&sums.version);
    let mut files = Vec::new();
    for name in &wanted.files {
        files.push((name.clone(), kept_or_fetched_file(source, &sums, name, &folder).await?));
    }
    Ok(Fetched { sums, folder, files })
}

/// Where `program`'s releases are kept between runs:
/// `${XDG_CACHE_HOME:-~/.cache}/yori/releases` for joint releases, and
/// `relay-releases` beside it for the relay's own.
pub fn cache_of(program: Program) -> Result<PathBuf> {
    let base = match std::env::var_os("XDG_CACHE_HOME") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => PathBuf::from(std::env::var_os("HOME").context("no HOME to keep a release under")?).join(".cache"),
    };
    let folder = match program {
        Program::Yori => "releases",
        Program::YoriRelay => "relay-releases",
    };
    Ok(base.join("yori").join(folder))
}

/// Release `version`'s signed list: from the cache when it is there and
/// still checks, else fetched and renamed into place.
async fn kept_or_fetched_list(source: &Source, program: Program, version: &str, cache: &Path) -> Result<Sums> {
    let dir = cache.join(version);
    tokio::fs::create_dir_all(&dir).await.with_context(|| format!("making {}", dir.display()))?;
    let which = Which::Version(version.to_string());
    if let Some(sums) = kept_list(source, program, &which, &dir).await {
        return Ok(sums);
    }
    let fetching = Fetching::in_folder(&dir).await?;
    let sums = yori_release::fetch_sums(&source.releases, &source.key, program, &which, &fetching.0)
        .await
        .with_context(|| format!("release {version} isn't in {} and couldn't be fetched", dir.display()))?;
    fetching.renamed_into(&dir, &[SUMS, SIGNATURE]).await?;
    Ok(sums)
}

/// The latest release's signed list, resolved once by its signature's
/// version and kept under that version.
async fn latest_list(source: &Source, program: Program, cache: &Path) -> Result<Sums> {
    tokio::fs::create_dir_all(cache).await.with_context(|| format!("making {}", cache.display()))?;
    let fetching = Fetching::in_folder(cache).await?;
    let sums = yori_release::fetch_sums_pinned(&source.releases, &source.key, program, &fetching.0)
        .await
        .context("the latest release can't be known without fetching it: name one that is in the cache")?;
    let dir = cache.join(&sums.version);
    tokio::fs::create_dir_all(&dir).await.with_context(|| format!("making {}", dir.display()))?;
    fetching.renamed_into(&dir, &[SUMS, SIGNATURE]).await?;
    Ok(sums)
}

/// The signed list kept in `dir`, if it is there and checks as `which` of
/// `program`'s: what lets a run with no network use the cache.
async fn kept_list(source: &Source, program: Program, which: &Which, dir: &Path) -> Option<Sums> {
    let sums = tokio::fs::read(dir.join(SUMS)).await.ok()?;
    let signature = tokio::fs::read_to_string(dir.join(SIGNATURE)).await.ok()?;
    yori_release::checked(&source.key, program, which, &sums, &signature).ok()
}

/// The release's file `name`, executable, from `dir` when it is kept there
/// and matches `sums`, else fetched under a temporary name, made executable
/// and only then renamed into place, so no runner ever finds it in place
/// and not executable.
async fn kept_or_fetched_file(source: &Source, sums: &Sums, name: &str, dir: &Path) -> Result<PathBuf> {
    let kept = dir.join(name);
    if tokio::fs::try_exists(&kept).await? && sums.sha(name) == Some(yori_release::sha256_of(&kept).await?.as_str()) {
        // An earlier fetcher may have left it without the mode.
        made_executable(&kept).await?;
        return Ok(kept);
    }
    let fetching = Fetching::in_folder(dir).await?;
    let fetched = fetching.0.join(name);
    yori_release::fetch_file_as(&source.releases, sums, name, &fetched).await?;
    made_executable(&fetched).await?;
    fetching.renamed_into(dir, &[name]).await?;
    Ok(kept)
}

/// A fetched build's mode: anyone may run it, only its owner change it.
const EXECUTABLE: u32 = 0o755;

async fn made_executable(file: &Path) -> Result<()> {
    tokio::fs::set_permissions(file, std::fs::Permissions::from_mode(EXECUTABLE))
        .await
        .with_context(|| format!("making {} executable", file.display()))
}

/// A folder of this fetch's own, beside where what it fetches goes, so a
/// rename into place is within one file system. Removed when dropped,
/// with whatever a failed fetch left in it.
struct Fetching(PathBuf);

impl Fetching {
    async fn in_folder(dir: &Path) -> Result<Fetching> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
        let path = dir.join(format!(".fetching-{}-{now}", std::process::id()));
        tokio::fs::create_dir(&path).await.with_context(|| format!("making {}", path.display()))?;
        Ok(Fetching(path))
    }

    /// Rename each of `names`, fetched and checked here, into `dir`.
    async fn renamed_into(self, dir: &Path, names: &[&str]) -> Result<()> {
        for name in names {
            let (from, to) = (self.0.join(name), dir.join(name));
            tokio::fs::rename(&from, &to).await.with_context(|| format!("putting {} in place", to.display()))?;
        }
        Ok(())
    }
}

impl Drop for Fetching {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests;

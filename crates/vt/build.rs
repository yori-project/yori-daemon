//! Builds libghostty-vt from Ghostty's source at the commit pinned in
//! `pins.env`, with the Zig pinned in `zig.env`, and links it statically.
//! Its Zig modules and `zig.env` are `crates/zig`'s, linked into this
//! package.
//!
//! The source is GitHub's archive of the pinned commit, downloaded once
//! into the cache and checked against the pinned SHA-256 of its tree, or
//! the folder `YORI_VT_GHOSTTY` names: a git checkout is built at its own
//! commit, any other folder must hold exactly the pinned tree. Zig is
//! found, else the pinned one is downloaded, checked and kept.
//!
//! The library is built once per Ghostty commit, Zig version, target and
//! set of options, into a cache shared by every project that builds this
//! crate, every profile and `cargo clippy`:
//! `${YORI_VT_CACHE:-${XDG_CACHE_HOME:-~/.cache}/yori/ghostty-vt}/<target>/<hash>/`
//! (the archive linked is in its `static/`), the hash naming those inputs,
//! so an entry can never be stale. When it is there, neither the source nor
//! Zig is needed. A build is made in a folder of its own beside the entry,
//! Zig's caches inside it, so the source is only ever read, and it appears
//! in one rename with its stamp already inside.

#[path = "build/cache_entry.rs"]
mod cache_entry;
#[path = "build/download.rs"]
mod download;
#[path = "build/ghostty_fetch.rs"]
mod ghostty_fetch;
#[path = "build/git_fence.rs"]
mod git_fence;
#[path = "build/git_watch.rs"]
mod git_watch;
#[path = "build/pins.rs"]
mod pins;
#[path = "build/pins_file.rs"]
mod pins_file;
#[path = "build/sha256.rs"]
mod sha256;
#[path = "build/source.rs"]
mod source;
#[path = "build/stamp.rs"]
mod stamp;
#[path = "build/tree_from_archive.rs"]
mod tree_from_archive;
#[path = "build/tree_from_folder.rs"]
mod tree_from_folder;
#[path = "build/tree_hash.rs"]
mod tree_hash;
#[path = "build/unpack.rs"]
mod unpack;
#[path = "build/zig_install.rs"]
mod zig_install;
#[path = "build/zig_pins.rs"]
mod zig_pins;
#[path = "build/zig_release.rs"]
mod zig_release;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use cache_entry::{cache_home, locked, rename_into_place, work_folder};
use pins::Pins;
use source::{SOURCE_SETTING, Source};
use stamp::{STATIC_DIR, entry_name, ghostty_static_lib_name, stamp_text, static_lib_name, zig_options};
use zig_pins::ZigPins;

/// Settings that change what is built, so a change reruns this script.
/// Not here, since they never change a finished build: `CARGO_NET_OFFLINE`
/// and `ZIG_MIRROR` (a failed build is always rerun), `ZIG_GLOBAL_CACHE_DIR`
/// (where Zig keeps Ghostty's packages) and git's location variables (the
/// git fence removes them).
const SETTINGS: &[&str] = &[
    "YORI_ZIG",
    "YORI_ZIG_PREINSTALLED",
    "YORI_ZIG_ROOT",
    "YORI_VT_CACHE",
    "XDG_CACHE_HOME",
    "HOME",
    "LOCALAPPDATA",
    "USERPROFILE",
    SOURCE_SETTING,
    "DOCS_RS",
];

fn main() {
    if let Err(e) = run() {
        // A build script reports failure by exiting non-zero; Cargo shows stderr.
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let manifest = PathBuf::from(env_var("CARGO_MANIFEST_DIR")?);
    let pinned =
        Pinned { ghostty: Pins::read(&manifest.join("pins.env"))?, zig: ZigPins::read(&manifest.join("zig.env"))? };
    for path in ["build.rs", "build", "pins.env", "zig.env"] {
        println!("cargo:rerun-if-changed={path}");
    }
    for var in SETTINGS {
        println!("cargo:rerun-if-env-changed={var}");
    }
    // docs.rs builds with no network, and the API's docs need only the commit.
    if env::var_os("DOCS_RS").is_some() {
        println!("cargo:rustc-env=YORI_GHOSTTY_COMMIT={}", pinned.ghostty.ghostty_commit);
        return Ok(());
    }
    let source = source::named(env::var_os(SOURCE_SETTING))?;
    let commit = source_commit(&source, &pinned.ghostty)?;
    // Snapshots carry no compatibility promise across Ghostty builds, so
    // whoever saves one records which build wrote it (`yori_vt::GHOSTTY_COMMIT`).
    println!("cargo:rustc-env=YORI_GHOSTTY_COMMIT={commit}");
    let entry = built_library(&source, &pinned, &commit)?;
    link(&entry);
    Ok(())
}

/// What the library is built from and with.
struct Pinned {
    ghostty: Pins,
    zig: ZigPins,
}

fn env_var(name: &str) -> Result<String, String> {
    env::var(name).map_err(|_| format!("{name} is not set"))
}

/// The commit that names the build: a checkout's own, watched so moving it
/// reruns this script; else the pin, which a download or a local copy is
/// checked against.
fn source_commit(source: &Source, pins: &Pins) -> Result<String, String> {
    let Source::Checkout(folder) = source else {
        return Ok(pins.ghostty_commit.clone());
    };
    let commit = git_fence::checkout_commit(folder)?;
    for path in git_watch::watched_paths(folder)? {
        println!("cargo:rerun-if-changed={}", path.display());
    }
    if commit != pins.ghostty_commit {
        println!(
            "cargo:warning=Ghostty in {} is at {commit}, not the pinned {}: building it as it is",
            folder.display(),
            pins.ghostty_commit
        );
    }
    Ok(commit)
}

/// The cache entry holding the library for this commit, Zig, target and
/// options, built first if it isn't there.
fn built_library(source: &Source, pinned: &Pinned, commit: &str) -> Result<PathBuf, String> {
    let (target, host) = (env_var("TARGET")?, env_var("HOST")?);
    let options = zig_options(&target, &host)?;
    let stamp = stamp_text(commit, &pinned.zig.version, &target, &options);
    let cache = cache_root()?;
    let dir = cache.join(&target).join(entry_name(&stamp));
    let entry = Entry {
        dir,
        options,
        stamp,
        ghostty_archive: ghostty_static_lib_name(&target),
        archive: static_lib_name(&target),
    };
    if !is_built(&entry.dir, entry.archive, &entry.stamp) {
        build_under_lock(&entry, source, pinned, &cache, &host)?;
    }
    // A deleted or replaced library means linking against something else.
    println!("cargo:rerun-if-changed={}", entry.dir.join(STATIC_DIR).join(entry.archive).display());
    Ok(entry.dir)
}

/// What a cache entry holds, and where.
struct Entry {
    dir: PathBuf,
    options: Vec<String>,
    stamp: String,
    ghostty_archive: &'static str,
    archive: &'static str,
}

/// Build `entry` under its lock, unless another build finished it while
/// this one waited for the lock.
fn build_under_lock(entry: &Entry, source: &Source, pinned: &Pinned, cache: &Path, host: &str) -> Result<(), String> {
    let name = entry.dir.file_name().ok_or("the cache entry has no name")?.to_string_lossy();
    let parent = entry.dir.parent().ok_or("the cache entry has no parent folder")?;
    let _lock = locked(&parent.join(format!("{name}.lock")))?;
    if is_built(&entry.dir, entry.archive, &entry.stamp) {
        return Ok(());
    }
    let ghostty = ready_source(source, &pinned.ghostty, cache)?;
    let zig = zig_install::zig_for(&pinned.zig, &host_system(host)?)?;
    build(&LibraryBuild { zig: &zig, ghostty: &ghostty, entry })
}

fn is_built(dir: &Path, archive: &str, stamp: &str) -> bool {
    fs::read_to_string(dir.join("stamp")).is_ok_and(|s| s == stamp) && dir.join(STATIC_DIR).join(archive).is_file()
}

/// Where finished builds are kept: `YORI_VT_CACHE`, else
/// `${XDG_CACHE_HOME:-~/.cache}/yori/ghostty-vt`. A relative one is
/// refused: this script runs in the package's folder, which means nothing
/// to whoever set it.
fn cache_root() -> Result<PathBuf, String> {
    let Some(dir) = env::var_os("YORI_VT_CACHE").filter(|d| !d.is_empty()).map(PathBuf::from) else {
        return Ok(cache_home()?.join("yori").join("ghostty-vt"));
    };
    if !dir.is_absolute() {
        return Err(format!("YORI_VT_CACHE is {}, which isn't an absolute path", dir.display()));
    }
    Ok(dir)
}

/// The source's folder, ready to build from.
fn ready_source(source: &Source, pins: &Pins, cache: &Path) -> Result<PathBuf, String> {
    match source {
        Source::Download => ghostty_fetch::fetched_source(cache, pins),
        Source::Checkout(folder) => Ok(folder.clone()),
        Source::Folder(folder) => ghostty_fetch::check_pinned_tree(folder, pins).map(|()| folder.clone()),
    }
}

/// The system Zig runs on, from cargo's `HOST` triple.
fn host_system(host: &str) -> Result<zig_release::ZigSystem, String> {
    let arch = host.split('-').next().unwrap_or_default();
    let os = if host.contains("-apple-darwin") {
        "macos"
    } else if host.contains("-linux-") {
        "linux"
    } else if host.contains("-windows-") {
        "windows"
    } else {
        host
    };
    zig_release::ZigSystem::new(arch, os)
}

/// One library build's inputs.
struct LibraryBuild<'a> {
    zig: &'a Path,
    ghostty: &'a Path,
    entry: &'a Entry,
}

/// Build into a work folder beside the entry, then rename it into place.
/// Called with the entry's lock held.
fn build(job: &LibraryBuild) -> Result<(), String> {
    let entry = job.entry;
    let parent = entry.dir.parent().ok_or("the cache entry has no parent folder")?;
    let name = entry.dir.file_name().ok_or("the cache entry has no name")?.to_string_lossy();
    let work = work_folder(parent, &name, "build")?;
    let built = run_zig(job, &work)
        .and_then(|()| arrange(&work, entry))
        .and_then(|()| rename_into_place(&work, &entry.dir, |d| is_built(d, entry.archive, &entry.stamp)));
    if built.is_err() {
        let _ = fs::remove_dir_all(&work);
    }
    built
}

/// `zig build` with its caches in the work folder, so it writes nothing
/// into the source, and fenced, so Ghostty's version lookup sees the
/// source's own git or none.
fn run_zig(job: &LibraryBuild, work: &Path) -> Result<(), String> {
    let mut command = Command::new(job.zig);
    command.arg("build").args(&job.entry.options).arg("--prefix").arg(work);
    command.arg("--cache-dir").arg(work.join("zig-cache")).arg("--pkg-dir").arg(work.join("zig-pkg"));
    command.current_dir(job.ghostty);
    let out = git_fence::fenced(&mut command, job.ghostty).output();
    let out = out.map_err(|e| format!("running {}: {e}", job.zig.display()))?;
    if out.status.success() {
        return Ok(());
    }
    Err(format!(
        "building libghostty-vt failed ({}): zig build {} in {}\n{}{}",
        out.status,
        job.entry.options.join(" "),
        job.ghostty.display(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    ))
}

/// Make the work folder the entry it will become: Zig's caches gone, the
/// archive in a folder of its own, and the stamp. Zig installs the shared
/// library beside the archive, and macOS's linker takes a shared library
/// over a static one of the same name in the same folder (it has no
/// `-Bstatic`), so the archive's folder is the only one searched.
fn arrange(work: &Path, entry: &Entry) -> Result<(), String> {
    for cache in ["zig-cache", "zig-pkg"] {
        match fs::remove_dir_all(work.join(cache)) {
            // A build that fetched no package makes no package folder.
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(format!("removing Zig's {cache} from {}: {e}", work.display()));
            }
            _ => {}
        }
    }
    let only_static = work.join(STATIC_DIR);
    fs::create_dir_all(&only_static)
        .and_then(|()| fs::rename(work.join("lib").join(entry.ghostty_archive), only_static.join(entry.archive)))
        .map_err(|e| format!("moving {} into {}: {e}", entry.ghostty_archive, only_static.display()))?;
    fs::write(work.join("stamp"), &entry.stamp).map_err(|e| format!("writing the build stamp: {e}"))
}

/// The link lines for the library in `entry`, and its headers for the
/// header test.
fn link(entry: &Path) {
    println!("cargo:rustc-link-search=native={}", entry.join(STATIC_DIR).display());
    println!("cargo:rustc-link-lib=static=ghostty-vt");
    println!("cargo:rustc-env=YORI_VT_INCLUDE={}", entry.join("include").display());
    // The archive needs only libc and libm (no C++ runtime). musl's libm
    // is inside its libc, and Rust's own musl ships no libm.a to name
    // (the static builds for servers).
    let musl = env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|e| e == "musl");
    if env::var_os("CARGO_CFG_UNIX").is_some() && !musl {
        println!("cargo:rustc-link-lib=m");
    }
}

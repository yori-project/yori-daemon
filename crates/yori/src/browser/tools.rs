//! `yori browser tools` (status) and `yori browser tools --get [--from <file|->]`.

use crate::release::{self, Purpose};
use anyhow::{Context as _, Result, bail};
use serde_json::json;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use yori_browser_tools::pins::{self, Platform};
use yori_browser_tools::runs_here::{Compat, check_platform};
use yori_browser_tools::store::{InstalledState, Store, beside_yori, local_cache_package};
use yori_release::Which;

pub async fn run(get: bool, from: Option<PathBuf>, as_json: bool) -> Result<()> {
    let home = crate::home::path()?;
    let store = Store::in_home(&home);
    let platform = Platform::current().context("browser tools aren't built for this platform")?;
    if get {
        return fetch_and_install(&store, platform, from.as_deref(), as_json).await;
    }
    show_status(&store, platform, as_json)
}

fn show_status(store: &Store, platform: Platform, as_json: bool) -> Result<()> {
    let pins = pins::committed();
    let id = pins::wanted_id(platform);
    let compat = check_platform();
    let (status, path, detail) = match (&compat, id.as_deref()) {
        (Compat::Unsupported(why), _) => ("unsupported", None, Some(why.clone())),
        (_, None) => ("unpinned", None, Some("this local build has no pinned browser tools id".into())),
        (_, Some(id)) => match store.check_installed(id)? {
            InstalledState::Ready(inst) => ("ready", Some(inst.dir().display().to_string()), None),
            InstalledState::Missing => ("missing", None, None),
            InstalledState::Damaged(why) => ("damaged", Some(store.dir_for(id).display().to_string()), Some(why)),
        },
    };
    if as_json {
        println!(
            "{}",
            json!({
                "platform": platform.as_str(),
                "node_version": pins.node_version,
                "server_version": pins.server_version,
                "tools_id": id,
                "status": status,
                "path": path,
                "detail": detail,
            })
        );
        return Ok(());
    }
    println!(
        "Browser tools ({}): Node.js {}, chrome-devtools-mcp {}",
        platform.as_str(),
        pins.node_version,
        pins.server_version
    );
    println!("Status: {status}");
    if let Some(id) = &id {
        println!("Tools ID: {id}");
    }
    if let Some(path) = &path {
        println!("Path: {path}");
    }
    if let Some(detail) = &detail {
        println!("Detail: {detail}");
    }
    Ok(())
}

async fn fetch_and_install(store: &Store, platform: Platform, from: Option<&Path>, as_json: bool) -> Result<()> {
    if let Compat::Unsupported(why) = check_platform() {
        bail!("{why}");
    }
    let id = pins::wanted_id(platform).context(
        "this build has no pinned browser tools id (run `just browser-tools` or set YORI_BROWSER_TOOLS_ID in debug builds)",
    )?;
    if let InstalledState::Ready(inst) = store.check_installed(&id)? {
        print_installed(&id, inst.dir(), "already installed", as_json);
        return Ok(());
    }
    if let Some(source) = from {
        let dir = unpack_from_source(store, &id, source).await?;
        print_installed(&id, &dir, "installed", as_json);
        return Ok(());
    }
    if let Some(pkg) = local_package(platform) {
        let dir = unpack_file(store, &id, &pkg).await?;
        print_installed(&id, &dir, "installed", as_json);
        return Ok(());
    }
    let dir = download_and_unpack(store, platform, &id).await?;
    print_installed(&id, &dir, "installed", as_json);
    Ok(())
}

/// Source order for local packages (beside `yori`, then developer cache for
/// local builds).
pub(crate) fn local_package(platform: Platform) -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe()
        && let Some(pkg) = beside_yori(&exe, platform)
    {
        return Some(pkg);
    }
    if release::ours().is_none() {
        return local_cache_package(platform);
    }
    None
}

async fn unpack_from_source(store: &Store, id: &str, source: &Path) -> Result<PathBuf> {
    if source == Path::new("-") {
        let store = store.clone();
        let id = id.to_string();
        return tokio::task::spawn_blocking(move || store.install_from_zstd(&id, io::stdin().lock(), true)).await?;
    }
    unpack_file(store, id, source).await
}

pub(crate) async fn unpack_file(store: &Store, id: &str, file: &Path) -> Result<PathBuf> {
    let store = store.clone();
    let id = id.to_string();
    let file = file.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let reader = File::open(&file).with_context(|| format!("opening {}", file.display()))?;
        store.install_from_zstd(&id, reader, true)
    })
    .await?
}

async fn download_and_unpack(store: &Store, platform: Platform, id: &str) -> Result<PathBuf> {
    let version = release::ours().context(
        "no local browser tools package found: run `just browser-tools` for a local build, or pass `--from <file>`",
    )?;
    // Ensure YORI_HOME itself is created 0700 before making subdirs (I6).
    let _ = crate::home::dir()?;
    store.ensure_root()?;
    let scratch = store.root().join(format!(".sums-{}", std::process::id()));
    std::fs::create_dir_all(&scratch)?;
    let res = (async {
        let sums = release::fetch_sums(&Which::Version(version), &scratch, Purpose::Install).await?;
        let pkg_name = platform.package_name();
        let part = store.part_for(id);
        let releases_url = release::releases();
        yori_release::fetch_file_resumable(&releases_url, &sums, &pkg_name, &part).await?;
        let dir = unpack_file(store, id, &part).await?;
        let _ = std::fs::remove_file(&part);
        Ok(dir)
    })
    .await;
    let _ = std::fs::remove_dir_all(&scratch);
    res
}

fn print_installed(id: &str, dir: &Path, status: &str, as_json: bool) {
    if as_json {
        println!("{}", json!({ "status": status, "tools_id": id, "path": dir.display().to_string() }));
    } else {
        println!("browser tools {status}: {}", dir.display());
    }
}

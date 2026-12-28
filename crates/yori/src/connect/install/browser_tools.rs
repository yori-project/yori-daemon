//! Preparing the pinned browser tools on a server during `yori connect`
//! (Design T10h.2, Q5): ask the server's `yori` to fetch them first, and if
//! the server can't reach the release, upload the server's platform package
//! over SSH stdin to `yori browser tools --get --from -`.
//!
//! Non-fatal: failing to prepare the browser tools never fails or undoes a
//! `yori connect` install.

use super::super::Reached;
use super::super::events::Step;
use super::super::remote::probe::Facts;
use crate::release::{self, Purpose};
use anyhow::Result;
use yori_browser_tools::pins::{self, Platform};
use yori_browser_tools::store::local_cache_package;
use yori_net::name::shown_lines as shown;
use yori_release::Which;

/// Plan line describing browser tools preparation, if this server's platform
/// has a pinned browser tools package.
pub(super) fn plan_line(facts: &Facts) -> Option<String> {
    let platform = Platform::parse(&facts.os, &facts.arch).ok()?;
    let _id = pins::wanted_id(platform)?;
    Some(format!(
        "prepare Yori's pinned browser tools (~35 MB, {}) so agents on the server can drive Yori's browser without Node.js",
        platform.package_name()
    ))
}

/// Ensure the server has the pinned browser tools after `yori` is installed
/// (and even when the binary was already the same build).
pub(super) async fn prepare(run: &Reached<'_>, facts: &Facts) {
    let Ok(platform) = Platform::parse(&facts.os, &facts.arch) else { return };
    if pins::wanted_id(platform).is_none() {
        return;
    }
    let dest = run.dest();
    let msg = format!("preparing browser tools on {dest}");
    println!("{msg}");
    run.events.begin(Step::Copy, Some(&msg));

    let fetched = run.session.run("\"$HOME/.local/bin/yori\" browser tools --get", &[]).await;
    if let Ok(out) = &fetched
        && out.ok
    {
        let said = format!("browser tools ready on {dest}");
        println!("{said}");
        run.events.did(Step::Copy, Some(&said));
        return;
    }
    if let Ok(out) = &fetched
        && (out.stderr.contains("glibc 2.28") || out.stderr.contains("musl"))
    {
        let note = format!("browser tools skipped on {dest}: {}", shown(out.stderr.trim()));
        eprintln!("yori: {note}");
        run.events.did(Step::Copy, Some(&note));
        return;
    }

    // Server couldn't fetch directly (e.g., no internet): try sending from this
    // machine's cache or downloading locally and piping over SSH.
    match upload_over_ssh(run, platform).await {
        Ok(()) => {
            let said = format!("uploaded browser tools to {dest} over ssh");
            println!("{said}");
            run.events.did(Step::Copy, Some(&said));
        }
        Err(why) => {
            let note = format!(
                "browser tools weren't installed on {dest} ({}): run `yori browser tools --get` there later",
                shown(&format!("{why:#}"))
            );
            eprintln!("yori: {note}");
            run.events.did(Step::Copy, Some(&note));
        }
    }
}

async fn upload_over_ssh(run: &Reached<'_>, platform: Platform) -> Result<()> {
    let bytes = load_package_bytes(platform).await?;
    let out = run.session.run("\"$HOME/.local/bin/yori\" browser tools --get --from -", &bytes).await?;
    if !out.ok {
        anyhow::bail!("{}", out.stderr.trim());
    }
    Ok(())
}

async fn load_package_bytes(platform: Platform) -> Result<Vec<u8>> {
    if let Some(cached) = local_cache_package(platform) {
        return Ok(tokio::fs::read(&cached).await?);
    }
    let Some(version) = release::ours() else {
        anyhow::bail!("no local {} in ~/.cache/yori/browser-tools/", platform.package_name());
    };
    let home = crate::home::dir()?;
    let store = yori_browser_tools::store::Store::in_home(&home);
    store.ensure_root()?;
    let scratch = make_private_scratch(store.root())?;
    let res = (async {
        let sums = release::fetch_sums(&Which::Version(version), &scratch, Purpose::Install).await?;
        let pkg_name = platform.package_name();
        let file = scratch.join(&pkg_name);
        yori_release::fetch_file_resumable(&release::releases(), &sums, &pkg_name, &file).await?;
        Ok(tokio::fs::read(&file).await?)
    })
    .await;
    let _ = tokio::fs::remove_dir_all(&scratch).await;
    res
}

fn make_private_scratch(root: &std::path::Path) -> Result<std::path::PathBuf> {
    let pid = std::process::id();
    for attempt in 0..64u32 {
        let candidate = root.join(format!(".connect-{pid}-{attempt}"));
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        match builder.create(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    anyhow::bail!("could not create private scratch dir under {}", root.display())
}

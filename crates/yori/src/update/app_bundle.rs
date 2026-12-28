//! `Yori.app` with its own `yori` inside, as the release's disk image
//! holds it (`Yori.app/Contents/MacOS/yori`), and replacing it whole.
//!
//! The app is signed and notarized as one: putting another `yori` in it
//! breaks its signature, and leaves the app itself at the old release. So
//! the new release's app is copied out of its disk image beside the old
//! one, and the two change places in one rename. A running app and daemon
//! keep the files they have open.

use anyhow::{Context as _, Result, bail};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// The app's folder in a disk image.
const BUNDLE: &str = "Yori.app";

/// Where an app's programs are, inside it.
const PROGRAMS: &str = "Contents/MacOS";

/// The app that `exe` is a program of, if it is one's.
pub fn holding(exe: &Path) -> Option<&Path> {
    let programs = exe.parent()?;
    let app = programs.ancestors().nth(2)?;
    (programs.ends_with(PROGRAMS) && app.extension() == Some(OsStr::new("app"))).then_some(app)
}

/// The `yori` inside `app`.
pub fn yori_in(app: &Path) -> PathBuf {
    app.join(PROGRAMS).join("yori")
}

/// Copy the app out of the disk image `image` into `scratch`: where it is.
pub async fn copy_out(image: &Path, scratch: &Path) -> Result<PathBuf> {
    let mounted = scratch.join("image");
    std::fs::create_dir(&mounted).with_context(|| format!("making {}", mounted.display()))?;
    let app = scratch.join(BUNDLE);

    let attach = ["attach", "-readonly", "-nobrowse", "-noautoopen", "-mountpoint"].map(OsStr::new);
    run("hdiutil", attach.into_iter().chain([mounted.as_os_str(), image.as_os_str()])).await?;
    let copied = run("ditto", [mounted.join(BUNDLE).as_os_str(), app.as_os_str()]).await;
    // Whether or not the copy went well: `scratch` can't be removed with
    // the image mounted in it.
    let detached = run("hdiutil", ["detach".as_ref(), "-force".as_ref(), mounted.as_os_str()]).await;
    copied?;
    detached?;

    if !yori_in(&app).is_file() || !app.join(PROGRAMS).join("yori-app").is_file() {
        bail!("the release's disk image has no {BUNDLE} with yori and yori-app in it: nothing was installed");
    }
    Ok(app)
}

/// Run a system `program` to its end, its own words in the error if it fails.
async fn run(program: &str, args: impl IntoIterator<Item = &OsStr>) -> Result<()> {
    let mut command = tokio::process::Command::from(yori_daemon::platform::command::new(program));
    let out = command.args(args).output().await.with_context(|| format!("running {program}"))?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        bail!("{program} failed on the release's disk image: {}: nothing was installed", why.trim());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{holding, yori_in};
    use std::path::Path;

    #[test]
    fn a_yori_inside_an_app_is_told_from_one_in_a_folder() {
        let app = Path::new("/Applications/Yori.app");
        assert_eq!(holding(&yori_in(app)), Some(app));
        for outside in ["/home/sam/.local/bin/yori", "/s/Contents/MacOS/yori", "/s/Yori.app/yori", "/yori"] {
            assert_eq!(holding(Path::new(outside)), None, "{outside}");
        }
    }
}

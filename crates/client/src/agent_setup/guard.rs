//! Both entry points use the same real-install decision as the installer.

use std::{
    env, io,
    path::{Path, PathBuf},
};
use yori_install_folders::{
    INSTALL_FOLDER_DEFAULT,
    check::{Asked, Install, Verdict, check},
    folder::Given,
    real_home::real_home,
};

pub(super) fn real() -> io::Result<PathBuf> {
    let home = env::var_os("HOME").map(PathBuf::from).ok_or_else(refused)?;
    let install = Install {
        home: Given::Set(home.clone()),
        real_home: Some(real_home().ok_or_else(refused)?),
        install_folder: home.join(INSTALL_FOLDER_DEFAULT),
        yori_home: Given::of(env::var_os("YORI_HOME")),
        folders: vec![],
    };
    if install.yori_home == Given::Empty || check(&install, Asked::Decide) != Ok(Verdict::Real) {
        return Err(refused());
    }
    let app = if cfg!(target_os = "macos") {
        home.join("Library/Application Support/Yori")
    } else {
        xdg("XDG_STATE_HOME", home.join(".local/state"))
    };
    let config = xdg("XDG_CONFIG_HOME", home.join(".config"));
    for (name, default) in [("YORI_APP_HOME", app), ("YORI_CONFIG_HOME", config)] {
        if let Some(path) = env::var_os(name)
            && Path::new(&path) != default
        {
            return Err(refused());
        }
    }
    Ok(home)
}

// Resolve links too: a stable-looking command may point into a build tree.
pub(super) fn stable(binary: &Path) -> bool {
    if !binary.is_absolute() || !binary.is_file() {
        return false;
    }
    let Ok(target) = binary.canonicalize() else { return false };
    !target.ancestors().skip(1).any(|dir| {
        dir.ends_with("target/debug")
            || dir.ends_with("target/release")
            || dir.join(".fingerprint").is_dir()
            || dir.join(".rustc_info.json").is_file()
    })
}

fn xdg(name: &str, default: PathBuf) -> PathBuf {
    env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or(default).join("yori")
}

pub(super) fn isolated(home: &Path) -> io::Result<PathBuf> {
    let home = home.canonicalize()?;
    let real = real_home().ok_or_else(refused)?.canonicalize()?;
    if real.starts_with(&home) || home.starts_with(&real) {
        return Err(refused());
    }
    Ok(home)
}

fn refused() -> io::Error {
    io::Error::other("agent setup refused in a scratch home, use the default Yori homes")
}

//! Real-home and stable-binary checks shared by every step that writes
//! outside `YORI_HOME`.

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

pub(crate) fn real() -> io::Result<PathBuf> {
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
pub(crate) fn stable(binary: &Path) -> bool {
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

fn refused() -> io::Error {
    io::Error::other(
        "setup outside YORI_HOME runs only from your real home, with every Yori folder at its default: this is a scratch home",
    )
}

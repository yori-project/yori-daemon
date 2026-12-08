use super::*;
use crate::scratch::Scratch;

#[test]
fn unset_or_empty_is_the_download() {
    assert!(matches!(named(None), Ok(Source::Download)));
    assert!(matches!(named(Some(OsString::new())), Ok(Source::Download)));
}

#[test]
fn a_folder_holding_a_git_folder_is_a_checkout() {
    let scratch = Scratch::new("source-git-folder");
    std::fs::create_dir_all(scratch.path.join(".git")).unwrap();
    let Ok(Source::Checkout(folder)) = named(Some(scratch.path.clone().into())) else { panic!("not a checkout") };
    assert_eq!(folder, scratch.path);
}

#[test]
fn a_folder_holding_a_git_file_is_a_checkout() {
    let scratch = Scratch::new("source-git-file");
    scratch.write(".git", b"gitdir: ../somewhere\n");
    assert!(matches!(named(Some(scratch.path.clone().into())), Ok(Source::Checkout(_))));
}

#[test]
fn any_other_folder_is_a_folder_even_inside_a_repository() {
    let scratch = Scratch::new("source-folder");
    std::fs::create_dir_all(scratch.path.join(".git")).unwrap();
    scratch.write("third_party/ghostty/build.zig", b"");
    let inner = scratch.path.join("third_party/ghostty");
    let Ok(Source::Folder(folder)) = named(Some(inner.clone().into())) else { panic!("not a folder") };
    assert_eq!(folder, inner);
}

#[test]
fn a_relative_path_is_refused() {
    let Err(message) = named(Some("vendor/ghostty".into())) else { panic!("a relative path was taken") };
    assert_eq!(message, "YORI_VT_GHOSTTY is vendor/ghostty, which isn't an absolute path");
}

#[test]
fn a_missing_folder_is_refused() {
    let scratch = Scratch::new("source-missing");
    let Err(message) = named(Some(scratch.path.join("nowhere").into())) else { panic!("a missing folder was taken") };
    assert!(message.ends_with("which isn't a folder"), "{message}");
}

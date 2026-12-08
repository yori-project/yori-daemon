use super::Located;
use std::path::{Path, PathBuf};

/// A scratch folder of this test's own, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        let root = std::env::temp_dir().join(format!("yori-located-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Scratch(root.canonicalize().unwrap())
    }

    fn at(&self, rest: &str) -> PathBuf {
        self.0.join(rest)
    }

    fn folder(&self, rest: &str) -> PathBuf {
        let path = self.at(rest);
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    fn link(&self, name: &str, to: &Path) -> PathBuf {
        let path = self.at(name);
        std::os::unix::fs::symlink(to, &path).unwrap();
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn located(path: &Path) -> Located {
    Located::of(path)
}

#[test]
fn one_folder_written_two_ways_is_the_same() {
    let s = Scratch::new("ways");
    let a = s.folder("a/b");
    let written = format!("{}//a/./b/", s.0.display());
    assert!(located(&a).is_same(&located(Path::new(&written))));
}

#[test]
fn a_link_is_the_folder_it_leads_to() {
    let s = Scratch::new("link");
    let real = s.folder("real/.local/bin");
    let link = s.link("link", &real);
    assert!(located(&link).is_same(&located(&real)));
    assert!(located(&link.join("x")).is_within(&located(&real)));
}

#[test]
fn a_link_then_dot_dot_goes_up_from_where_it_leads() {
    let s = Scratch::new("dotdot");
    let sub = s.folder("real/.local/share/sub");
    let link = s.link("link2", &sub);
    let through = located(&link.join("../x"));
    assert!(through.is_same(&located(&s.at("real/.local/share/x"))));
    assert!(through.is_within(&located(&s.at("real/.local/share"))));
    assert!(!through.is_within(&located(&s.0.join("x"))), "not up from the link itself");
}

#[test]
fn two_paths_through_a_linked_parent_are_one_folder() {
    let s = Scratch::new("parent");
    s.folder("real/.local/bin");
    let local = s.link("local", &s.at("real/.local"));
    assert!(located(&local.join("bin")).is_same(&located(&s.at("real/.local/bin"))));
}

#[test]
fn folders_not_there_yet_compare_as_written_from_their_anchor() {
    let s = Scratch::new("tails");
    let home = located(&s.at("home"));
    let bin = located(&s.at("bin"));
    assert!(!home.is_within(&bin) && !bin.is_within(&home), "neither is there, and they differ");
    assert!(located(&s.at("home/x/../y")).is_same(&located(&s.at("home/y"))));
    assert!(located(&s.at("home/new/deeper")).is_within(&home));
    assert!(!located(&s.at("homes")).is_within(&home), "a part is compared whole");
    assert!(located(&s.at("home")).is_within(&located(&s.0)), "an existing folder holds a tail below it");
}

#[test]
fn a_tail_through_a_link_is_inside_where_the_link_leads() {
    let s = Scratch::new("taillink");
    let share = s.folder("real/.local/share");
    let local = s.link("local", &s.at("real/.local"));
    assert!(located(&local.join("share/new")).is_within(&located(&share)));
}

#[test]
fn holding_is_being_above_and_not_the_same() {
    let s = Scratch::new("holds");
    let home = s.folder("home");
    assert!(located(&s.0).holds(&located(&home)));
    assert!(located(Path::new("/")).holds(&located(&home)));
    assert!(!located(&home).holds(&located(&home)));
    assert!(!located(&home).holds(&located(&s.0)));
}

#[test]
fn a_link_to_a_folder_not_there_yet_is_where_it_leads() {
    let s = Scratch::new("dangling");
    s.folder("real");
    let link = s.link("dl", &s.at("real/.yori/sub"));
    assert!(located(&link).is_within(&located(&s.at("real/.yori"))));
    assert!(located(&link.join("x")).is_same(&located(&s.at("real/.yori/sub/x"))));
    let relative = s.link("rl", Path::new("real/.yori"));
    assert!(located(&relative).is_same(&located(&s.at("real/.yori"))), "relative to the link's folder");
    let chained = s.link("cl", &link);
    assert!(located(&chained).is_same(&located(&s.at("real/.yori/sub"))), "a link to a link not there yet");
}

#[test]
fn a_loop_of_links_ends_the_walk() {
    let s = Scratch::new("loop");
    s.link("a", &s.at("b"));
    s.link("b", &s.at("a"));
    assert!(!located(&s.at("a")).is_same(&located(&s.at("c"))));
}

//! Search settings on a machine, including the paths Git reports itself.

use super::harness::{Conn, Scratch, daemon, isolated, refused};
use yori_daemon::Grant;

fn settings(scratch: &Scratch, text: &str) {
    scratch.write("../yori/config.toml", &format!("[worktrees]\n{text}"));
}

#[test]
fn exclusions_apply_to_git_links_and_removal_even_when_forced() {
    isolated(async {
        let scratch = Scratch::new();
        scratch.repository("projects/api");
        scratch.worktree("projects/api", "Desktop/hidden", "hidden");
        scratch.worktree("projects/api", "elsewhere/visible", "visible");
        settings(&scratch, r#"roots = ["projects"]"#);
        let d = daemon(&scratch).await;
        let mut owner = Conn::connect(&d, Grant::Machine).await;
        let hidden = scratch.at("Desktop/hidden");
        let listed = owner.worktrees().await;
        assert!(listed.worktree(&hidden).is_none());
        assert!(listed.worktree(&scratch.at("elsewhere/visible")).is_some());
        let answer = owner.remove(&hidden, true, true).await;
        assert!(refused(&answer).contains("excluded"));
        assert!(scratch.home().join("Desktop/hidden/.git").exists());
    });
}

#[test]
fn changed_settings_replace_a_fresh_search_on_restart() {
    isolated(async {
        let scratch = Scratch::new();
        for folder in ["Desktop", "projects", "projects/archive", "other"] {
            let main = format!("{folder}/repo");
            scratch.repository(&main);
            scratch.worktree(&main, &format!("{folder}/link"), "topic");
        }
        let paths = |names: &[&str]| names.iter().map(|name| scratch.at(&format!("{name}/repo"))).collect::<Vec<_>>();
        let d = daemon(&scratch).await;
        let first = Conn::connect(&d, Grant::Machine).await.worktrees().await;
        assert_eq!(first.paths(), paths(&["other", "projects/archive", "projects"]));
        drop(d);

        settings(&scratch, "roots = ['Desktop', 'projects']\nexclude = ['projects/archive']");
        let d = daemon(&scratch).await;
        let changed = Conn::connect(&d, Grant::Machine).await.worktrees().await;
        assert_eq!(changed.paths(), paths(&["Desktop", "projects"]));
        drop(d);

        settings(&scratch, "roots = []");
        let d = daemon(&scratch).await;
        assert!(Conn::connect(&d, Grant::Machine).await.worktrees().await.paths().is_empty());
    });
}

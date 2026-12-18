//! A machine's git worktrees as its daemon lists, measures and removes
//! them: what the worktrees tab is drawn from,
//! asked for as the app asks, through the protocol. The tab itself is the
//! app's.
//!
//! Every repository is made in the machine's scratch home, by its owner
//! running git there.

use crate::prelude::*;

/// A repository `src/api` with one commit.
const API: &str =
    "mkdir -p src/api && cd src/api && $G init -q && echo one > README.md && $G add -A && $G commit -q -m first";

fn against(ahead: u32, files_changed: u32, insertions: u32) -> AgainstDefault {
    AgainstDefault { ahead, behind: 0, files_changed, insertions, deletions: 0 }
}

/// S-115: a machine's worktrees tab, opened from the worktrees icon on its row, lists the linked worktrees under its home as cards under their repositories, with ages, counts against main, uncommitted changes and the terminals working there; a new repository's worktree shows after the next search.
#[scenario(id = "S-115", tags = ["fast", "worktrees", "protocol"])]
async fn the_daemon_lists_the_linked_worktrees_under_its_home(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").await?;
    let alice = w.person("alice").owner_on(&studio).await?;
    // Her app asks only a daemon that says it can.
    alice.is_told_the_daemon_can("worktree-sizes")?;

    // A repository deep in her home, and a linked worktree elsewhere in
    // it: one commit ahead of main (2 lines), and a line not committed.
    let links = "$G worktree add -q -b feat/links \"$HOME/folders/links\" && cd \"$HOME/folders/links\" \
                 && printf 'a\\nb\\n' > links.rs && $G add -A && $G commit -q -m links && echo more >> README.md";
    alice.sets_up_repositories(&studio, &format!("{API}\n{links}")).await?;
    let desktop = "cd src/api && $G worktree add -q -b private \"$HOME/Desktop/private\"";
    alice.sets_up_repositories(&studio, desktop).await?;
    alice.sees_no_worktree(&studio, "Desktop/private").await?;
    // A terminal working in the worktree.
    let shell = alice.start(&studio, "links", Program::Shell).await?;

    alice.sees_repository(&studio, "src/api", "main").await?;
    let shows = Shows { branch: "feat/links", compared_with: "main", against: against(1, 2, 3), uncommitted: 1 };
    alice.sees_worktree(&studio, "folders/links", shows).await?;
    alice.sees_terminal_working_in(&studio, &shell, "folders/links").await?;

    // A worktree made in a repository the daemon knows shows at the next
    // ask; a repository made since its search shows after the next one.
    alice.sets_up_repositories(&studio, "cd src/api && $G worktree add -q -b fix \"$HOME/fix\"").await?;
    alice
        .sees_worktree(
            &studio,
            "fix",
            Shows { branch: "fix", compared_with: "main", against: against(0, 0, 0), uncommitted: 0 },
        )
        .await?;
    let web = "mkdir -p work/web && cd work/web && $G init -q && echo w > w && $G add -A && $G commit -q -m web \
               && $G worktree add -q -b site \"$HOME/work/site\"";
    alice.sets_up_repositories(&studio, web).await?;
    alice.sees_repository(&studio, "work/web", "main").await?;
    Ok(())
}

/// S-117: clean up removes a merged worktree and its branch; one with changes or a submodule is refused with git's reason, then removed anyway; an unmerged branch is kept; a main checkout is never listed, offered nor removed.
#[scenario(id = "S-117", tags = ["fast", "worktrees", "protocol"])]
async fn the_daemon_removes_a_linked_worktree_and_never_a_main_checkout(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").await?;
    let alice = w.person("alice").owner_on(&studio).await?;
    // Three worktrees of `src/api`: one merged and clean, one a commit
    // ahead with a change not committed, one with a submodule.
    let lib = "mkdir -p src/lib && cd src/lib && $G init -q && echo lib > lib.rs && $G add -A && $G commit -q -m lib";
    let trees = "for b in done draft vendored; do $G worktree add -q -b $b \"$HOME/trees/$b\"; done";
    let draft =
        "cd \"$HOME/trees/draft\" && echo d > draft.rs && $G add -A && $G commit -q -m draft && echo more >> draft.rs";
    let vendored = "cd \"$HOME/trees/vendored\" \
                    && $G -c protocol.file.allow=always submodule add -q \"$HOME/src/lib\" vendor/lib && $G commit -q -m vendor";
    alice.sets_up_repositories(&studio, &format!("({lib})\n{API}\n{trees}\n{draft}\n{vendored}")).await?;
    alice.sees_repository(&studio, "src/api", "main").await?;

    // Merged and clean: it goes, and its branch with it.
    let with_branch = Removal { force: false, delete_branch: true };
    let done = alice.removes_worktree(&studio, "trees/done", with_branch).await?;
    assert_eq!(done, BranchOutcome::Deleted { branch: "done".into() });
    alice.sees_no_worktree(&studio, "trees/done").await?;

    // Changes not committed: git's reason, and nothing changed; removed
    // anyway, its branch is kept, since main lacks its commit.
    alice.tries_to_remove_worktree(&studio, "trees/draft", with_branch).await?;
    alice.is_refused("contains modified or untracked files").await?;
    let shows = Shows { branch: "draft", compared_with: "main", against: against(1, 1, 2), uncommitted: 1 };
    alice.sees_worktree(&studio, "trees/draft", shows).await?;
    let anyway = Removal { force: true, delete_branch: true };
    let BranchOutcome::Kept { branch, reason } = alice.removes_worktree(&studio, "trees/draft", anyway).await? else {
        anyhow::bail!("draft's branch wasn't kept");
    };
    assert_eq!(branch, "draft");
    assert!(reason.to_lowercase().contains("not fully merged"), "{reason}");
    alice.sees_no_worktree(&studio, "trees/draft").await?;

    // A submodule checked out: refused the same way, then removed anyway.
    alice.tries_to_remove_worktree(&studio, "trees/vendored", Removal::default()).await?;
    alice.is_refused("working trees containing submodules cannot be moved or removed").await?;
    let forced = Removal { force: true, delete_branch: false };
    assert_eq!(alice.removes_worktree(&studio, "trees/vendored", forced).await?, BranchOutcome::NotAsked);
    alice.sees_no_worktree(&studio, "trees/vendored").await?;

    // The main checkout is refused whatever is asked, and stays; with no
    // linked worktree left, nothing of its repository is listed.
    alice.tries_to_remove_worktree(&studio, "src/api", anyway).await?;
    alice.is_refused("is a repository's main checkout: only a linked worktree can be removed").await?;
    alice.sees_no_repository(&studio, "src/api").await?;
    alice.sees_listed(&studio, "src/api", &["README.md"]).await?;
    let branches = "echo \"[$(git -C src/api branch --format='%(refname:short)' | tr '\\n' ' ')]\"";
    let left = alice.runs(&studio, &["sh", "-c", branches]).await?;
    alice.was_shown(&left, "[draft main vendored ]").await?;
    Ok(())
}

/// S-118: a member of a shared session, or a client of a daemon before protocol 35, sees no worktrees icon and is refused both requests.
#[scenario(id = "S-118", tags = ["fast", "worktrees", "protocol"])]
async fn a_member_of_a_shared_session_is_refused_the_worktrees(w: &mut World) -> Result<()> {
    // An editor here, so the machine runs in-process.
    let studio = w.machine("studio").in_process().await?;
    let alice = w.person("alice").owner_on(&studio).await?;
    alice.sets_up_repositories(&studio, &format!("{API}\n$G worktree add -q -b fix \"$HOME/fix\"")).await?;
    let pair = alice.start(&studio, "pair", Program::Shell).await?;
    let kai = w.person("kai").joins(&studio, Role::Editor).await?;
    kai.attach(&pair).await?;

    // The daemon decides both by the grant: an editor of a session there
    // owns no machine.
    kai.tries_to_list_worktrees(&studio).await?;
    kai.is_refused("only an owner of this machine can list worktrees").await?;
    kai.tries_to_remove_worktree(&studio, "fix", Removal { force: true, delete_branch: true }).await?;
    kai.is_refused("only an owner of this machine can remove worktrees").await?;
    // Nothing changed for its owner.
    alice
        .sees_worktree(
            &studio,
            "fix",
            Shows { branch: "fix", compared_with: "main", against: against(0, 0, 0), uncommitted: 0 },
        )
        .await?;
    Ok(())
}

/// S-121: a worktree's size on disk shows after "measuring…", from the daemon's second answer with nothing asked again; a main checkout and a repository without linked worktrees are never listed; the biggest come first.
#[scenario(id = "S-121", tags = ["fast", "worktrees", "protocol"])]
async fn the_daemon_tells_each_worktrees_size_once_it_has_measured_it(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").await?;
    let alice = w.person("alice").owner_on(&studio).await?;
    // `src/api` with two linked worktrees, one holding 2 MB of build
    // output, and `src/web` with none.
    let trees = "for b in big small; do $G worktree add -q -b $b \"$HOME/trees/$b\"; done \
                 && mkdir -p \"$HOME/trees/big/target\" && head -c 2000000 /dev/urandom > \"$HOME/trees/big/target/out\"";
    let web = "mkdir -p src/web && cd src/web && $G init -q && echo w > w && $G add -A && $G commit -q -m web";
    alice.sets_up_repositories(&studio, &format!("({web})\n{API}\n{trees}")).await?;

    // One ask: only the two linked worktrees, at once and unmeasured;
    // then their sizes, unasked.
    let sizes = alice.is_told_sizes_once_measured(&studio, &["trees/big", "trees/small"]).await?;
    let [big, small] = sizes[..] else { anyhow::bail!("not two sizes: {sizes:?}") };
    assert!(big >= 2_000_000 && small < big, "everything in the folder, build output too: {sizes:?}");
    // Never a main checkout, nor a repository with no linked worktree.
    alice.sees_repository(&studio, "src/api", "main").await?;
    alice.sees_no_repository(&studio, "src/web").await?;
    Ok(())
}

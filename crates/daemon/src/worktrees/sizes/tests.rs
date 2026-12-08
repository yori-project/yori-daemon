use super::*;
use crate::worktrees::scratch::Scratch;
use crate::worktrees::size::on_disk;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use tokio::sync::oneshot;
use tokio::time::timeout;

const WAIT: Duration = Duration::from_secs(30);

/// The repository every worktree here is one of.
const API: &str = "/src/api";

fn home_of(scratch: &Scratch) -> Option<PathBuf> {
    Some(scratch.folder("yori/state").parent().unwrap().to_path_buf())
}

fn sizes(scratch: &Scratch) -> Arc<Sizes> {
    Sizes::new(home_of(scratch), Log::stderr())
}

/// The worktree at `folder` in the scratch, made at `made_at`.
fn wanted(scratch: &Scratch, folder: &str, made_at: u64) -> Wanted {
    let folder = scratch.path().join(folder).display().to_string();
    Wanted { folder, made_at: Some(made_at), repository: API.into() }
}

/// An ask that listed [`API`] with `worktrees`.
fn asked(worktrees: &[&Wanted]) -> Asked {
    Asked { repositories: vec![API.into()], worktrees: worktrees.iter().map(|wanted| (*wanted).clone()).collect() }
}

/// What `sizes` tells once `lacking` are measured.
async fn told(sizes: &Arc<Sizes>, lacking: &[&Wanted]) -> BTreeMap<String, u64> {
    let (tell, told) = oneshot::channel();
    let lacking = lacking.iter().map(|wanted| (*wanted).clone()).collect();
    sizes.tell_once_measured(lacking, |measured| async move { drop(tell.send(measured)) });
    timeout(WAIT, told).await.expect("never told").unwrap()
}

/// What is kept in the scratch's state folder.
fn kept_file(scratch: &Scratch) -> String {
    std::fs::read_to_string(scratch.path().join("yori/state/worktree-sizes.json")).unwrap_or_default()
}

#[tokio::test]
async fn an_ask_is_answered_at_once_without_what_isnt_measured_and_told_it_once_it_is() {
    let scratch = Scratch::new();
    scratch.file("home/links/big", &"x".repeat(200_000));
    scratch.file("home/typo/small", "x");
    let (links, typo) = (wanted(&scratch, "home/links", 1), wanted(&scratch, "home/typo", 2));
    let known = sizes(&scratch);
    // Nothing measured yet; a worktree never asked of waits for nothing.
    assert_eq!(known.of(asked(&[&links, &typo])).await.unwrap(), BTreeMap::new());
    assert_eq!(told(&known, &[&wanted(&scratch, "no/worktree", 3)]).await, BTreeMap::new());

    let measured = told(&known, &[&links, &typo]).await;
    assert!(measured[&links.folder] >= 200_000 && measured[&typo.folder] < measured[&links.folder], "{measured:?}");
    // From then on an ask is answered with them.
    assert_eq!(known.of(asked(&[&links, &typo])).await.unwrap(), measured);
}

#[tokio::test]
async fn a_size_is_forgotten_only_when_its_repository_is_listed_without_its_worktree() {
    let scratch = Scratch::new();
    scratch.file("home/links/big", &"x".repeat(50_000));
    scratch.file("home/typo/small", "x");
    let (links, typo) = (wanted(&scratch, "home/links", 1), wanted(&scratch, "home/typo", 2));
    let first = sizes(&scratch);
    first.of(asked(&[&links, &typo])).await.unwrap();
    let measured = told(&first, &[&links, &typo]).await;

    // The next daemon answers from what the last kept. An ask that lists
    // other repositories only (theirs couldn't be read) forgets nothing.
    let next = sizes(&scratch);
    let elsewhere = Asked { repositories: vec!["/src/web".into()], worktrees: Vec::new() };
    assert_eq!(next.of(elsewhere).await.unwrap(), BTreeMap::new());
    assert_eq!(next.of(asked(&[&links, &typo])).await.unwrap(), measured);
    // Their repository listed without `typo`: forgotten, in the file too.
    let only_links = BTreeMap::from([(links.folder.clone(), measured[&links.folder])]);
    assert_eq!(next.of(asked(&[&links])).await.unwrap(), only_links);
    assert!(!kept_file(&scratch).contains(&typo.folder), "{}", kept_file(&scratch));
    assert!(!sizes(&scratch).of(asked(&[&links, &typo])).await.unwrap().contains_key(&typo.folder));
}

#[tokio::test]
async fn a_worktree_made_later_at_the_same_path_has_no_size_until_it_is_measured_itself() {
    let scratch = Scratch::new();
    scratch.file("home/links/big", &"x".repeat(50_000));
    let was = wanted(&scratch, "home/links", 1);
    let known = sizes(&scratch);
    known.of(asked(&[&was])).await.unwrap();
    let big = told(&known, &[&was]).await[&was.folder];
    // Removed and made again, smaller, while this daemon wasn't asked.
    std::fs::remove_file(scratch.path().join("home/links/big")).unwrap();
    let now = wanted(&scratch, "home/links", 2);
    assert_eq!(known.of(asked(&[&now])).await.unwrap(), BTreeMap::new(), "the old one's size isn't its");
    let small = told(&known, &[&now]).await[&now.folder];
    assert!(small < big, "{small} after {big}");
    // Removed through the daemon: forgotten at once, in the file too.
    known.forget(&now.folder).await.unwrap();
    assert_eq!(kept_file(&scratch), "{}");
}

#[tokio::test]
async fn a_size_as_old_as_a_search_may_be_is_told_still_and_measured_again() {
    let scratch = Scratch::new();
    scratch.folder("home/links");
    let links = wanted(&scratch, "home/links", 1);
    let long_ago = now() - 24 * 3600 * 1000;
    let kept =
        format!("{{\"{}\":{{\"made_at\":1,\"repository\":\"{API}\",\"bytes\":7,\"at\":{long_ago}}}}}", links.folder);
    scratch.file("yori/state/worktree-sizes.json", &kept);
    let known = sizes(&scratch);
    let mut ended = known.ended.subscribe();
    assert_eq!(known.of(asked(&[&links])).await.unwrap()[&links.folder], 7, "what was kept, at once");
    timeout(WAIT, ended.wait_for(|ended| *ended > 0)).await.expect("never measured again").unwrap();
    let again = known.of(asked(&[&links])).await.unwrap()[&links.folder];
    assert_ne!(again, 7, "an empty folder's own blocks, measured now");
    // Measured a moment ago: not again.
    assert!(known.known.lock().unwrap().waiting.is_empty());
}

#[tokio::test]
async fn a_kept_file_that_cant_be_read_is_measured_again() {
    let scratch = Scratch::new();
    scratch.folder("home/links");
    let links = wanted(&scratch, "home/links", 1);
    scratch.file("yori/state/worktree-sizes.json", "{ not what was written");
    let known = sizes(&scratch);
    assert_eq!(known.of(asked(&[&links])).await.unwrap(), BTreeMap::new());
    assert!(told(&known, &[&links]).await.contains_key(&links.folder));
}

/// A walk that never ends in a folder called `stuck` until `release`
/// is dropped, counting how often it was started there.
fn sticking(started: Arc<AtomicUsize>) -> (Walk, mpsc::Sender<()>) {
    let (release, held) = mpsc::channel::<()>();
    let held = Mutex::new(held);
    let measure = move |folder: &Path| {
        if folder.ends_with("stuck") {
            started.fetch_add(1, Ordering::SeqCst);
            // Until the test lets go: an error once its sender is dropped.
            let _ = held.lock().unwrap().recv();
        }
        on_disk(folder)
    };
    (Walk { measure: Arc::new(measure), limit: Duration::from_millis(50), ..Walk::real() }, release)
}

#[tokio::test]
async fn a_walk_that_never_ends_is_given_up_on_and_holds_up_nobody() {
    let scratch = Scratch::new();
    scratch.file("home/fine/file", &"x".repeat(10_000));
    let (stuck, fine) = (wanted(&scratch, "home/stuck", 1), wanted(&scratch, "home/fine", 2));
    let started = Arc::new(AtomicUsize::new(0));
    let (walk, release) = sticking(started.clone());
    let known = Sizes::measuring_as(home_of(&scratch), Log::stderr(), walk);
    assert_eq!(known.of(asked(&[&stuck, &fine])).await.unwrap(), BTreeMap::new());
    // Told all the same, once the stuck one's time is up: the one after
    // it measured, the stuck one without a size.
    let measured = told(&known, &[&stuck, &fine]).await;
    assert_eq!(measured.keys().collect::<Vec<_>>(), [&fine.folder]);
    // Kept as not measured, for as long as a size is: asked of again, it
    // isn't walked again, and whoever asks is told at once.
    assert!(
        kept_file(&scratch)
            .contains(&format!("\"{}\":{{\"made_at\":1,\"repository\":\"{API}\",\"bytes\":null", stuck.folder))
    );
    assert_eq!(known.of(asked(&[&stuck, &fine])).await.unwrap(), measured);
    assert_eq!(told(&known, &[&stuck]).await, BTreeMap::new());
    // Even once it is old, while that walk still goes on.
    known.known.lock().unwrap().kept.get_mut(&stuck.folder).unwrap().at = 0;
    known.of(asked(&[&stuck])).await.unwrap();
    assert_eq!(told(&known, &[&stuck]).await, BTreeMap::new());
    assert_eq!(started.load(Ordering::SeqCst), 1, "walked again while its first walk goes on");
    drop(release);
}

#[tokio::test]
async fn what_a_walk_measured_of_a_worktree_removed_or_made_again_meanwhile_is_discarded() {
    let scratch = Scratch::new();
    scratch.folder("home/stuck");
    let was = wanted(&scratch, "home/stuck", 1);
    let started = Arc::new(AtomicUsize::new(0));
    let (walk, release) = sticking(started.clone());
    let known = Sizes::measuring_as(home_of(&scratch), Log::stderr(), Walk { limit: WAIT, ..walk });
    known.of(asked(&[&was])).await.unwrap();
    while started.load(Ordering::SeqCst) == 0 {
        tokio::task::yield_now().await;
    }
    // Removed while it is walked: whoever waited is told at once, with
    // no size, and the walk's result is kept for nothing.
    known.forget(&was.folder).await.unwrap();
    assert_eq!(told(&known, &[&was]).await, BTreeMap::new());
    drop(release);
    let mut ended = known.ended.subscribe();
    timeout(WAIT, ended.wait_for(|_| !known.known.lock().unwrap().measuring)).await.expect("still walking").unwrap();
    assert_eq!(kept_file(&scratch), "{}");
    assert!(known.known.lock().unwrap().kept.is_empty());
}

#[tokio::test]
async fn when_no_thread_can_be_started_the_ask_is_answered_without_sizes_and_nobody_waits() {
    let scratch = Scratch::new();
    scratch.folder("home/links");
    let links = wanted(&scratch, "home/links", 1);
    let no_threads: Walk = Walk { start: |_, _| Err(std::io::Error::other("no threads left")), ..Walk::real() };
    let known = Sizes::measuring_as(home_of(&scratch), Log::stderr(), no_threads);
    assert_eq!(known.of(asked(&[&links])).await.unwrap(), BTreeMap::new());
    assert_eq!(told(&known, &[&links]).await, BTreeMap::new());
    assert!(!known.known.lock().unwrap().measuring);
}

#[tokio::test]
async fn an_asker_gone_is_told_into_nothing_and_no_task_is_kept_for_it() {
    let scratch = Scratch::new();
    scratch.folder("home/links");
    let links = wanted(&scratch, "home/links", 1);
    let known = sizes(&scratch);
    known.of(asked(&[&links])).await.unwrap();
    // Its connection's queue, closed before anything is measured.
    let (out, gone) = tokio::sync::mpsc::channel::<u64>(1);
    drop(gone);
    known.tell_once_measured(vec![links.clone()], |measured| async move {
        let _ = out.send(measured.len() as u64).await;
    });
    told(&known, &[&links]).await;
    // The next to wait finds the gone one's task ended, and lets go of it.
    told(&known, &[&links]).await;
    let telling = known.telling.lock().unwrap();
    assert!(telling.len() <= 2 && telling.iter().filter(|told| !told.is_finished()).count() <= 1, "{}", telling.len());
}

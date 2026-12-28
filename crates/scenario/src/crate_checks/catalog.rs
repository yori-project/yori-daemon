//! Whether an end's section of the scenario catalog (in the doc its
//! [`EndCatalog`] names, such as docs/engineering/scenarios.md) and the
//! end's scenarios agree: every row there of a built milestone has its
//! scenario for each client kind it lists,
//! and every scenario has a row. A scenario's client kinds are those of its
//! tags the end names as kinds (`protocol`, `cli`); its row must be in a built
//! milestone (the catalog only grows through a locked gate, so a scenario for a
//! later milestone, or a row moved to one, is a mistake); and its story (the
//! doc comment) must be the row's story, ignoring case and a final full stop.
//! Each scenario is in the end its tags say it belongs to ([`Holds`]). The
//! end's scenarios that may end as pending (its `MAY_PEND` and `UNBUILT`,
//! [`Waiting`]) are checked against the catalog and the end's roadmap too.

use crate::{Scenario, Waiting};
use std::collections::BTreeSet;
use std::path::Path;

/// Milestones whose catalog rows must all be built (except an end's
/// [`EndCatalog::pending`]).
const BUILT: &[&str] = &[
    "M2", "M3", "M4", "M5b", "M5c", "M5d", "M5e", "M5f", "M5h", "M5i", "M5j", "M5k", "M5l", "M5o", "M5p", "M5q", "M5r",
    "M5w", "M6", "M7a", "M7b", "M7c", "M7d", "M7", "M8a", "M8b", "M8f", "M9a", "M9b", "M9c", "M9d", "M9e", "M9f",
    "M10a", "M10b", "M10c", "M10e", "M10g", "M10h", "M10i",
];

/// Whether `milestone` is one being built, so every catalog row of it
/// must have its scenario: an end's check that each gate it has locked
/// is one asks this.
pub fn is_being_built(milestone: &str) -> bool {
    BUILT.contains(&milestone)
}

/// How an end's roadmap marks a task built.
const BUILT_MARKS: &[&str] = &["**Built", "**Done", "Built (", "Built:"];

/// The docs the catalog is checked against, as text.
pub struct Docs<'a> {
    /// The doc that holds the end's section of the catalog
    /// ([`EndCatalog::catalog`]).
    pub catalog_md: &'a str,
    /// The end's roadmap ([`EndCatalog::roadmap`]), which says which of its
    /// tasks are built.
    pub roadmap_md: &'a str,
}

/// An end's part of the catalog.
pub struct EndCatalog<'a> {
    /// The doc that holds this end's section, by its path from the
    /// repository's root (`docs/engineering/scenarios.md`).
    pub catalog: &'a str,
    /// This end's roadmap, by its path from the repository's root
    /// (`docs/roadmap.md`): it says which of its tasks are built.
    pub roadmap: &'a str,
    /// The heading of this end's section (`### The daemon's scenarios`).
    pub section: &'a str,
    /// The client kinds its rows list, each a scenario's tag (`protocol`,
    /// `cli`).
    pub kinds: &'a [&'a str],
    /// Every scenario this end holds.
    pub scenarios: &'a [&'static Scenario],
    /// Which scenarios belong in this end, by a tag.
    pub holds: Holds<'a>,
    /// Which of its scenarios may wait for a later task.
    pub waiting: Waiting,
    /// Rows of a built milestone that later tasks of that milestone add,
    /// as (id, client kind, task). Each task removes its entries when it
    /// lands; the check fails if an entry stays after its scenario exists.
    /// (A scenario that exists but can't run yet is pending at run time
    /// instead: [`Waiting::may_pend`], `World::needs`.)
    pub pending: &'a [(&'a str, &'a str, &'a str)],
}

/// Which scenarios belong in an end, by a tag (`app`, a client kind): a
/// scenario of the other end is refused, so none sits in the wrong one.
pub enum Holds<'a> {
    /// Only scenarios with this tag.
    Tagged(&'a str),
    /// Only scenarios without this tag.
    NotTagged(&'a str),
}

/// [`disagreements`], with the docs read from the repository at
/// `repository` (the end's [`EndCatalog::catalog`] and
/// [`EndCatalog::roadmap`]): a doc that can't be read is said as one.
pub fn disagreements_in(repository: &Path, end: &EndCatalog) -> Vec<String> {
    let read = |path: &str| std::fs::read_to_string(repository.join(path)).map_err(|e| format!("reading {path}: {e}"));
    match (read(end.catalog), read(end.roadmap)) {
        (Ok(catalog_md), Ok(roadmap_md)) => {
            disagreements(&Docs { catalog_md: &catalog_md, roadmap_md: &roadmap_md }, end)
        }
        (Err(why), _) | (_, Err(why)) => vec![why],
    }
}

/// Every way `end`'s scenarios and its section of the catalog disagree,
/// one line each: none when they agree.
pub fn disagreements(docs: &Docs, end: &EndCatalog) -> Vec<String> {
    let own = match rows_of(docs.catalog_md, end) {
        Ok(own) => own,
        Err(why) => return vec![why],
    };
    let mut problems: Vec<String> = end.scenarios.iter().flat_map(|s| scenario_problems(s, &own, end)).collect();
    problems.extend(unbuilt_rows(&own, end));
    problems.extend(pending_problems(&own, end.pending));
    problems.extend(unbuilt_task_problems(docs.roadmap_md, end));
    problems.extend(may_pend_problems(&own, end.scenarios, end.waiting));
    problems.extend(name_problems(end.scenarios));
    problems.extend(wrong_end_problems(end));
    problems
}

/// Each of `end`'s scenarios that belongs in the other end, by its tags.
fn wrong_end_problems(end: &EndCatalog) -> Vec<String> {
    let misplaced = |s: &Scenario| match end.holds {
        Holds::Tagged(tag) => (!s.tags.contains(&tag)).then(|| format!("isn't tagged `{tag}`")),
        Holds::NotTagged(tag) => s.tags.contains(&tag).then(|| format!("is tagged `{tag}`")),
    };
    end.scenarios
        .iter()
        .filter_map(|s| misplaced(s).map(|why| format!("{} ({}) {why}: it is the other end's scenario", s.id, s.name)))
        .collect()
}

/// A row of the catalog.
struct Row {
    /// `S-026…028` covers 26 to 28.
    first: u32,
    last: u32,
    story: String,
    kinds: Vec<String>,
    milestone: String,
}

impl Row {
    fn covers(&self, id: &str) -> bool {
        number(id).is_some_and(|n| (self.first..=self.last).contains(&n))
    }

    fn is_built(&self) -> bool {
        is_being_built(&self.milestone)
    }
}

/// The rows under `end`'s section heading in `doc`, its catalog, up to
/// the next heading, each listing only `end`'s kinds.
fn rows_of(doc: &str, end: &EndCatalog) -> Result<Vec<Row>, String> {
    let (catalog, heading) = (end.catalog, end.section);
    let section = doc.split(&format!("\n{heading}\n")).nth(1).ok_or(format!("{catalog} has no {heading:?}"))?;
    let section = section.split("\n### ").next().unwrap_or_default().split("\n## ").next().unwrap_or_default();
    let rows: Vec<Row> =
        section.lines().filter(|l| l.starts_with("| S-")).map(|l| row_of(l, end.kinds)).collect::<Result<_, _>>()?;
    if rows.is_empty() {
        return Err(format!("no rows found in {catalog} under {heading:?}"));
    }
    Ok(rows)
}

/// A catalog line: `| S-026…028 | story | protocol, cli | M3 |`, of
/// `known` kinds.
fn row_of(line: &str, known: &[&str]) -> Result<Row, String> {
    let cells: Vec<&str> = line.trim_matches('|').split('|').map(str::trim).collect();
    let [ids, story, kinds, milestone] = cells[..] else {
        return Err(format!("a catalog row has id, story, client kinds and milestone: {line}"));
    };
    let (first, last) = match ids.split_once('…') {
        Some((a, b)) => (number(a), b.parse().ok()),
        None => (number(ids), number(ids)),
    };
    let (Some(first), Some(last)) = (first, last) else { return Err(format!("can't read the id in {line}")) };
    let kinds: Vec<String> = kinds.split(',').map(|k| k.trim().to_string()).collect();
    if let Some(unknown) = kinds.iter().find(|k| !known.contains(&k.as_str())) {
        return Err(format!("unknown client kind {unknown:?} in {line}"));
    }
    Ok(Row { first, last, story: story.to_string(), kinds, milestone: milestone.to_string() })
}

fn number(id: &str) -> Option<u32> {
    id.strip_prefix("S-")?.parse().ok()
}

/// Stories compare without case or a final full stop.
fn same_story(s: &str) -> String {
    s.trim().trim_end_matches('.').to_lowercase()
}

/// Those of `s`'s tags that are among `kinds`.
fn client_kinds<'a>(s: &Scenario, kinds: &'a [&'a str]) -> impl Iterator<Item = &'static str> + 'a {
    s.tags.iter().copied().filter(|t| kinds.contains(t))
}

/// What is wrong with one of `end`'s scenarios: no client kind, no row, a
/// row of a milestone not being built, another story, or a kind its row
/// doesn't list.
fn scenario_problems(s: &Scenario, rows: &[Row], end: &EndCatalog) -> Vec<String> {
    let kinds: Vec<&str> = client_kinds(s, end.kinds).collect();
    let mut problems = Vec::new();
    if kinds.is_empty() {
        problems.push(format!("{} ({}) has no client-kind tag ({})", s.id, s.name, end.kinds.join(", ")));
    }
    let Some(row) = rows.iter().find(|r| r.covers(s.id)) else {
        problems.push(format!("{} ({}) has no row in {}", s.id, s.name, end.catalog));
        return problems;
    };
    if !row.is_built() {
        problems.push(format!(
            "{} ({}) exists, but its catalog row is for {}, not a milestone being built ({})",
            s.id,
            s.name,
            row.milestone,
            BUILT.join(", ")
        ));
    }
    if row.first == row.last && same_story(&row.story) != same_story(s.story) {
        problems.push(format!("{}'s story is {:?} in the code but {:?} in {}", s.id, s.story, row.story, end.catalog));
    }
    for k in kinds.into_iter().filter(|k| !row.kinds.iter().any(|rk| rk == k)) {
        problems.push(format!("{} runs as {k}, but its catalog row lists {}", s.id, row.kinds.join(", ")));
    }
    problems
}

/// Each id and kind a built milestone's row lists with no scenario of
/// `end` (and not in its [`EndCatalog::pending`]), and each pending entry
/// whose scenario exists.
fn unbuilt_rows(rows: &[Row], end: &EndCatalog) -> Vec<String> {
    let built: BTreeSet<(String, &str)> =
        end.scenarios.iter().flat_map(|s| client_kinds(s, end.kinds).map(|k| (s.id.to_string(), k))).collect();
    let mut problems = Vec::new();
    for row in rows.iter().filter(|r| r.is_built()) {
        for id in (row.first..=row.last).map(|n| format!("S-{n:03}")) {
            let kinds = row.kinds.iter().map(String::as_str);
            let has = |k: &str| built.contains(&(id.clone(), k));
            problems.extend(kinds.filter_map(|k| kind_problem(&id, k, has(k), row, end)));
        }
    }
    problems
}

/// Whether `id` as `kind`, in `row` of `end`'s catalog, disagrees with
/// whether it `has` a scenario.
fn kind_problem(id: &str, kind: &str, has: bool, row: &Row, end: &EndCatalog) -> Option<String> {
    let pending = end.pending.iter().find(|(pid, pk, _)| *pid == id && *pk == kind);
    match (has, pending) {
        (false, None) => Some(format!("{id} ({kind}, {}) is in {} but has no scenario", row.milestone, end.catalog)),
        (true, Some((_, _, task))) => Some(format!("{id} ({kind}) exists now: remove it from PENDING ({task})")),
        _ => None,
    }
}

/// Each of an end's `pending` entries no built milestone's row lists.
fn pending_problems(rows: &[Row], pending: &[(&str, &str, &str)]) -> Vec<String> {
    let listed =
        |id: &str, k: &str| rows.iter().any(|r| r.is_built() && r.covers(id) && r.kinds.iter().any(|rk| rk == k));
    pending
        .iter()
        .filter(|(id, k, _)| !listed(id, k))
        .map(|(id, k, task)| format!("PENDING lists {id} ({k}, {task}), but no built milestone's row has it"))
        .collect()
}

/// Each task `end`'s `UNBUILT` lists that its roadmap (`roadmap_md`) has
/// no entry for, or marks built.
fn unbuilt_task_problems(roadmap_md: &str, end: &EndCatalog) -> Vec<String> {
    let roadmap = end.roadmap;
    end.waiting
        .unbuilt
        .iter()
        .filter_map(|(task, what)| match roadmap_entry(roadmap_md, task) {
            None => Some(format!("UNBUILT lists {task} ({what}), which {roadmap} has no entry for")),
            Some(entry) if BUILT_MARKS.iter().any(|m| entry.contains(m)) => {
                Some(format!("UNBUILT lists {task}, but {roadmap} marks it built: take it out of UNBUILT"))
            }
            Some(_) => None,
        })
        .collect()
}

/// The roadmap's entry for `task`: from its `- **<task> ` line to the next entry.
fn roadmap_entry<'a>(roadmap: &'a str, task: &str) -> Option<&'a str> {
    let start = roadmap.find(&format!("- **{task} "))?;
    let rest = &roadmap[start + 2..];
    let end = rest.find("\n- ").map_or(rest.len(), |i| i + 1);
    Some(&rest[..end])
}

/// The end's scenarios that may end as pending (its `MAY_PEND`): each one
/// of its own scenarios, of a built milestone's row, waiting for a task the
/// roadmap names that isn't built yet (its `UNBUILT`), and listed once.
/// Every entry is checked here, whether or not the other end holds a
/// scenario of the same id: each end lists only its own.
fn may_pend_problems(rows: &[Row], scenarios: &[&Scenario], waiting: Waiting) -> Vec<String> {
    let mut problems = Vec::new();
    let mut ids = BTreeSet::new();
    for (id, tasks) in waiting.may_pend {
        if !ids.insert(*id) {
            problems.push(format!("MAY_PEND lists {id} twice"));
        }
        if !scenarios.iter().any(|s| s.id == *id) {
            problems.push(format!("MAY_PEND lists {id}, which isn't a scenario of this end"));
        }
        if !rows.iter().any(|r| r.is_built() && r.covers(id)) {
            problems.push(format!("MAY_PEND lists {id}, which has no row of a milestone being built"));
        }
        if !tasks.iter().any(|t| waiting.unbuilt(t).is_some()) {
            problems.push(format!("MAY_PEND lets {id} wait for {tasks:?}, all built now: take it out"));
        }
    }
    problems
}

/// Each name two scenarios share.
fn name_problems(scenarios: &[&Scenario]) -> Vec<String> {
    let mut names = BTreeSet::new();
    scenarios.iter().filter(|s| !names.insert(s.name)).map(|s| format!("two scenarios are called {}", s.name)).collect()
}

#[cfg(test)]
mod tests;

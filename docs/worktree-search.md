# Choose where Yori looks for Git worktrees

Each machine reads its own `~/.yori/config.toml` when its daemon starts.
Without a `[worktrees]` section, Yori searches your home. It skips the
following folders directly under home.

```toml
[worktrees]
roots = ["."]
exclude = ["Desktop", "Downloads", "Photos", "Pictures", "Music", "Movies", "Videos", "Library"]
```

You can set either list independently. Each list replaces its default.
For example, to search two project folders, including one on your Desktop,
and ignore an archive, use

```toml
[worktrees]
roots = ["projects", "Desktop/code"]
exclude = ["projects/archive"]
```

Paths are literal and relative to your home. Use `.` for the home itself.
An empty roots list turns discovery off. An empty exclusion list lets
Yori search your personal folders too. Exclusions take precedence and
include all descendants. A folder such as `projects/Photos` stays searchable
with the defaults. Avoid absolute paths, `..`, shell variables and globs.
Invalid lists disable discovery and produce a settings warning.

Yori skips hidden folders, symbolic links, other filesystems, `node_modules`
and `target` during discovery. It stops descending at a checkout. Once it
finds a repository, it asks Git for linked worktrees even outside the roots.
Excluded worktrees are omitted from listing, size measurement and cleanup.
The filters govern discovery and worktree selection. Git still uses shared
repository metadata, and a visible worktree's size covers its contents.

Restart the daemon with `yori restart` after editing the file. A changed
search discards the old repository list on the first request. Otherwise
Yori reuses the last search and refreshes it in the background on the
first request after five minutes. New links in a known repository appear
on the next request.

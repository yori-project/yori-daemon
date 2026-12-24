# Selected-shell fixture

The marker-only Rust executable writes its inherited SHELL into its own scratch
Yori home and exits. It does not interpret arguments, execute another program,
read profiles or inspect a daemon's protected environment. The test compiles it
under the worktree target with warnings denied, then starts each world's first
holder only after the restart mode being tested. Add fixture behavior only when
it is necessary to observe the selected-shell contract without host state.

//! The systemd user unit that keeps the daemon running on a Linux server:
//! as this build writes it, and how an update brings one an earlier build
//! wrote to it.

use super::UNIT;

/// How every unit `yori connect` has written begins, whatever followed on
/// that line: an update knows a unit of its own by it.
pub(super) const MARK: &str = "# Written by `yori connect`";

/// The user unit: the daemon at login, and at boot with lingering.
/// `KillMode=process`: stopping the unit stops the daemon, never the
/// holders, whose terminals keep running. `--service`: its service manager
/// started it, so `yori restart` restarts it in place and the unit keeps
/// it as its main process.
pub(super) fn file() -> String {
    format!(
        "{MARK}: this user's Yori daemon.\n\
         [Unit]\n\
         Description=Yori daemon\n\
         \n\
         [Service]\n\
         ExecStart=%h/.local/bin/yori daemon --service\n\
         Restart=on-failure\n\
         KillMode=process\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n"
    )
}

/// The user unit earlier builds wrote: as [`file()`], without `--service`.
pub(super) fn before_service() -> String {
    file().replace(" daemon --service\n", " daemon\n")
}

/// The update's part for the unit, if there is one: one exactly as an
/// earlier bootstrap wrote it, before `--service` or after, its first line
/// read only as far as [`MARK`] (so an earlier build's wording counts too),
/// is written again as [`file()`]; one edited since has only its
/// `ExecStart` line changed, and only if that line is still the one the
/// bootstrap wrote; anyone else's is left alone. The user manager is
/// reloaded (`daemon-reload`, which restarts nothing) if it changed.
pub(super) fn update_script() -> String {
    format!(
        r#"f="$HOME/.config/systemd/user/{UNIT}"
if [ -f "$f" ]; then
  changed=""
  cat > "$f.yori-connect" <<'YORI_UNIT'
{}YORI_UNIT
  cat > "$f.yori-old" <<'YORI_UNIT'
{}YORI_UNIT
  tail -n +2 "$f.yori-connect" > "$f.yori-now"
  if cmp -s "$f.yori-connect" "$f"; then
    :
  elif [ "$(head -n 1 "$f" | cut -c1-{})" = '{MARK}' ] && {{ tail -n +2 "$f" | cmp -s - "$f.yori-old" || tail -n +2 "$f" | cmp -s - "$f.yori-now"; }}; then
    mv -f "$f.yori-connect" "$f" && changed=1
  elif grep -qx 'ExecStart=%h/.local/bin/yori daemon' "$f"; then
    sed 's|^ExecStart=%h/.local/bin/yori daemon$|ExecStart=%h/.local/bin/yori daemon --service|' "$f" > "$f.yori-connect" && mv -f "$f.yori-connect" "$f" && changed=1
  fi
  rm -f "$f.yori-old" "$f.yori-now" "$f.yori-connect"
  if [ -n "$changed" ]; then systemctl --user daemon-reload; fi
fi
"#,
        file(),
        after_first_line(&before_service()),
        MARK.len()
    )
}

/// `unit` after its first line.
fn after_first_line(unit: &str) -> &str {
    unit.split_once('\n').map_or("", |(_, rest)| rest)
}

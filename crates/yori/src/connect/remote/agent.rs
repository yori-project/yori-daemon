//! The launch agent that keeps the daemon running on a macOS server: as
//! this build writes it, and how an update brings one an earlier build
//! wrote to it.

use super::AGENT;

/// The launch agent, for a macOS server. `$HOME` is filled in there.
pub(super) fn file() -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n\
         <key>Label</key><string>{AGENT}</string>\n\
         <key>ProgramArguments</key><array><string>$HOME/.local/bin/yori</string><string>daemon</string><string>--service</string></array>\n\
         <key>RunAtLoad</key><true/>\n\
         <key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>\n\
         </dict>\n</plist>\n"
    )
}

/// The launch agent earlier builds wrote: as [`file()`], without
/// `--service`.
pub(super) fn before_service() -> String {
    file().replace("<string>daemon</string><string>--service</string>", "<string>daemon</string>")
}

/// The update's part for the agent, if there is one: one exactly as an
/// earlier bootstrap wrote it is written again as [`file()`]; one edited
/// since has only its `ProgramArguments` line changed, and only if that
/// line is still the one the bootstrap wrote; anyone else's is left alone.
/// launchd reads it again when it next loads it, at the next login:
/// reloading it now would stop the daemon it runs without a handover, or,
/// once that daemon has handed over, start one that finds the home taken
/// and is started again and again.
pub(super) fn update_script() -> String {
    format!(
        r#"f="$HOME/Library/LaunchAgents/{AGENT}.plist"
if [ -f "$f" ]; then
  cat > "$f.yori-old" <<YORI_AGENT
{}YORI_AGENT
  if cmp -s "$f.yori-old" "$f"; then
    cat > "$f.yori-connect" <<YORI_AGENT
{}YORI_AGENT
    mv -f "$f.yori-connect" "$f"
  elif grep -qF "<string>$HOME/.local/bin/yori</string><string>daemon</string></array>" "$f"; then
    sed 's|<string>daemon</string></array>|<string>daemon</string><string>--service</string></array>|' "$f" > "$f.yori-connect" && mv -f "$f.yori-connect" "$f"
  fi
  rm -f "$f.yori-old" "$f.yori-connect"
fi
"#,
        before_service(),
        file()
    )
}

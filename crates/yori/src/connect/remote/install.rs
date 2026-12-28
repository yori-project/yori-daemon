//! Putting the binary in place there: uploaded or fetched beside where it
//! goes, checked, then moved over `~/.local/bin/yori`; and the folders the
//! bootstrap made, written down so removing Yori removes exactly those.

/// The upload's fixed command line: the binary arrives on stdin, private
/// until it is checked, beside where it goes. `tag` is a safe word.
pub fn upload_command(tag: &str) -> String {
    format!("sh -c 'umask 077 && mkdir -p \"$HOME/.local/bin\" && cat > \"$HOME/.local/bin/.yori-connect-{tag}.part\"'")
}

/// Fetch a release's build (`$2`, its address) on the server into where
/// an upload goes (`$1`, the tag), private until [`INSTALL`] checks it.
pub const FETCH: &str = r#"set -u
umask 077
mkdir -p "$HOME/.local/bin"
t="$HOME/.local/bin/.yori-connect-$1.part"
if command -v curl >/dev/null 2>&1; then
  curl --fail --silent --show-error --location --max-time 300 --output "$t" "$2"
else
  wget --quiet --timeout 300 --output-document "$t" "$2"
fi || { rm -f "$t"; echo "fetching $2 there failed: nothing was installed" >&2; exit 5; }
"#;

/// Check the copy's SHA-256 (`$2`), refuse it on a mismatch (and remove
/// it), then: with `$3 = check`, ask the running daemon whether it would
/// hand over to it (an older build is refused), and only then
/// rename it over `~/.local/bin/yori`. Writes down the folders it made.
pub const INSTALL: &str = r#"set -u
t="$HOME/.local/bin/.yori-connect-$1.part"
h=$(if command -v sha256sum >/dev/null 2>&1; then sha256sum "$t"; else shasum -a 256 "$t"; fi 2>/dev/null | cut -d " " -f 1)
if [ "$h" != "$2" ]; then
  rm -f "$t"
  echo "the copy that arrived has SHA-256 ${h:-unknown}, not $2: nothing was installed" >&2
  exit 3
fi
chmod 755 "$t"
if [ "$3" = check ]; then
  if ! said=$("$t" restart --check 2>&1); then
    rm -f "$t"
    echo "$said" >&2
    exit 4
  fi
fi
d="$HOME/.local/bin/yori"
if [ -L "$d" ] && [ "$(readlink "$d" 2>/dev/null)" != "$HOME/.yori/bin/yori" ]; then
  rm -f "$t"
  echo "~/.local/bin/yori there is a symbolic link or not a file: nothing was installed" >&2
  exit 6
elif [ ! -L "$d" ] && [ -e "$d" ] && [ ! -f "$d" ]; then
  rm -f "$t"
  echo "~/.local/bin/yori there is a symbolic link or not a file: nothing was installed" >&2
  exit 6
fi
mv -f "$t" "$d"
"#;

/// Write down the folders the bootstrap made (`$@`), in `~/.yori`, which
/// the daemon has made by now.
pub const REMEMBER: &str = r#"set -u
umask 077
mkdir -p "$HOME/.yori"
for d in "$@"; do echo "$d"; done >> "$HOME/.yori/connect-made"
"#;

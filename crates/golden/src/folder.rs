//! A folder of golden files: each a name and the bytes a build encoded.

use std::fmt::Debug;
use std::path::PathBuf;

/// The variable that makes [`GoldenFolder::check`] write rather than
/// compare: `YORI_GOLDEN=write`.
const WRITE_VARIABLE: &str = "YORI_GOLDEN";

/// A folder of golden files, such as a crate's `golden/0.1.1`.
pub struct GoldenFolder {
    dir: PathBuf,
}

impl GoldenFolder {
    pub fn new(dir: impl Into<PathBuf>) -> GoldenFolder {
        GoldenFolder { dir: dir.into() }
    }

    /// Fail unless the file `name` holds exactly `bytes`; with
    /// `YORI_GOLDEN=write` in the environment, write them there instead.
    /// Only a build whose encoding is the release's may write: the files
    /// are that release's bytes from then on.
    pub fn check(&self, name: &str, bytes: &[u8]) {
        if writing() {
            return self.write(name, bytes);
        }
        let kept = self.read(name);
        if kept != bytes {
            panic!("{} differs from its golden bytes: {}", self.dir.join(name).display(), difference(&kept, bytes));
        }
    }

    /// As [`check`](Self::check), for bytes drawn anew each time (keys a
    /// library makes at random), which no two runs make alike: written
    /// with `YORI_GOLDEN=write`, else their `layout` (what any two of them
    /// share, such as their length) must be the golden file's.
    pub fn check_layout<L: PartialEq + Debug>(&self, name: &str, bytes: &[u8], layout: impl Fn(&[u8]) -> L) {
        if writing() {
            return self.write(name, bytes);
        }
        let kept = self.read(name);
        assert_eq!(layout(bytes), layout(&kept), "{} is laid out otherwise", self.dir.join(name).display());
    }

    /// Whole or not at all: a test that reads the file while another
    /// writes it never sees part of it.
    fn write(&self, name: &str, bytes: &[u8]) {
        let path = self.dir.join(name);
        let dir = path.parent().unwrap_or(&self.dir);
        std::fs::create_dir_all(dir).unwrap_or_else(|e| panic!("making {}: {e}", dir.display()));
        let written = path.with_extension(format!("writing-{}", std::process::id()));
        std::fs::write(&written, bytes).unwrap_or_else(|e| panic!("writing {}: {e}", written.display()));
        std::fs::rename(&written, &path).unwrap_or_else(|e| panic!("writing {}: {e}", path.display()));
    }

    /// Whether the golden file `name` is there.
    pub fn has(&self, name: &str) -> bool {
        self.dir.join(name).exists()
    }

    /// The bytes of the golden file `name`.
    pub fn read(&self, name: &str) -> Vec<u8> {
        let path = self.dir.join(name);
        std::fs::read(&path).unwrap_or_else(|e| {
            panic!("reading {}: {e} (`{WRITE_VARIABLE}=write` writes it, from a build of the release)", path.display())
        })
    }

    /// The names of the files in the folder `sub` of this one, sorted.
    pub fn names(&self, sub: &str) -> Vec<String> {
        let dir = self.dir.join(sub);
        let entries = std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("listing {}: {e}", dir.display()));
        let mut names: Vec<String> =
            entries.map(|e| format!("{sub}/{}", e.expect("a folder entry").file_name().to_string_lossy())).collect();
        names.sort();
        names
    }
}

/// Whether the tests write the golden files rather than compare.
fn writing() -> bool {
    std::env::var(WRITE_VARIABLE).is_ok_and(|v| v == "write")
}

/// Where `kept` and `made` first differ, for a failure's words.
fn difference(kept: &[u8], made: &[u8]) -> String {
    let at = kept.iter().zip(made).position(|(a, b)| a != b).unwrap_or(kept.len().min(made.len()));
    format!("{} bytes kept, {} made, first different at byte {at}", kept.len(), made.len())
}

use super::parse::unquote;
use super::*;

/// Recorded from git 2.53 (`diff -M --full-index`), staged: a binary
/// file and a pure rename; then not staged: a name with a space (git
/// ends it with a tab) and a line added.
const STAGED: &str = "diff --git a/bin.dat b/bin.dat
index 8352675d67aed6625ece79af41c27fdb4ee2e867..a903574af00b573ad9bdb2bccf8d93ed00c675de 100644
Binary files a/bin.dat and b/bin.dat differ
diff --git a/old.txt b/renamed.txt
similarity index 100%
rename from old.txt
rename to renamed.txt
";
const UNSTAGED: &str = "diff --git a/a b.md b/a b.md
index 587be6b4c3f93f93c489c0111bba5596147a26cb..b77b4eb1d946f923f61785536da9ca5af6909f06 100644
--- a/a b.md\t
+++ b/a b.md\t
@@ -1 +1,2 @@
 x
+y
diff --git a/notes.txt b/notes.txt
index 4cb29ea38f70d7c61b2a3a25b02e3bdf44905402..baeaca5a3415d7381c4ce550ffbd91bba60a3641 100644
--- a/notes.txt
+++ b/notes.txt
@@ -1,3 +1,4 @@ fn notes()
 one
 two
-three
+three!
+x
\\ No newline at end of file
";
const NEW: &str = "diff --git a/new.txt b/new.txt
new file mode 100644
index 0000000000000000000000000000000000000000..3e757656cf36eca53338e520d134963a44f793f8
--- /dev/null
+++ b/new.txt
@@ -0,0 +1 @@
+new
";

#[test]
fn a_recorded_patch_gives_each_file_its_change_ids_and_hunks() {
    let staged = parse(STAGED);
    assert_eq!(staged.len(), 2);
    assert_eq!((staged[0].path.as_str(), staged[0].change, staged[0].binary), ("bin.dat", Change::Modified, true));
    assert!(staged[0].hunks.is_empty());
    assert_eq!(staged[0].new_id.as_deref(), Some("a903574af00b573ad9bdb2bccf8d93ed00c675de"));
    assert_eq!((staged[1].path.as_str(), staged[1].from.as_deref()), ("renamed.txt", Some("old.txt")));
    assert_eq!(staged[1].change, Change::Renamed);

    let unstaged = parse(UNSTAGED);
    assert_eq!(unstaged.len(), 2);
    assert_eq!(unstaged[0].path, "a b.md", "a name with a space, without git's tab");
    assert_eq!(unstaged[0].from, None);
    assert_eq!(unstaged[0].hunks[0].header(), "@@ -1 +1,2 @@");
    assert_eq!(unstaged[0].counts(), (1, 0));
    let notes = &unstaged[1];
    assert_eq!(notes.mode.as_deref(), Some("100644"));
    let h = &notes.hunks[0];
    assert_eq!((h.old_start, h.old_len, h.new_start, h.new_len), (1, 3, 1, 4));
    assert_eq!(h.section, "fn notes()");
    assert_eq!(h.lines.len(), 5);
    assert_eq!(h.lines[2], Line { kind: LineKind::Removed, text: "three".into(), no_newline: false, raw: None });
    assert!(h.lines[4].no_newline);
    assert_eq!(notes.counts(), (2, 1));

    let new = parse(NEW);
    assert_eq!((new[0].path.as_str(), new[0].change), ("new.txt", Change::New));
    assert_eq!(new[0].old_id.as_deref(), Some("0000000000000000000000000000000000000000"));
}

/// A hunk's patch, as text (these are all UTF-8).
fn patch(file: &FileDiff, index: usize) -> Option<String> {
    hunk_patch(file, index).map(|p| String::from_utf8(p).unwrap())
}

#[test]
fn a_line_that_isnt_utf_8_is_shown_replaced_and_its_patch_keeps_its_bytes() {
    // Latin-1: `café` and `naïve`, as git writes them.
    let mut text = b"diff --git a/l1.txt b/l1.txt\nindex 1..2 100644\n--- a/l1.txt\n+++ b/l1.txt\n".to_vec();
    text.extend_from_slice(b"@@ -1 +1,2 @@\n caf\xe9\n+na\xefve\n");
    let f = parse(&text);
    let lines = &f[0].hunks[0].lines;
    assert_eq!((lines[0].text.as_str(), lines[0].bytes()), ("caf\u{fffd}", &b"caf\xe9"[..]));
    assert_eq!(lines[1].raw.as_deref(), Some(&b"na\xefve"[..]));
    let p = hunk_patch(&f[0], 0).unwrap();
    assert!(p.ends_with(b"@@ -1 +1,2 @@\n caf\xe9\n+na\xefve\n"), "{}", String::from_utf8_lossy(&p));
    // A UTF-8 line keeps no second copy.
    assert_eq!(parse(NEW)[0].hunks[0].lines[0].raw, None);
}

#[test]
fn a_hunk_s_patch_is_the_header_git_would_write_and_the_hunk_as_it_came() {
    let unstaged = parse(UNSTAGED);
    assert_eq!(
        patch(&unstaged[1], 0).unwrap(),
        "diff --git a/notes.txt b/notes.txt\n--- a/notes.txt\n+++ b/notes.txt\n@@ -1,3 +1,4 @@ fn notes()\n one\n two\n-three\n+three!\n+x\n\\ No newline at end of file\n"
    );
    assert!(patch(&unstaged[1], 1).is_none());
    let new = parse(NEW);
    assert_eq!(
        patch(&new[0], 0).unwrap(),
        "diff --git a/new.txt b/new.txt\nnew file mode 100644\n--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1 @@\n+new\n"
    );
    // A rename's hunk changes its new name only.
    let renamed = parse(
        "diff --git a/old.txt b/new.txt\nsimilarity index 80%\nrename from old.txt\nrename to new.txt\nindex 1..2 100644\n--- a/old.txt\n+++ b/new.txt\n@@ -1 +1 @@\n-a\n+b\n",
    );
    assert_eq!((renamed[0].change, renamed[0].from.as_deref()), (Change::Renamed, Some("old.txt")));
    assert!(patch(&renamed[0], 0).unwrap().starts_with("diff --git a/new.txt b/new.txt\n--- a/new.txt\n"));
}

#[test]
fn unusual_names_are_read_and_written_quoted() {
    let text = "diff --git \"a/t\\tab.txt\" \"b/t\\tab.txt\"\nnew file mode 100644\nindex 0..1\n--- /dev/null\n+++ \"b/t\\tab.txt\"\n@@ -0,0 +1 @@\n+q\n";
    let f = parse(text);
    assert_eq!(f[0].path, "t\tab.txt");
    assert_eq!(quote("t\tab.txt"), "\"t\\tab.txt\"");
    assert_eq!(quote("plain name.rs"), "plain name.rs");
    assert_eq!(unquote("\"caf\\303\\251\""), "café");
    assert!(patch(&f[0], 0).unwrap().contains("+++ \"b/t\\tab.txt\"\n"));
}

#[test]
fn a_cut_or_broken_patch_keeps_what_came_and_never_panics() {
    let cut = &UNSTAGED[..UNSTAGED.len() - 40];
    let f = parse(cut);
    assert_eq!(f.len(), 2);
    assert!(f[1].hunks[0].lines.len() < 5);
    for junk in ["", "@@", "diff --git", "@@ -x +y @@\n+a", "diff --git a/x b/x\n@@ -1,2 +1 @@\n", "\u{0}\u{1}"] {
        let _ = parse(junk);
    }
    // A line that looks like a header inside a hunk is still its line.
    let tricky = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n-diff --git a/y b/y\n+--- a/z\n c\n";
    let f = parse(tricky);
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].hunks[0].lines.len(), 3);
}

#[test]
fn every_header_line_git_writes_is_read() {
    let copied = parse(
        "diff --git a/a.txt b/c.txt\nsimilarity index 100%\ncopy from a.txt\ncopy to c.txt\n\
         diff --git a/gone.txt b/gone.txt\ndeleted file mode 100755\nindex 1..0\n--- a/gone.txt\n+++ /dev/null\n@@ -1 +0,0 @@\n-x\n\
         diff --git a/run.sh b/run.sh\nold mode 100644\nnew mode 100755\n\
         diff --git a/img.png b/img.png\nindex 1..2\nGIT binary patch\nliteral 0\n",
    );
    assert_eq!(copied.len(), 4);
    assert_eq!((copied[0].path.as_str(), copied[0].from.as_deref()), ("c.txt", Some("a.txt")));
    assert_eq!(copied[0].change, Change::Copied);
    assert_eq!((copied[1].path.as_str(), copied[1].change), ("gone.txt", Change::Deleted));
    assert_eq!((copied[1].mode.as_deref(), copied[1].from.as_deref()), (Some("100755"), None));
    assert_eq!((copied[1].old_id.as_deref(), copied[1].new_id.as_deref()), (Some("1"), Some("0")));
    assert_eq!(copied[1].counts(), (0, 1));
    assert_eq!((copied[2].change, copied[2].mode.as_deref()), (Change::Modified, Some("100755")));
    assert!(copied[3].binary && copied[3].hunks.is_empty());
}

#[test]
fn a_header_line_names_its_files_however_git_wrote_them() {
    // Two names with spaces, unlike each other: split at the last ` b/`.
    let f = parse("diff --git a/my notes.txt b/our notes.txt\nsimilarity index 90%\n");
    assert_eq!((f[0].path.as_str(), f[0].from.as_deref()), ("our notes.txt", None), "a plain change has no other side");
    let f = parse("diff --git a/x y b/x y\n");
    assert_eq!(f[0].path, "x y", "both halves the same");
    let f = parse("diff --git a/ab b/cd\n");
    assert_eq!(f[0].path, "cd", "halves of one length but unlike: split at ` b/`");
    let f = parse("diff --git a/x b/y b/x b/y\n");
    assert_eq!(f[0].path, "x b/y", "a name with ` b/` in it, the same both sides");
    let f = parse("diff --git \"a/q\\\"uote\" \"b/q\\\"uote\"\n");
    assert_eq!(f[0].path, "q\"uote", "an escaped quote doesn't end a quoted name");
    assert!(parse("diff --git \"a/never closed\n").is_empty());
    assert!(parse("diff --git nothing to split\n").is_empty());
    // A line no hunk has (not ` `, `-`, `+` or `\`) ends the hunk; an empty one is context.
    let f = parse("diff --git a/x b/x\n@@ -1,3 +1,3 @@\n a\n\n?junk\n b\n");
    assert_eq!(f[0].hunks[0].lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(), ["a", ""]);
}

#[test]
fn every_character_git_quotes_is_written_and_read_back() {
    let name = "q\"b\\n\nt\tr\r\u{1}é";
    let quoted = quote(name);
    assert_eq!(quoted, "\"q\\\"b\\\\n\\nt\\tr\\r\\001é\"");
    assert_eq!(unquote(&quoted), name);
    assert_eq!(unquote("\"\\a\\b\\f\\v\\q\\7x\\\""), "\u{7}\u{8}\u{c}\u{b}q\u{7}x\\");
    assert_eq!(unquote("not quoted \\t"), "not quoted \\t");
}

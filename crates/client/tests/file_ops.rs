//! Integration tests for M5w `file-ops`: create, folder, rename, delete,
//! unbounded reads (> 8 MiB), no-clobber uploads, and older-daemon gating.

use crate::support::Machine;
use bytes::Bytes;
use yori_client::{Error, Feature};

#[tokio::test]
async fn owner_creates_renames_deletes_and_reads_large_files_without_cap() {
    let m = Machine::new();
    let app = m.connect("app").await;
    let old = m.connect_as_0_1_1("old").await;
    assert!(app.can(Feature::FileOps));
    assert!(!old.can(Feature::FileOps));

    // Older daemon refuses before sending.
    let why = old.create_file("nope.txt").await.unwrap_err().to_string();
    assert!(why.contains(yori_proto::capability::FILE_OPS_SINCE), "{why}");

    // Create folder and file, verify AlreadyExists on duplicates.
    let folder = app.create_folder("proj", false).await.unwrap();
    assert!(folder.ends_with("proj"));
    assert!(matches!(app.create_folder("proj", false).await, Err(Error::AlreadyExists(_))));

    let created = app.create_file("proj/notes.md").await.unwrap();
    assert_eq!(created.size, 0);
    assert!(matches!(app.create_file("proj/notes.md").await, Err(Error::AlreadyExists(_))));

    // Rename file without clobbering.
    app.create_file("proj/keep.md").await.unwrap();
    assert!(matches!(app.rename_path("proj/notes.md", "proj/keep.md").await, Err(Error::AlreadyExists(_))));
    let moved = app.rename_path("proj/notes.md", "proj/readme.md").await.unwrap();
    assert!(moved.ends_with("proj/readme.md"));

    // No-clobber upload past legacy 8 MiB MAX_WRITE + full read past legacy 8 MiB MAX_READ.
    let big_size = (yori_client::files::MAX_READ as usize) + 64 * 1024;
    let payload = Bytes::from(vec![0x5Au8; big_size]);
    assert!(matches!(app.write_file_create_new("proj/readme.md", payload.clone()).await, Err(Error::AlreadyExists(_))));
    let written = app.write_file_create_new("proj/big.bin", payload.clone()).await.unwrap();
    assert_eq!(written.size, big_size as u64);

    let full = app.read_file_full("proj/big.bin").await.unwrap();
    assert!(!full.cut);
    assert_eq!(full.bytes.len(), big_size);
    assert_eq!(full.size, big_size as u64);

    // Legacy read_file still honours MAX_READ.
    let capped = app.read_file("proj/big.bin").await.unwrap();
    assert!(capped.cut);
    assert_eq!(capped.bytes.len() as u64, yori_client::files::MAX_READ);

    // Non-recursive delete on non-empty folder returns NotEmpty; recursive deletes it.
    assert!(matches!(app.delete_path("proj", false).await, Err(Error::NotEmpty(_))));
    app.delete_path("proj", true).await.unwrap();
    assert!(matches!(app.list_folder("proj").await, Err(Error::NotThere(_))));
}

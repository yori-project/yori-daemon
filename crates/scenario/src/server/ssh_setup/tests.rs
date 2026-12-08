//! Tests of the run's own ssh: it reads only the run's config.

use super::*;

#[test]
fn the_runs_ssh_reads_only_its_own_config() {
    let root = tempdir();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let mut setup = rt.block_on(SshSetup::make(&root)).unwrap();
    rt.block_on(setup.add("studio", "127.0.0.1:2222".parse().unwrap())).unwrap();
    let wrapper = std::fs::read_to_string(SshSetup::wrapper(&root)).unwrap();
    assert!(wrapper.contains(&format!("-F {}/ssh/config", root.display())), "{wrapper}");
    let config = std::fs::read_to_string(root.join("ssh/config")).unwrap();
    for line in [
        "Host studio\n  HostName 127.0.0.1\n  Port 2222",
        "IdentitiesOnly yes",
        "IdentityAgent none",
        "ForwardAgent no",
        "GlobalKnownHostsFile /dev/null",
        "StrictHostKeyChecking ask",
        "ProxyCommand none",
    ] {
        assert!(config.contains(line), "{line:?} missing from\n{config}");
    }
    assert!(config.contains(&format!("UserKnownHostsFile {}/ssh/known_hosts", root.display())));
    assert!(!config.contains("~/.ssh") && !config.contains("StrictHostKeyChecking no"), "{config}");
    let _ = std::fs::remove_dir_all(&root);
}

fn tempdir() -> PathBuf {
    let mut bytes = b"/tmp/yori-ssh-XXXXXX\0".to_vec();
    // SAFETY: a writable NUL-terminated template that outlives the call.
    let made = unsafe { libc::mkdtemp(bytes.as_mut_ptr().cast()) };
    assert!(!made.is_null());
    bytes.pop();
    PathBuf::from(String::from_utf8(bytes).unwrap())
}

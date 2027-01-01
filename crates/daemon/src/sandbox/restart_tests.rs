//! Unit tests verifying sandbox restart preflights base-image verification
//! and host-key retirement compatibility before stopping a running VM.

use crate::{Config, Daemon, Launch};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use yori_net::DeviceKey;
use yori_sandbox::{
    BaseImageLayout, CloneOutcome, CloneTarget, HostIdentity, RecipeKind, SandboxConfig, SandboxError, SandboxProvider,
    SandboxStatus,
};

struct StubImageProvider {
    stop_called: Arc<AtomicBool>,
    image: Result<Option<BaseImageLayout>, String>,
}

impl SandboxProvider for StubImageProvider {
    fn recipe(&self) -> RecipeKind {
        RecipeKind::MacOsVirtualization
    }
    fn is_supported(&self) -> bool {
        true
    }
    fn status(&self) -> SandboxStatus {
        SandboxStatus::off()
    }
    fn preflight_start(&self, _config: &SandboxConfig) -> Result<(), SandboxError> {
        Ok(())
    }
    fn ensure_base_image_with_progress(
        &self,
        _on_progress: &mut dyn FnMut(yori_sandbox::SandboxProgress),
    ) -> Result<Option<BaseImageLayout>, SandboxError> {
        self.image.clone().map_err(SandboxError::ImageCorrupt)
    }
    fn start(&self, _config: &SandboxConfig, _host: &HostIdentity) -> Result<SandboxStatus, SandboxError> {
        unreachable!()
    }
    fn stop(&self) -> Result<SandboxStatus, SandboxError> {
        self.stop_called.store(true, Ordering::SeqCst);
        Ok(SandboxStatus::off())
    }
    fn reset(&self) -> Result<SandboxStatus, SandboxError> {
        unreachable!()
    }
    fn repair_base_image(&self) -> Result<SandboxStatus, SandboxError> {
        unreachable!()
    }
    fn clone_project(&self, _: &std::path::Path, _: &str, _: &CloneTarget) -> Result<CloneOutcome, SandboxError> {
        unreachable!()
    }
}

#[tokio::test]
async fn restart_fails_before_stopping_vm_when_base_image_verification_fails() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-restart-img-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("sandbox")).unwrap();
    let cfg_path = root.join("sandbox/config.toml");
    std::fs::write(&cfg_path, "enabled = true\nnetwork = \"offline\"\n").unwrap();
    let mut cfg = Config::new(Some(root.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    let stop_called = Arc::new(AtomicBool::new(false));
    let paths = yori_sandbox::SandboxPaths::for_daemon(root.clone(), None, None, Some(root.clone()), None);
    let provider = StubImageProvider { stop_called: stop_called.clone(), image: Err("digest mismatch".into()) };
    daemon.sandbox.state.lock().unwrap().manager =
        Some(Arc::new(yori_sandbox::SandboxManager::with_provider(paths, Box::new(provider))));

    let err = daemon.do_sandbox_restart().await.expect_err("corrupt image must abort restart before stop");
    assert!(err.to_string().contains("digest mismatch"), "unexpected error: {err:#}");
    assert!(!stop_called.load(Ordering::SeqCst), "restart must not stop working VM when base image fails");
    assert!(std::fs::read_to_string(&cfg_path).unwrap().contains("enabled = true"));
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn restart_fails_before_stopping_vm_when_rotated_host_key_hits_v02_image() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-restart-rot-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let paths = yori_sandbox::SandboxPaths::for_daemon(root.clone(), None, None, Some(root.clone()), None);
    let gen1 = paths.generation_dir(1);
    std::fs::create_dir_all(yori_sandbox::SandboxPaths::seed_dir_in(&gen1)).unwrap();
    std::fs::write(gen1.join("disk.img"), b"disk").unwrap();
    let old_host_key = DeviceKey::generate().unwrap().public();
    std::fs::write(yori_sandbox::SandboxPaths::seed_dir_in(&gen1).join("host.pub"), format!("{old_host_key}\n"))
        .unwrap();
    let guest_key = DeviceKey::generate().unwrap().public();
    let active = yori_sandbox::ActiveState {
        active_generation: Some(1),
        next_generation: 2,
        enrolled_public_key: Some(guest_key.to_string()),
        ..Default::default()
    };
    active.save(&paths.active_state_file()).unwrap();
    active
        .save_identity(
            &paths,
            &yori_sandbox::PersistedSandboxIdentity {
                generation: 1,
                public_key: guest_key.to_string(),
                fingerprint: guest_key.fingerprint().hex(),
            },
        )
        .unwrap();
    std::fs::write(paths.config_file(), "enabled = true\nnetwork = \"offline\"\n").unwrap();

    let mut cfg = Config::new(Some(root.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    let stop_called = Arc::new(AtomicBool::new(false));
    let provider = StubImageProvider {
        stop_called: stop_called.clone(),
        image: Ok(Some(BaseImageLayout {
            version: "0.2.0-debian12".into(),
            kernel: std::path::PathBuf::from("/tmp/vmlinux"),
            initrd: std::path::PathBuf::from("/tmp/initrd"),
            rootfs: std::path::PathBuf::from("/tmp/rootfs"),
        })),
    };
    daemon.sandbox.state.lock().unwrap().manager =
        Some(Arc::new(yori_sandbox::SandboxManager::with_provider(paths, Box::new(provider))));

    let err =
        daemon.do_sandbox_restart().await.expect_err("v0.2.0 image after host key rotation must fail before stop");
    assert!(err.to_string().contains("0.3.0+"), "unexpected error: {err:#}");
    assert!(!stop_called.load(Ordering::SeqCst), "restart must not stop working VM on incompatible v0.2.0 image");
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn restart_revalidates_config_after_image_download_before_stopping_vm() {
    struct ShrinkDuringDownloadProvider {
        stop_called: Arc<AtomicBool>,
        cfg_path: std::path::PathBuf,
        disk_path: std::path::PathBuf,
    }
    impl SandboxProvider for ShrinkDuringDownloadProvider {
        fn recipe(&self) -> RecipeKind {
            RecipeKind::MacOsVirtualization
        }
        fn is_supported(&self) -> bool {
            true
        }
        fn status(&self) -> SandboxStatus {
            SandboxStatus::off()
        }
        fn preflight_start(&self, config: &SandboxConfig) -> Result<(), SandboxError> {
            yori_sandbox::image::check_existing_disk_size(&self.disk_path, config.disk_gib)
        }
        fn ensure_base_image_with_progress(
            &self,
            _on_progress: &mut dyn FnMut(yori_sandbox::SandboxProgress),
        ) -> Result<Option<BaseImageLayout>, SandboxError> {
            // Simulate concurrent config edit lowering disk_gib below existing disk size mid-download.
            std::fs::write(&self.cfg_path, "enabled = true\nnetwork = \"offline\"\ndisk_gib = 8\n").unwrap();
            Ok(None)
        }
        fn start(&self, _: &SandboxConfig, _: &HostIdentity) -> Result<SandboxStatus, SandboxError> {
            unreachable!()
        }
        fn stop(&self) -> Result<SandboxStatus, SandboxError> {
            self.stop_called.store(true, Ordering::SeqCst);
            Ok(SandboxStatus::off())
        }
        fn reset(&self) -> Result<SandboxStatus, SandboxError> {
            unreachable!()
        }
        fn repair_base_image(&self) -> Result<SandboxStatus, SandboxError> {
            unreachable!()
        }
        fn clone_project(&self, _: &std::path::Path, _: &str, _: &CloneTarget) -> Result<CloneOutcome, SandboxError> {
            unreachable!()
        }
    }

    let root = std::env::temp_dir().join(format!("yori-daemon-sb-restart-reval-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let paths = yori_sandbox::SandboxPaths::for_daemon(root.clone(), None, None, Some(root.clone()), None);
    let gen1 = paths.generation_dir(1);
    std::fs::create_dir_all(&gen1).unwrap();
    let disk_path = gen1.join("disk.img");
    let f = std::fs::File::create(&disk_path).unwrap();
    f.set_len(16 * 1024 * 1024 * 1024).unwrap(); // 16 GiB sparse disk
    drop(f);
    let guest_key = DeviceKey::generate().unwrap().public();
    let active = yori_sandbox::ActiveState {
        active_generation: Some(1),
        next_generation: 2,
        enrolled_public_key: Some(guest_key.to_string()),
        ..Default::default()
    };
    active.save(&paths.active_state_file()).unwrap();
    active
        .save_identity(
            &paths,
            &yori_sandbox::PersistedSandboxIdentity {
                generation: 1,
                public_key: guest_key.to_string(),
                fingerprint: guest_key.fingerprint().hex(),
            },
        )
        .unwrap();
    std::fs::write(paths.config_file(), "enabled = true\nnetwork = \"offline\"\ndisk_gib = 20\n").unwrap();

    let mut cfg = Config::new(Some(root.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    let stop_called = Arc::new(AtomicBool::new(false));
    let provider =
        ShrinkDuringDownloadProvider { stop_called: stop_called.clone(), cfg_path: paths.config_file(), disk_path };
    daemon.sandbox.state.lock().unwrap().manager =
        Some(Arc::new(yori_sandbox::SandboxManager::with_provider(paths, Box::new(provider))));

    let err = daemon.do_sandbox_restart().await.expect_err("disk_gib shrink mid-download must abort before stop");
    assert!(err.to_string().contains("smaller") || err.to_string().contains("shrink"), "unexpected error: {err:#}");
    assert!(!stop_called.load(Ordering::SeqCst), "restart must NOT stop working VM when revalidation fails");
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn restart_honors_permission_revocation_made_during_vm_stop() {
    struct RevokeDuringStopProvider {
        cfg_path: std::path::PathBuf,
        launched_network: Arc<std::sync::Mutex<Option<yori_sandbox::NetworkMode>>>,
        launched_mounts: Arc<std::sync::Mutex<Option<usize>>>,
    }
    impl SandboxProvider for RevokeDuringStopProvider {
        fn recipe(&self) -> RecipeKind {
            RecipeKind::MacOsVirtualization
        }
        fn is_supported(&self) -> bool {
            true
        }
        fn status(&self) -> SandboxStatus {
            SandboxStatus::off()
        }
        fn preflight_start(&self, _config: &SandboxConfig) -> Result<(), SandboxError> {
            Ok(())
        }
        fn ensure_base_image_with_progress(
            &self,
            _on_progress: &mut dyn FnMut(yori_sandbox::SandboxProgress),
        ) -> Result<Option<BaseImageLayout>, SandboxError> {
            Ok(None)
        }
        fn start(&self, config: &SandboxConfig, _host: &HostIdentity) -> Result<SandboxStatus, SandboxError> {
            *self.launched_network.lock().unwrap() = Some(config.network);
            *self.launched_mounts.lock().unwrap() = Some(config.mounts.len());
            Err(SandboxError::HelperFailed("stop after capturing launch config".into()))
        }
        fn stop(&self) -> Result<SandboxStatus, SandboxError> {
            // Another owner revokes Full network and removes the mount while VM is stopping.
            std::fs::write(&self.cfg_path, "enabled = true\nnetwork = \"offline\"\n").unwrap();
            Ok(SandboxStatus::off())
        }
        fn reset(&self) -> Result<SandboxStatus, SandboxError> {
            unreachable!()
        }
        fn repair_base_image(&self) -> Result<SandboxStatus, SandboxError> {
            unreachable!()
        }
        fn clone_project(&self, _: &std::path::Path, _: &str, _: &CloneTarget) -> Result<CloneOutcome, SandboxError> {
            unreachable!()
        }
    }

    let root = std::env::temp_dir().join(format!("yori-daemon-sb-restart-revoke-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (yori_home, proj) = (root.join("yori"), root.join("proj"));
    std::fs::create_dir_all(&yori_home).unwrap();
    std::fs::create_dir_all(&proj).unwrap();
    let canon_proj = std::fs::canonicalize(&proj).unwrap();
    let paths = yori_sandbox::SandboxPaths::for_daemon(yori_home.clone(), None, None, Some(root.clone()), None);
    std::fs::create_dir_all(paths.sandbox_root()).unwrap();
    std::fs::write(
        paths.config_file(),
        format!(
            "enabled = true\nnetwork = \"full\"\n[[mounts]]\nhost_path = \"{}\"\nguest_name = \"proj\"\n",
            canon_proj.display()
        ),
    )
    .unwrap();

    let mut cfg =
        Config::new(Some(yori_home.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    let launched_network = Arc::new(std::sync::Mutex::new(None));
    let launched_mounts = Arc::new(std::sync::Mutex::new(None));
    let provider = RevokeDuringStopProvider {
        cfg_path: paths.config_file(),
        launched_network: launched_network.clone(),
        launched_mounts: launched_mounts.clone(),
    };
    daemon.sandbox.state.lock().unwrap().manager =
        Some(Arc::new(yori_sandbox::SandboxManager::with_provider(paths, Box::new(provider))));

    let _ = daemon.do_sandbox_restart().await;
    assert_eq!(
        *launched_network.lock().unwrap(),
        Some(yori_sandbox::NetworkMode::Offline),
        "replacement launch must honor Full -> Offline revocation made during stop"
    );
    assert_eq!(
        *launched_mounts.lock().unwrap(),
        Some(0),
        "replacement launch must honor mount removal made during stop"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn restart_holds_config_lock_during_vm_stop_blocking_concurrent_disk_shrink() {
    struct CheckLockDuringStopProvider {
        config_lock: Arc<tokio::sync::Mutex<()>>,
        lock_was_held_during_stop: Arc<AtomicBool>,
    }
    impl SandboxProvider for CheckLockDuringStopProvider {
        fn recipe(&self) -> RecipeKind {
            RecipeKind::MacOsVirtualization
        }
        fn is_supported(&self) -> bool {
            true
        }
        fn status(&self) -> SandboxStatus {
            SandboxStatus::off()
        }
        fn preflight_start(&self, _config: &SandboxConfig) -> Result<(), SandboxError> {
            Ok(())
        }
        fn ensure_base_image_with_progress(
            &self,
            _on_progress: &mut dyn FnMut(yori_sandbox::SandboxProgress),
        ) -> Result<Option<BaseImageLayout>, SandboxError> {
            Ok(None)
        }
        fn start(&self, _config: &SandboxConfig, _host: &HostIdentity) -> Result<SandboxStatus, SandboxError> {
            Err(SandboxError::HelperFailed("stop after launch check".into()))
        }
        fn stop(&self) -> Result<SandboxStatus, SandboxError> {
            self.lock_was_held_during_stop.store(self.config_lock.try_lock().is_err(), Ordering::SeqCst);
            Ok(SandboxStatus::off())
        }
        fn reset(&self) -> Result<SandboxStatus, SandboxError> {
            unreachable!()
        }
        fn repair_base_image(&self) -> Result<SandboxStatus, SandboxError> {
            unreachable!()
        }
        fn clone_project(&self, _: &std::path::Path, _: &str, _: &CloneTarget) -> Result<CloneOutcome, SandboxError> {
            unreachable!()
        }
    }

    let root = std::env::temp_dir().join(format!("yori-daemon-sb-restart-lock-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let paths = yori_sandbox::SandboxPaths::for_daemon(root.clone(), None, None, Some(root.clone()), None);
    std::fs::create_dir_all(paths.sandbox_root()).unwrap();
    std::fs::write(paths.config_file(), "enabled = true\nnetwork = \"offline\"\ndisk_gib = 32\n").unwrap();
    let mut cfg = Config::new(Some(root.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    let held = Arc::new(AtomicBool::new(false));
    let provider = CheckLockDuringStopProvider {
        config_lock: daemon.sandbox.config_lock.clone(),
        lock_was_held_during_stop: held.clone(),
    };
    daemon.sandbox.state.lock().unwrap().manager =
        Some(Arc::new(yori_sandbox::SandboxManager::with_provider(paths.clone(), Box::new(provider))));

    let _ = daemon.do_sandbox_restart().await;
    assert!(held.load(Ordering::SeqCst), "config_lock must remain held from final preflight through VM stop");
    assert!(
        std::fs::read_to_string(paths.config_file()).unwrap().contains("enabled = true"),
        "restart must not flip enabled=false during stop"
    );
    let _ = std::fs::remove_dir_all(&root);
}

use super::*;
use crate::holder::{Descendants, Holder, spawn};
use crate::worktrees::scratch::Scratch;
use std::{
    io::{Read, Write},
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};
use yori_proto::agent_handover::ReviewedBrief;
use yori_proto::holder::checked::PasteResult;

const STAND_IN: &str = "holder::agent_handover::pty_tests::local_prompt_stand_in";

mod races;

#[test]
fn local_prompt_stand_in() {
    let Some(mode) = std::env::var_os("YORI_HANDOVER_STAND_IN") else { return };
    let mut terminal: libc::termios = unsafe { std::mem::zeroed() };
    assert_eq!(unsafe { libc::tcgetattr(0, &mut terminal) }, 0);
    unsafe {
        libc::cfmakeraw(&mut terminal);
    }
    assert_eq!(unsafe { libc::tcsetattr(0, libc::TCSANOW, &terminal) }, 0);
    std::io::stdout().write_all(b"READY").unwrap();
    std::io::stdout().flush().unwrap();
    if mode == "blocked" {
        loop {
            std::thread::sleep(Duration::from_secs(1));
        }
    }
    let mut received = std::fs::File::create(std::env::var_os("YORI_HANDOVER_RECEIVED").unwrap()).unwrap();
    let mut buffer = [0; 256];
    loop {
        let count = std::io::stdin().read(&mut buffer).unwrap();
        if count == 0 {
            return;
        }
        if mode == "replace" {
            use std::os::unix::process::CommandExt as _;
            panic!("replacement failed: {}", std::process::Command::new("/bin/cat").exec());
        }
        received.write_all(&buffer[..count]).unwrap();
        received.flush().unwrap();
        if mode == "mode-change" {
            std::io::stdout().write_all(b"\x1b[?2004l").unwrap();
        }
        std::io::stdout().write_all(&buffer[..count]).unwrap();
        std::io::stdout().flush().unwrap();
    }
}

struct Prompt {
    held: Arc<Held>,
    scratch: Scratch,
    origin: HandoverOrigin,
    launch: Fingerprint,
}

impl Prompt {
    async fn start(mode: &str) -> Self {
        let (prompt, intended) = Self::unbound(mode).await;
        prompt.held.bind_handover(7, prompt.origin.clone(), &intended).unwrap();
        prompt
    }

    async fn unbound(mode: &str) -> (Self, Intended) {
        let scratch = Scratch::new();
        let token = format!("stand-in-{}", scratch.path().display());
        let argv = vec![
            std::env::current_exe().unwrap().to_str().unwrap().to_owned(),
            "--exact".into(),
            STAND_IN.into(),
            "--nocapture".into(),
        ];
        let command = crate::holder::checked_command::capture(argv[0].as_ref()).unwrap();
        let intended = Intended { launch: ExpectedLaunch::capture(&argv, &command).unwrap() };
        let program = spawn::Program {
            argv: Some(argv),
            cwd: Some(scratch.path().to_str().unwrap().into()),
            checks: None,
            env: vec![
                ("YORI_HANDOVER_STAND_IN".into(), mode.into()),
                ("YORI_HANDOVER_RECEIVED".into(), scratch.path().join("received").to_str().unwrap().into()),
            ],
        };
        let descendants = Descendants { token: Some(token.clone()), spare: Arc::default() };
        let holder = Holder::new("test", "test");
        let held = tokio::task::spawn_blocking(move || {
            let launch = spawn::Launch {
                id: 1,
                name: "stand-in/1".into(),
                command: "local-stand-in".into(),
                program,
                size: (80, 24),
            };
            Held::spawn(launch, descendants, &holder, &AtomicBool::new(false), 7)
        })
        .await
        .unwrap()
        .unwrap();
        let origin = HandoverOrigin { caller: 2, source: Fingerprint::read(&[3; 32]).unwrap() };
        let launch = Fingerprint::read(&TokenHash::of(&token).0).unwrap();
        let prompt = Self { held, scratch, origin, launch };
        prompt.wait_ready().await;
        (prompt, intended)
    }

    async fn wait_ready(&self) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let bytes = self.held.out.lock().unwrap().ring.read_from(0, 4096).1;
            if bytes.windows(5).any(|word| word == b"READY") {
                return;
            }
            assert!(Instant::now() < deadline, "stand-in did not reach raw prompt");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    fn paste(&self, text: &str) -> CheckedPaste {
        CheckedPaste {
            request: 11,
            terminal: 1,
            origin: self.origin.clone(),
            launch: self.launch,
            observed_output: self.held.out.lock().unwrap().ring.end(),
            brief: ReviewedBrief::new(text.into()).unwrap(),
        }
    }

    async fn received(&self, wanted: usize) -> Vec<u8> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let received = std::fs::read(self.scratch.path().join("received")).unwrap_or_default();
            if received.len() >= wanted {
                return received;
            }
            assert!(Instant::now() < deadline, "stand-in received {} of {wanted} bytes", received.len());
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    async fn stop(self) {
        self.release_output();
        self.held.signal(libc::SIGKILL);
        let mut changed = self.held.changed.subscribe();
        tokio::time::timeout(
            Duration::from_secs(5),
            changed.wait_for(|_| self.held.out.lock().unwrap().exited.is_some()),
        )
        .await
        .unwrap()
        .unwrap();
    }

    fn release_output(&self) {
        self.held.out.lock().unwrap().sent = None;
        self.held.room.notify_all();
    }

    async fn wait_attempted(&self) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !self.held.admission.lock().unwrap().attempted() {
            assert!(Instant::now() < deadline, "checked writer did not begin");
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    }
}

impl Drop for Prompt {
    fn drop(&mut self) {
        self.release_output();
        self.held.signal(libc::SIGKILL);
    }
}

#[tokio::test]
async fn real_writer_preserves_utf8_no_enter_and_ordinary_credit_during_repaint() {
    let prompt = Prompt::start("echo").await;
    let brief = "λ step\n\t".repeat(3000);
    let expected = [b"\x1b[200~".as_slice(), brief.as_bytes(), b"\x1b[201~".as_slice()].concat();
    let (sender, mut replies) = mpsc::channel(4);
    prompt.held.checked_input(7, prompt.paste(&brief), sender).unwrap();
    let reply = tokio::time::timeout(Duration::from_secs(5), replies.recv()).await.unwrap().unwrap();
    assert!(
        matches!(reply, FromHolder::CheckedPasted { result: PasteResult::Complete { bytes_written }, .. } if bytes_written == brief.len() as u32),
        "{reply:?}"
    );
    assert_eq!(prompt.received(expected.len()).await, expected);
    assert_eq!(prompt.held.written.load(std::sync::atomic::Ordering::Acquire), 0);
    assert_eq!(prompt.held.ordinary_input(b"ordinary".to_vec()), OrdinaryInput::Accepted);
    assert_eq!(prompt.received(expected.len() + 8).await, [expected, b"ordinary".to_vec()].concat());
    let deadline = Instant::now() + Duration::from_secs(1);
    while prompt.held.written.load(std::sync::atomic::Ordering::Acquire) != 8 {
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    prompt.stop().await;
}

#[tokio::test]
async fn real_writer_rejects_stale_offset_without_consuming_then_cancels_blocked_paste() {
    let prompt = Prompt::start("blocked").await;
    let (sender, mut replies) = mpsc::channel(4);
    let mut stale = prompt.paste("brief");
    stale.observed_output = 0;
    prompt.held.checked_input(7, stale, sender.clone()).unwrap();
    assert!(matches!(replies.recv().await, Some(FromHolder::CheckedPasted { result: PasteResult::Refused(_), .. })));
    let brief = "x".repeat(64 * 1024);
    prompt.held.checked_input(7, prompt.paste(&brief), sender).unwrap();
    prompt.wait_attempted().await;
    assert_eq!(prompt.held.ordinary_input(b"must not interleave".to_vec()), OrdinaryInput::BlockedByChecked);
    prompt.held.admission.lock().unwrap().cancel(11, 2);
    let reply = tokio::time::timeout(Duration::from_millis(500), replies.recv()).await.unwrap().unwrap();
    assert!(
        matches!(reply, FromHolder::CheckedPasted { result: PasteResult::Incomplete { bytes_written: Some(count) }, .. } if count < brief.len() as u32),
        "{reply:?}"
    );
    assert_eq!(prompt.held.written.load(std::sync::atomic::Ordering::Acquire), 0);
    assert!(matches!(
        prompt.held.checked_input(7, prompt.paste("replay"), mpsc::channel(1).0),
        Err(Refusal::AlreadyAttempted)
    ));
    prompt.stop().await;
}

#[tokio::test]
async fn blocked_ordinary_writer_refuses_checked_without_queuing_it() {
    let prompt = Prompt::start("blocked").await;
    assert_eq!(prompt.held.ordinary_input(vec![b'x'; 128 * 1024]), OrdinaryInput::Accepted);
    let (sender, _replies) = mpsc::channel(1);
    let before = Instant::now();
    assert!(matches!(prompt.held.checked_input(7, prompt.paste("brief"), sender), Err(Refusal::InputUnavailable)));
    assert!(before.elapsed() < Duration::from_millis(100));
    prompt.stop().await;
}

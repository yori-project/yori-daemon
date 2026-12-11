//! What a daemon of 0.1.1 the test plays says of itself. Its welcome says
//! no build, so an Owner's client asks its `Status` once on each
//! connection, and every legacy fake answers it with [`status`].

use super::proto;

/// The build a daemon of 0.1.1 the test plays is, as its status says it:
/// the release, published from a commit its version is stamped with.
pub fn build() -> proto::Build {
    proto::Build {
        release: "0.1.1".into(),
        build: "0123456789ab".into(),
        made: proto::Made::Released { commit: "a1b2c3d".into() },
    }
}

/// Its answer to `Status` (request `id`), nothing running, as 0.1.1 says
/// it: its version stamped with the commit (`0.1.1+a1b2c3d`), which this
/// release's own status type can't say in legacy.
pub fn status(id: u64) -> proto::legacy::ServerMsg {
    let build = build();
    let own = proto::DaemonStatus {
        build: build.clone(),
        pid: 1,
        holders: Vec::new(),
        terminals: Vec::new(),
        lost: Vec::new(),
        ended: Vec::new(),
        left_alone: Vec::new(),
        set_aside: Vec::new(),
    };
    let mut status = proto::legacy::DaemonStatus::from(own);
    let commit = build.made.commit().expect("published from a commit");
    status.build.version = format!("{}+{commit}", build.release);
    let memory = proto::legacy::MemoryGuard::None { why: "played".into() };
    let limits = proto::legacy::LimitsStatus { memory, holders: Vec::new(), terminals: Vec::new() };
    proto::legacy::ServerMsg::Status { id, status, limits }
}

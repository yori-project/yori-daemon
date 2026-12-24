# Checked agent handover: public API and schema

Status: **Independently reviewed; implementation approved** (2026-12-19), with
[the design](agent-handover.md) and [M10e](../gates/M10e.md).
These interfaces are implemented and stable for disposable package verification,
not published APIs. The handover worker owns protocol/client/dispatch and input
integration; shared checked-start/native observations have separate owners.

## Client interface

New module `agent_handover`; use existing SessionId, TerminalId, Size,
Started and Error. Exact signatures:

```rust
impl Client {
    pub async fn observe_handover_source(
        &self,
        source: HandoverSourceRequest,
    ) -> Result<HandoverSource, HandoverError>;

    pub async fn start_handover(
        &self,
        request: StartHandover,
    ) -> Result<HandoverStarted, HandoverError>;

    pub async fn paste_handover(
        &self,
        target: &HandoverTarget,
        brief: ReviewedBrief,
    ) -> Result<HandoverPasted, HandoverError>;
}

pub struct HandoverSourceRequest {
    pub session: SessionId,
    pub terminal: TerminalId,
    pub folder: PathBuf,
}

pub struct HandoverCommand {
    pub executable: PathBuf,
    pub arguments: Vec<String>,
}

pub struct StartHandover {
    pub source: HandoverSource,
    pub command: HandoverCommand,
    pub size: Size,
    pub keep: bool,
}

pub struct HandoverStarted {
    pub started: Started,
    pub target: HandoverTarget,
}

pub struct HandoverPasted {
    pub bytes_written: u32,
}

pub enum HandoverError {
    Refused(HandoverRefusal),
    StartUncertain,
    PasteIncomplete { bytes_written: Option<u32> },
    Transport(Error),
}

impl ReviewedBrief {
    pub fn new(text: String) -> Result<Self, HandoverRefusal>;
}
```

HandoverSource and HandoverTarget have private fields, no public
constructors/serialization/Clone, and retain the originating client link
generation. They expose session(), terminal(), folder() accessors as
applicable. They hold immutable daemon observations, not server-side
review handles. Starting consumes HandoverSource; the holder consumes
the target's paste attempt immediately before its first write. A definite
pre-write refusal permits another explicit user action; uncertain or
successful writes never do. ReviewedBrief preserves accepted UTF-8 bytes
exactly and has redacted Debug, never a derived content-revealing implementation.

Observe is needed because the current published listing contains no
launch identity. The app calls it before collecting/reviewing context.
The returned source is the exact source of that draft. If the draft
predates a refreshed descriptor, require review again before Start.
No server review table, release method, random ticket or readiness query.

Start takes the installed catalog's underlying command, not the login
shell wrapper. Agent catalog knowledge remains in the app. The daemon
checks exact installed command facts and supplies normal machine login
environment before direct spawn. The brief is absent from Observe/Start.

Paste's contract requires a separate explicit user confirmation that the
intended target prompt is ready. No wire boolean claims native readiness.
A successful receipt means all brief bytes plus delimiters were written
to the checked PTY without an added Enter; it never means agent accepted
or submitted a draft/task. Errors after dispatch may mean partial delivery
and cannot trigger automatic retry.

Every method pins the current link, checks its capability and sends on
that same link. Missing capability sends nothing. A reconnect invalidates
source/target descriptors and no request is replayed. A repeated source
inspection creates no daemon state. Two deliberate Start operations may
create two destinations; duplicate UI dispatch is prevented in the app.

## Capability and outcomes

Observe/Start use `checked-agent-handover`. Paste also requires
`checked-handover-paste`, advertised only when the full holder write path
is implemented. Launch is independently useful and independently testable.
An older daemon/holder refuses without ordinary Start/Input/Send fallback.

HandoverRefusal enum, with zero unspecified and names prefixed
HANDOVER_REFUSAL_: Unsupported=1, NotOwner=2, SourceUnavailable=3,
SourceChanged=4, Shared=5, StarterNotOwner=6, FolderChanged=7,
CommandChanged=8, InvalidRequest=9, TargetUnavailable=10,
InputUnavailable=11, AlreadyAttempted=12, Restarting=13, StartFailed=14.

No source facts are revealed before requester authority is checked.
Unknown future enum values are refusals, never success. Transport loss,
a partial write or an unreadable answer stays uncertain, not a refusal
claiming zero bytes. Brief bytes never appear in diagnostics.

## Major-one client schema

Schema file `yori/client/m1/agent_handover.proto`. Request IDs are
the existing envelope IDs. Exact source IDs are numeric, not addresses:

```proto
message HandoverSourceAddress {
  uint64 session = 1;
  uint64 terminal = 2;
  bytes folder = 3;
}

message ObserveHandoverSource {
  HandoverSourceAddress source = 1;
}

message HandoverSource {
  HandoverSourceAddress source = 1;
  bytes observation = 2;
}

message HandoverCommand {
  bytes executable = 1;
  repeated string arguments = 2;
}

message StartHandover {
  HandoverSource source = 1;
  HandoverCommand command = 2;
  uint32 cols = 3;
  uint32 rows = 4;
  bool keep = 5;
}

message HandoverTarget {
  uint64 session = 1;
  uint64 terminal = 2;
  bytes launch = 3;
  HandoverSource source = 4;
}

message HandoverStarted {
  HandoverTarget target = 1;
}

message HandoverStartUncertain {}

message PasteHandover {
  HandoverTarget target = 1;
  string brief = 2;
}

message HandoverPasted {
  uint32 bytes_written = 1;
}

message HandoverPasteIncomplete {
  optional uint32 bytes_written = 1;
}

message HandoverRefused {
  HandoverRefusal reason = 1;
}
```

Observe returns HandoverSource; Start returns HandoverStarted; Paste
returns HandoverPasted only after the complete holder write. Each can
return HandoverRefused before effect. Start failures after holder dispatch use
HandoverStartUncertain, never definite refusal or automatic retry. A partial/unknown
write uses an explicit failure response distinguishable from zero-effect
refusal: HandoverPasteIncomplete reports brief bytes, if known, and maps
to HandoverError::PasteIncomplete. It does not retain text or authorize
a second attempt.

Observation/launch fingerprints are 32-byte equality checks, not
credentials or fresh random tickets. The holder additionally knows which
launch was created for handover, the claimant/client connection and
whether its one paste attempt has been consumed, and the immutable source
observation from launch. It compares the request's source to that origin.
An invented fingerprint does not install that state.

IDs must be nonzero and name the exact terminal/session relationship.
Paths are absolute, NUL-free, valid for the daemon platform and at most
4096 bytes. At most 64 arguments, each at most 4096 bytes, at most 16 KiB
total command bytes. No NUL, shell interpolation or placeholder expansion.
Sizes use existing terminal bounds with checked integer conversions.
Required messages must be present. Briefs are nonempty UTF-8, at most
64 KiB, no controls except LF/TAB; accepted text is not rewritten.

Domain and generated-message logging must redact the brief. Schema
generation and compatibility checks use existing tooling; do not edit
released baselines. No brief enters persisted start metadata.

## Concrete internal integration signatures

The fork worker integrates the two-case StartSource and unchanged
`recheck(&self, daemon: &Daemon) -> Result<()>` call at ask_holder.
Shared CheckedSource gains exact-session comparison and a final check
against already-locked Sessions; helper exclusion stays fork-specific.

The daemon dispatch uses typed operations rather than parallel parameter lists:

```rust
impl Daemon {
    pub(crate) async fn agent_handover(
        &self, conn: &Conn, id: u64, ask: Ask,
    ) -> ServerMsg;
}
```

New holder operation CheckedPaste carries its request ID, holder terminal
ID, launch/process check, claimant/client binding, daemon screen's applied
output offset and bracketed-paste requirement, and bounded brief. It
is a dedicated job in the single input writer, not ordinary Input.
Its completion reports full, zero-effect refusal or incomplete/unknown
write. The destination's one-shot marker is created only by checked
handover spawn and invalidated on claimant loss, never restored.

The additive checked-spawn fields carry SourceProcessCheck,
DirectoryIdentity and InstalledCommandCheck as typed values. Existing
legacy Spawn behavior is unchanged. Holder capability refusal happens
before spawn; the current build's holder must support the checked path.
Concrete envelope field allocation belongs to the shared protocol owner.

## Ownership and package verification

Handover worker: new request/client/holder handover modules and dedicated
tests. Fork worker: shared CheckedSource, StartProgram/StartSource,
ask_holder/spawn, proto enums/dispatch, generated roots and test roots,
unless the coordinator explicitly transfers those edits.

Use disposable locally packaged dependencies to compile the app against
this API. No committed cross-repository path dependencies or publishing.
New source files stay under 400 lines, functions under 60 lines/five
parameters/complexity 10. No existing over-limit function may grow.

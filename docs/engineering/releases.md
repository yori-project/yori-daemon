# Releases

How a version of Yori is published, and the steps only the owner takes.
A release is joint: the daemon's repository makes its `yori` builds and
the app's repository adds the app, signs and keeps it. This repository's
part is `.github/workflows/release.yml`; what a machine does with a
release is `yori update` (docs/command-line.md, "The command line:
updating").

## What a release is

A release is version `v0.2.0` of the releases of `yori-project/yori`, at
<https://github.com/yori-project/yori/releases>, tagged with that
version in both repositories. Each release has at least:

| File | What |
|---|---|
| `yori-linux-x86_64`, `yori-linux-aarch64` | static Linux `yori`, any libc |
| `yori-macos-aarch64` | `yori` for Apple silicon Macs |
| `yori-browser-tools-linux-x86_64.tar.zst`, `yori-browser-tools-linux-aarch64.tar.zst`, `yori-browser-tools-macos-aarch64.tar.zst` | pinned, manifest-checked browser tools packages (Node.js + `chrome-devtools-mcp`, verified in `browser-tools-run` before drafting) |
| `Yori-macos-aarch64.zip` | the app and its installer, the app repository's part |
| `SHA256SUMS` | each file's SHA-256 |
| `SHA256SUMS.minisig` | the list's minisign signature, its trusted comment `yori <version> <commit>`, the commit this repository's builds are of: the program first, so a list of a relay release (signed `yori-relay <version> <commit>`) can't pass as a joint release's of the same number, nor the other way (`yori_release::Program`) |
| `browser-manifest.toml`, `browser-manifest.toml.minisig` | signed embedded browser runtime manifest (`yori-browser <cef-version> <sequence>`) for on-demand macOS and Windows downloads |

The app's repository adds the packages people download, listed and signed
with the rest. `yori update` needs one of them, and only for a `yori`
inside the app: `Yori-macos-aarch64.dmg`, the disk image of `Yori.app`
(docs/command-line.md, "Inside `Yori.app`").

The relay has releases of its own, at
<https://github.com/yori-project/yori-relay/releases>, signed with the
same key, as `yori-relay`'s.

A release lacking any of the four files is never installed or offered:
`yori update`, `yori update --check` and `yori connect` (installing a
release on a server) refuse it, naming what it lacks
(`yori_release::JOINT`), through the one fetch of a release's list they
all use.

Every build in a release says its version and commit (`yori --version`:
`yori 0.2.0 (a1b2c3d)`); any other build says it is a local build
(`0.2.0 (a1b2c3d, local build)`), even one of the tagged commit. Each
program stamps its own: `yori` this repository's version and commit, the
app its repository's (`yori_version::stamp`, run by each program's build
script). A machine checks the list's signature with the key built into
its `yori` (`crates/release/release.pub`), and each file against the
list, before it uses anything.

The scenarios fetch releases too, checked with the same built-in key
(docs/engineering/scenarios.md, "The binary under test"): the daemon's
end runs the latest relay release's `yori-relay-<system>` when
`YORI_RELAY_BIN` is unset, so a release with a file missing for a system
fails those runs, naming it.

## The pipeline

1. **This repository's tag** (`v0.2.0`, the workspace's version: the
   build refuses any other) checks its schemas and capabilities
   against the previous release's baseline (`yori-schema check` with
   that tag's `crates/proto/released/`: every change since it an addition
   within its major) and refuses a tag whose committed baseline isn't its
   own (`yori-schema baseline` written again must change nothing;
   [schemas](schemas.md), "At a release"). In parallel it builds `yori` for Linux (static, x86_64 and
   aarch64) and macOS (Apple silicon), each checked to say the tagged
   version and this commit. Its last job puts the three in the draft of
   release `v0.2.0` in `yori-project/yori`, made if there is none, with
   this commit in its notes, through the owner's token `RELEASES_TOKEN`.
   It refuses a published release, and a draft that holds `SHA256SUMS`
   (signed: a later change would go unsigned).

   A read-only job verifies all publishable crates with
   `cargo publish --workspace --locked --dry-run` while the binaries build.
   Both draft creation and publication require schema checks, all three binaries and
   verification. After owner approval, the release job checks out the same
   commit and obtains a short-lived token for
   30 minutes, which it gives only this workflow in that environment
   (trusted publishing), and `cargo publish --workspace` uploads them in
   the order they build on each other. The token is revoked when the job
   ends; none is stored anywhere.
2. **The app repository's tag** of the same version builds the app,
   zips it with its installer, and adds the zip to the draft once this
   repository's part is there, with the same refusals.
3. **The app repository's check and signing**, kept apart so nothing a
   draft holds ever runs where the key is. A job with no environment and
   a token that only reads takes the draft's files, refuses any other set
   than the four, checks that `yori-linux-x86_64 --version` says the
   version and the commit in the draft's notes, and passes on the files'
   SHA-256s and that commit. Then the signing job, in the environment
   `release` (the owner's approval, version tags only), runs nothing it
   takes: it takes the draft's files again, compares their SHA-256s with
   the check's exactly, signs that list as `SHA256SUMS`, as that commit's,
   checks the signature with the key `yori` is built with, uploads the
   list and its signature, and stops.
4. **Publishing** needs no key. The signed draft is checked first: its
   signature with the release key, as `yori <version>`, each of the four
   files against the list, and the builds that run on the checking
   machine; then, its files compared with the signed list once more, it
   is published as the latest (`gh release edit v0.2.0 --repo
   yori-project/yori --draft=false --latest`). Releases are immutable: a
   published release never changes.

No machine sees a draft: `yori update` fetches only published releases.

## Caching

The Linux builds run in parallel on separate x86_64 runners, each using
`YORI_SERVER_ARCHES` to select one static target and an independent cache.
The x86_64 job checks its version. A separate Linux runner checks schemas. Verification
uses a native Linux library cache. Like macOS, it restores only installed
headers, archives and stamps. A miss installs the pinned Zig. The macOS
Cargo cache distinguishes an initial native build from a subsequent hit
so a fresh archive can invalidate the first build only once. Verification
reuses third-party dev dependencies in an isolated cache without debug
symbols or incremental state. Yori outputs, staging and packaged
source are excluded. The publishing job never restores these caches.

What doesn't change between releases is cached (actions/cache): the
pinned Zig for Linux cross builds, libghostty-vt (built once per Ghostty commit, Zig version and
target into `~/.cache/yori/ghostty-vt/<target>/`, the same shared cache a
developer's machine keeps, see `crates/vt/build.rs`), and Cargo's crates
and compiled dependencies, each keyed on what it's built from
(`Cargo.lock`, `rust-toolchain.toml`, `.cargo/config.toml`,
`scripts/static-builds.sh` and the Zig wrappers in `scripts/zig-cc/`; for
libghostty-vt, `crates/vt/pins.env`, the Ghostty submodule,
`crates/vt/build.rs`, its modules in `crates/vt/build/` and `crates/zig/`),
with a fallback across lockfiles. On macOS that fallback stays within
one architecture, Rust toolchain and Cargo configuration. This avoids
carrying old compiler outputs forward. A tag's run restores only caches
saved on `main` (or by that tag), so a push to `main` that changes any of
those files, or the workflow, runs the builds without drafting anything,
saving them for the next tag. A push changing only Yori versions and
checksums among those inputs skips warming. Tags and manual builds always
run. A cache unused for 7 days expires: the next
tag then builds cold, saving none. `workflow_dispatch` warms them by hand
(`gh workflow run release.yml --ref main`).

Yori's own crates are kept too. Cargo rebuilds a workspace crate when a
source file of it is newer than the build it kept, and a fresh checkout
makes every file new, so each run records every tracked file's SHA-256
and time beside its build (`scripts/ci-mtimes.py record`), and the next
puts back the time of each file whose content is the same (`restore`).
Links use the link text and their own timestamps. The Rust pins tool
also records and restores the directories and Git metadata watched by
the native build. It checks sorted entries and their contents. A missing
record leaves the fresh checkout untouched. The Mac build obtains the
pinned Zig through the native build script only on a library miss. Content is compared, never
git's dates, which a merge or rebase can make older than the build. The
build cache is saved by every run on `main` or by hand (its commit in the
key) so the next restores the newest; a tag's run only restores it
(`actions/cache/restore`, then `actions/cache/save` only off a tag), as
a cache saved by a tag could be used by that tag alone. The version
stamp is made by `yori`'s own build script, so a new commit alone
rebuilds `yori`, never the daemon.

## A self-hosted Mac

GitHub's hosted Macs can queue for longer than the 15 minutes it lets a job
wait. The Mac build holds no secrets, so on a tag and on `main` it runs on the
repository variable `MACOS_RUNNER`, `macos-15` when it is unset: set to a
self-hosted Apple silicon runner's label, the build goes there. The project's
own is managed outside this repository. The app's release needs this build
while its own Mac job is still running, so the two need runners of their own.

Such a runner starts each job with an empty workspace and has `rustup` and
`python3` on its `PATH`. It restores and saves no Cargo caches, which download
slowly outside GitHub's network, and keeps its build in `~/yori-daemon-target`
instead, its source times recorded as above. Delete that folder for a clean
build.

## Once: the key and the secrets

Run these yourself (they change things outside this repository).

1. Install minisign: `brew install minisign`.
2. Make the signing key. It asks for a password: choose a long one and
   keep it with the key.

   ```sh
   mkdir -p ~/.minisign && minisign -G -f -p crates/release/release.pub -s ~/.minisign/yori-release.key
   ```

   This replaces `crates/release/release.pub` with the public key, which
   every `yori` checks releases with, and the app repository's signing
   job checks its signature against (the copy in the `yori-release` it
   locks). The relay's repository keeps a copy of its own. Keep a copy of
   `~/.minisign/yori-release.key` and its password somewhere safe (a
   password manager): without them no machine can be given a new release,
   and anyone with both can sign one.
3. Make a token that may write the joint release's draft, in the browser:
   <https://github.com/settings/personal-access-tokens/new>. Fine-grained;
   resource owner `yori-project`; repository access "Only select
   repositories": `yori`; permissions: Contents "Read and write". Give it
   to this repository (`gh secret set` without `<` asks for the value):

   ```sh
   gh secret set RELEASES_TOKEN --repo yori-project/yori-daemon
   ```

4. Here, the environment `release`, deployable from `v*` tags only and
   needing the owner's approval, for the crates job. On crates.io, each
   crate this repository publishes trusts it, in its Settings → Trusted
   Publishing: GitHub, owner `yori-project`, repository `yori-daemon`,
   workflow `release.yml`, environment `release`. A new crate is
   published once by hand with a token of the owner's, which is revoked
   after; only then can it trust the workflow.
5. In the app repository, the environment `release`, deployable from
   `v*` tags only and needing the owner's approval, holds the key
   (`SIGNING_KEY`, the secret key file's text, and `SIGNING_PASSWORD`, its
   password). Turn on immutable releases there.

## Each release

1. Set the version in `Cargo.toml` (`[workspace.package] version =
   "0.2.0"`) here, then run `just schema-baseline`: it runs `yori-schema
   check` against the previous baseline first and writes nothing if that
   refuses anything; otherwise this release's schemas and capabilities
   become what every later change is compared with ([schemas](schemas.md)).
   Commit both, and push `main`. Each tag must be its
   repository's version: the build refuses any other.
2. For a joint version-only release, export the packages from that clean
   commit with its pinned submodules. This extra local command writes
   archives and index records. The tag still runs full verification.

   ```sh
   out="$(mktemp -d /tmp/yori-XXXX)"
   cargo publish --workspace --locked --dry-run --no-verify --target-dir "$out"
   ```

   Pass `$out/package/tmp-registry` to the desktop's
   `just prepare-release 0.2.0` as its second argument. Review the desktop
   version and checksum changes, commit them and push the desktop branch.
   If the dependency graph changed, use sequential preparation instead.
3. Push the daemon tag first (`git tag v0.2.0 && git push origin v0.2.0`).
   Push the matching prepared desktop tag immediately afterwards. For
   sequential preparation, wait for publication on crates.io before
   preparing the desktop without a package directory. Watch both runs.
   Approve the crates job here. Desktop signing requires a matching
   successful daemon run, published crates and its own approval.
4. Check the signed draft and publish it (The pipeline, step 4). Then
   `yori update` on any machine (or Update in Settings → Machines)
   installs it. Every machine's daemon notices it within 5 minutes (it
   fetches the latest release's `SHA256SUMS` and its signature, `yori
   update --check`) and tells its owners: `yori --version` there says
   "Yori 0.2.0 is out". A machine with `check_for_updates = false` in its
   `config.toml` never asks.

A failed run can leave an unsigned draft, tags or published crates.
Check both runs before cleanup. Retry transient failures on the same
commits. Never replace a published crate or release. If published
content must change, use the next patch version.

## Changing the key

Sign one last release with the old key whose `release.pub` is the new
key (in every copy: `crates/release/release.pub` here and the relay's
repository's copy): every machine updates to it with the old key, and
checks every later release with the new one. Then replace `SIGNING_KEY`
and `SIGNING_PASSWORD` in each repository's `release` environment.

# Design T10h.2: Browser tools without Node.js

Gate: [M10h](../gates/M10h.md) (Q4, Q5) · Status: **Built** (pins in `crates/browser-tools/pins.toml` populated via `scripts/build-browser-tools.sh` on release)

The **browser tools** are one pinned `chrome-devtools-mcp` and one pinned
JavaScript runtime, which `yori browser mcp` runs. Glossary entries for
"browser tools" and "tools id" go in `docs/product.md` with this task.

`yori` is built knowing the exact content it will run, down to each file's
hash. The files can then come from anywhere: the app's bundle, a release, an
SSH connection or a developer's cache. Anything else is refused.

## Promises

1. `yori browser mcp` runs the files this `yori` was built for, or none. It
   never runs `npx`, a globally installed copy or the machine's own Node.js.
   Only `--mcp-cmd` runs something else.
2. A changed, missing or added file is refused before anything runs.
3. The person's environment and settings files don't change what runs.
4. The tool server sends no usage statistics, checks for no updates and
   starts no other program.
5. `yori browser mcp` never downloads. At most it unpacks a package that is
   beside it. Without the tools it starts, offers none and says what to run.
6. Failing to get the tools never fails or undoes an install or an update.
7. A tool server that is running keeps its own files through an update.
8. When a tool server's `yori` or its agent dies, it ends.

## What was measured

On an Apple silicon Mac, 2026-12-28, with downloads checked against their
published checksums. The browser was a scratch headless Chrome 159. "Works"
means 26 or 27 calls over `--browserUrl` succeeded: pages, input, uploads,
console, network, screenshots, a performance trace, Lighthouse, a heap
snapshot and a recording. Uploads were tried on 24.24.0 only. **No Linux binary was run.** The Linux facts come
from reading the files.

| | Node.js 24.24.0 | Node.js 26.15.1 | Bun 1.5.0 | Deno 2.9.10 |
|---|---|---|---|---|
| Works, with the same 51 tools (38 by default) | yes | yes | yes | yes |
| Officially supported by the tool server | yes | yes | no | no |
| Program, unpacked: macOS arm64 / Linux x86_64 / arm64 | 123 / 127 / 123 MB | 148 / 154 / 154 MB | 139 / 159 / 143 MB | 84 / 99 MB / not measured |
| Published archive, same order | 28 / 32 / 31 MB | 31 / 35 / 34 MB | 68 / 80 / 76 MB | 40 / 43 / 41 MB |
| `--version` of the server, warm | 90 ms | 80 ms | 40 ms | 60 ms |
| Security fixes until | 2028-04-30 | 2029-04-30 | no dated line found | no dated line found |
| Licence | MIT and permissive parts | the same | **links LGPL-2 code** | MIT; parts not checked |
| macOS needs | 13.5 | 13.5 | 13.0 | 12.0 |
| Linux needs | glibc 2.28, libstdc++ | the same, and **libatomic** | not checked; has musl builds | not checked; glibc builds only |
| Signed, hardened and notarized by its makers | yes | yes | yes | yes |

- **Bun** is out: D11 allows no LGPL. It also downloaded a package from the
  npm registry by itself, at run time, because an optional one was missing.
- **Deno** is smaller unpacked, but the tool server's makers don't support
  it. It also wrote caches and an update check into the home folder.
- **A Node single executable** holds the same runtime, so it is no smaller.
  It needs the server bundled into one file, although the server loads
  workers and modules from separate files, and it breaks the makers'
  signature. Reasoned from the package, not tried.
- **musl builds of Node.js** come only from the project's unofficial builds.

Also measured:

- Signed again with the hardened runtime, Node.js needs only
  `com.apple.security.cs.allow-jit`. With no entitlement it crashes at start.
- With Node's permission model on and child processes denied, every call
  still worked.
- Deleting the package's folder under a running server broke its next call:
  it loads modules late. Replacing files in place isn't safe.
- A `node_modules/bufferutil` in a folder above the package was loaded and
  run. `WS_NO_BUFFER_UTIL=1` stopped that.
- Started plainly, as today's `npx` line does, the server has usage
  statistics on, writes `~/.cache/chrome-devtools-mcp` and a telemetry file,
  and by its code asks the npm registry for updates and may send traced pages' addresses to
  Google's CrUX service.

## Choices

**Runtime: the official Node.js 24 program, unchanged.** It is what the tool
server is made and tested for, its licence fits D11 but for one part (question
1), and it has a dated security line. Version 26 is supported a year longer,
but needs `libatomic`, which I expect small servers to lack and nobody can add
there without root. Move to 26 or later before April 2028.

It keeps its makers' signature: the bytes are the same everywhere, one hash
covers them, and Yori signs no JIT entitlement.

**Tool server: `chrome-devtools-mcp` 1.17.0**, the whole npm package. It has no
run-time dependencies: everything is bundled. Its npm provenance names its
makers' repository and the tag `chrome-devtools-mcp-v1.17.0`.

**One compressed package on every path, unpacked into `YORI_HOME`.** The
alternative, loose files in the app and in `/usr/lib`, has them replaced under
a running server, and needs a second way to check and sign them. It costs
134–138 MB in each home that uses the browser, beside the 31–35 MB package.

## The package

`yori-browser-tools-<os>-<arch>.tar.zst`, for `macos-aarch64`, `linux-x86_64`
and `linux-aarch64`. `windows-x86_64` is a reserved name; nothing builds it.

```text
MANIFEST        first: a format line, then "<sha256> <mode> <size> <path>",
                sorted, one line for each other file
node            the runtime
server/         the npm package, as published
licences/NODE   Node.js's licence file
licences/NOTICE both versions, and where the source of each part is
```

- The **tools id** is the manifest's SHA-256. `yori` holds the id for every
  platform, since it also serves servers of another kind.
- 410 files. Trial packages at zstd level 19: 30.9 MB (macOS), 35.1 MB (Linux
  x86_64), 35.0 MB (Linux arm64). gzip would add about 10–13 MB to each.
- Limits, for the build and the unpacker: 45 MB packed, 180 MB unpacked, 1,000
  files, a 256 KB manifest.
- Each is a line in the signed `SHA256SUMS`. They aren't added to
  `yori_release::JOINT`: that would make a new `yori` refuse every earlier
  release. The pipelines refuse a release without them instead.

**Pins.** `crates/browser-tools/pins.toml` holds both versions, the SHA-256 of
each official Node.js archive, the npm package's SHA-512 and the three ids. The
build takes only those bytes. Entries are sorted, with no owner or time. The id
covers content, so another compressor changes nothing that is checked.

**Taking in a new version:** `just browser-tools-pin <server> <node>` fetches
both, checks Node's published checksums and the npm integrity, and rewrites the
pins. A person checks Node's signature on its checksums and the npm provenance,
then reviews the diff of the recorded tool list. Take a server version at least
a week old, unless it fixes a security problem.

`just browser-tools-outdated` says if the pinned Node.js line has a newer
security release. It is a step of every release: that line had five in the
six months to December 2026.

## State

| What | Where | Written by | Forgotten |
|---|---|---|---|
| Unpacked tools, 0700 | `YORI_HOME/browser-tools/<id>/` | `yori browser tools --get`, `yori browser mcp` | when a daemon starts that wants another id and nothing uses it |
| Use lock | `browser-tools/<id>.lock`, shared while a server runs | `yori browser mcp` | with its folder |
| Work lock | `browser-tools/work.lock`, exclusive | whoever fetches or unpacks | stays |
| A part download | `browser-tools/<id>.part` | `yori browser tools --get` | when it is complete or refused |
| Package beside `yori` | `Yori.app/Contents/Resources/`, `/usr/lib/yori/` | the app's packages | with them |

At most the wanted tools, those still in use, and one download are kept.

## Getting them

`yori browser tools` says the versions, where they are and whether they check
out. `--get` gets them, from the first of:

1. `--from <file>`, or `--from -` for standard input;
2. the package beside the real `yori`, links followed;
3. in a local build, `~/.cache/yori/browser-tools/`;
4. in a release build, its own release: the signed list first, then the package,
   checked against it.

Then, whatever the source:

1. Take the work lock. If the tools are there and check out, stop.
2. Refuse a machine that can't run them, before downloading: macOS before 13.5,
   or no glibc loader where the runtime expects it. An older glibc is found by
   step 4.
3. Unpack into `.new-<random>`. The manifest comes first and must hash to the
   id. After it, only files it names are accepted, once each, with their exact
   size and hash: no links, no other paths. All of them must arrive.
4. Run `node --version` there. If it fails, say why, and remove the folder.
5. Sync, and rename it to `<id>`. A damaged `<id>` is renamed aside first.

A download has a limit on stalling (30 s without data), not on its whole
length, and continues a part file once. If the hash is then wrong, the part
is removed and fetched afresh one time.

| Path | What happens |
|---|---|
| App on macOS, `.deb`, `.rpm` | The package is beside `yori`. The first `yori browser mcp` unpacks it. No network |
| `yori update`, for a `yori` alone | Once the new build is checked, and before it replaces this one, **the new build** runs `browser tools --get`. So the build that knows the id fetches it |
| `yori update` inside the app | They come in the disk image |
| `yori connect` | After the build is put in place and before its daemon starts, the server runs `browser tools --get`. If that fails, this machine gets the server's package and sends it over SSH to `browser tools --get --from -`. Its plan has a line for it, with the size. It also happens when the build there is the same |
| Update from 0.2.1, whose `yori update` knows nothing of this | The new daemon runs `browser tools --get` in the background as it starts |
| Any failure above | It is said. The daemon tries again as it starts and then hourly |

The daemon downloads only in a release build with no package beside it, and
never with `check_for_updates = false` (question 3).

**Matching.** `yori` wants one id, so an updated `yori` never runs old tools and
an old one never runs new. When a release doesn't change the pins, the id is the
same and nothing is fetched. After a rollback, the older `yori` gets its own
again by the same steps.

**Removal.** A daemon, once started, removes each id it doesn't want whose use
lock is free, and leftovers a day old. `yori connect --uninstall` removes them
with the home.

## Running them

`yori browser mcp`, once its terminal is verified as today:

1. Take the shared use lock, then check every file against the manifest and that
   nothing else is in the folder. Hashing 134 MB took 0.23 s and unpacking
   0.35 s here; a slow server will take longer.
2. If they are missing or damaged and a package is beside `yori` (or, in a local
   build, in the cache), unpack it now.
3. Otherwise serve no tools. The reason goes in the reply to `initialize` as
   `instructions`, which the agent reads, and on standard error:

| State | Said |
|---|---|
| Being fetched now | "Yori is fetching the browser tools on this machine. Start this agent again in a minute." |
| Missing | "The browser tools aren't on this machine. Run `yori browser tools --get`, then start this agent again." |
| Damaged | the same, with "are damaged" |
| Can't run here | "The browser tools need glibc 2.28 or later (or macOS 13.5), which this machine doesn't have." |

4. Otherwise start:

```text
node --permission --allow-fs-read=* --allow-fs-write=* --allow-worker
     --no-global-search-paths
     server/out/Default/gen/src/bin/chrome-devtools-mcp.js
     --browserUrl <url> --no-usage-statistics --no-performance-crux
```

The environment is made afresh: `HOME`, `TMPDIR`, `LANG` and `LC_*` as they
are, `PATH=/usr/bin:/bin`, and

```text
CHROME_DEVTOOLS_MCP_NO_USAGE_STATISTICS=1
CHROME_DEVTOOLS_MCP_NO_UPDATE_CHECKS=1
CHROME_DEVTOOLS_MCP_NO_CONFIG_DISCOVERY=1
WS_NO_BUFFER_UTIL=1
WS_NO_UTF_8_VALIDATE=1
```

So `NODE_OPTIONS`, `NODE_PATH`, a `cd4a/config.json` of the person's and
`YORI_TERMINAL_TOKEN` never reach it. This exact form was started here: it
listed its 38 default tools and wrote nothing in the home.

**Its end.** `yori` passes the agent's input on through a pipe it holds, and the
server writes straight to the agent. If the agent closes its end, or `yori` dies
in any way, the server reads the end of its input and exits. It took under 0.1 s
here.

`--mcp-cmd` runs as today, with the person's environment and none of this.
The command `yori browser open` prints, and the `mcp_command` and `mcp` fields
of its JSON, become `yori browser mcp --session <id>` in place of the `npx` line.

## Messages

None in the protocol. `yori connect`'s events keep their steps: the tools' lines
go in `copy`, which every released app shows.

## How it fails

- **Killed while downloading:** the part file is continued. **While
  unpacking:** `.new-…` is removed later, and `<id>` is there whole or not at
  all.
- **Changed on the way, or a hostile mirror:** refused by the signed list, and
  again by the id. **A hostile package:** can only produce files `yori` already
  knows.
- **Disk full:** said, and the folder removed. The update goes on.
- **Two at once:** the second waits on the work lock, then finds them done.
  `yori browser mcp` waits at most 10 s for an unpack, and not for a download.
- **No network on the server:** sent over SSH. If this machine has none either,
  it is said, with the command to run later.
- **An app replaced while a server runs:** its files are in the home, so it
  carries on.
- **Two `yori` of different versions in one home:** each uses its own id. The
  daemon keeps only its own, so the other unpacks again.
- **A program running as the person** can change the files after the check, or
  run its own. This is no barrier to it, and isn't claimed as one.

Not covered: Alpine and other musl systems, glibc before 2.28 and macOS before
13.5, where `yori` works and these tools don't. The server fetches source maps
from the agent's machine, not through the browser, as it does today.

## The release

The daemon's `release.yml`, in order:

1. **`browser-tools`**, new: read-only, no secrets, Linux. It downloads by hash,
   builds the three packages and fails if an id isn't the committed one.
2. **`browser-tools-run`**, new: read-only, on Linux x86_64, Linux arm64 and
   macOS arm64. It takes the built `yori` and package, runs `--get --from`, and
   compares the tool list with the recorded one.
3. **`draft`** and **`crates`** also need both. `draft` adds the three files.

The app's repository, in order. Its own M10h gate names no task for this, so it
goes in that gate's "Open during build" first:

1. `.github/release-assets`: 10 files become 13.
2. `daemon-inputs.yml`: waits for six files, and hashes and hands on six.
3. `yori-app-install`: `bundle` and `stage-linux` take the package.
4. `macos.yml`, `linux-packages.yml`, `build-linux-packages.sh`: put it in place.
5. `build-dmg.sh`: expects it in `Resources/` and compares it with the checked
   draft, as it does `yori`.
6. `verify-release.yml`: on the Mac, the `yori` in the image unpacks and runs the
   tools in a scratch home, with quarantine set.

No job gains a permission or a secret. By 0.2.1's sizes, the disk image goes
from 39 to about 70 MB, the `.deb`s from 30 and 29 to about 65, and the `.rpm`s
from 44 and 46 to about 80.

**`yori-setup` needn't be published.** Only `yori-daemon` and `yori` use it, and
neither is published. Set `publish.workspace = true` in its `Cargo.toml`, which
means false here, as those two do. No crate of this task is published either, so
the release needs no new crate on crates.io.

**By hand, the owner:** decides question 1 before anything ships; has
Apple notarize one trial image with the package inside, with their own key and
before the tag; and gives the two approvals each release already needs.

## Development and tests

`just browser-tools` builds this machine's package into
`~/.cache/yori/browser-tools/`, and `--all` every platform's, for `yori connect`
from a local build. `just install` runs it, then `--get`. A build without it says so.

Tests use a small stand-in package whose `node` is a stand-in tool server. Only a
debug build takes its id, from `YORI_BROWSER_TOOLS_ID`, as with
`YORI_RELEASE_KEY`.

- Unpacker: a changed byte, a missing, extra or repeated file, a link, `..`, an
  absolute path, a wrong size, another manifest, each limit, a cut stream.
- Store: killed at each step; two at once; a full disk; removal while in use.
- Source order; a stalled, cut, changed and refused download;
  `check_for_updates = false`; a machine that can't run them.
- Running: a poisoned `NODE_OPTIONS`, `NODE_PATH`, `PATH`, config file and parent
  `node_modules`; `npx` and `chrome-devtools-mcp` on `PATH` never run; the
  environment is exactly the list above; `yori` killed with SIGKILL, and the
  server ends; each message for missing tools.
- **The tool list:** the real package's `tools/list`, compared with
  `crates/browser-tools/recorded/tools.json`. This is what catches a changed tool.
- **Proven by, Q4:** a slow test with the real package and a Chromium named by
  `YORI_TEST_BROWSER`: `PATH=/usr/bin:/bin`, in a network with loopback only, list
  the tools and open a page. Then change one byte and see it refused.
- **Proven by, Q5:** `yori connect` scenarios to a server with internet access and
  without it, then a stand-in agent there opening a page. And an update from
  0.2.1 by its own `yori update`.

## Tasks, one after another

1. **Pins and packages.** `crates/browser-tools` (`pins.rs`, `manifest.rs`,
   `package.rs`) and the tool `crates/browser-tools-pack`; the recipes. Ends with
   the packages run on real Linux x86_64 and arm64, which nobody has done yet.
2. **Store.** `store.rs`, `check.rs`, `runs_here.rs`.
3. **Running.** In `crates/yori/src/browser/`: `tools.rs` and `tool_server.rs`. The
   default in `mod.rs` and `cli/browser_command.rs`; `instructions` in `mcp.rs`;
   the printed command in the daemon's `browser_cdp.rs`. The browser now works
   without Node.js from a local package.
4. **Fetching.** The package's name and the stall limit in `crates/release`, and
   `yori browser tools --get`.
5. **Update and daemon.** `update/browser_tools.rs`, and the daemon's
   `browser_tools.rs` for the background fetch and removal.
6. **`yori connect`.** `connect/install/browser_tools.rs` and the plan line.
7. **The daemon's release jobs.**
8. **The app's repository**, as listed above.
9. **Docs:** `agents.md`, `command-line.md`, `architecture.md` (the folder),
   `sharing-and-security.md`, `releases.md`, `scenarios.md`, `roadmap.md`.

New dependencies, both MIT or BSD: `ruzstd` to unpack, in Rust alone, and `zstd`
to pack, in the tool only. `tar` and `sha2` are used already.

## Risks

- **Notarization** of an image holding the package is untried. Apple already
  notarized this very `node`: `codesign -R=notarized` accepts it here and refuses
  a re-signed copy. If the image is refused, sign `node` ourselves with only the
  JIT entitlement, in the app's signing job, and give the macOS app its own id.
- **Linux** is unproven until task 1 ends.
- **0.2.1 allows 300 s for a whole download**, and its Mac app will fetch an image
  of about 70 MB. Below about 1.9 Mbit/s that update fails and changes nothing; the
  person then installs the image by hand. It can't be fixed in 0.2.1.
- **Security fixes in the runtime wait for a Yori release.** The server reads only
  the agent's input, what the browser tells it and source maps, and starts nothing.

## Questions for the owner

All four answered 2026-12-28, in the gate's **Open during build**:

1. **Two licences outside D11's list** (`axe-core` MPL-2.0 and `minimatch` Blue Oak 1.0.0): **A** — allowed for the separate browser tools package only, recorded as **D36** in `docs/decisions.md`, with licences and upstream source links in the package.
2. **Addresses sent to Google's CrUX service** by performance traces: **A** — off (`--no-performance-crux`).
3. **Daemon downloading missing browser tools in the background**: **A** — yes, never when `check_for_updates = false`.
4. **Alpine/musl and glibc before 2.28**: **A** — state plainly that the browser tools don't run there; no unofficial musl builds.

## Review

Reviewed 2026-12-28, before any code. The promises, the check of every file
against an id built into `yori`, and a folder for each id stand. The questions
above are in the gate's "Open during build"; question 1 is answered before
anything ships. The app's part is said in words here, and in full in the app's
repository.

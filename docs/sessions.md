# Sessions and terminals (the daemon)

Status: terminals on one machine are **Built**, and so are their screens
(`crates/vt`, M2), the holders that keep programs running across daemon restarts,
sessions of many terminals with members, roles and transport grants (see Sessions),
the snapshot and events a subscriber is told of them (see Sessions),
control per terminal (see Sessions),
persistence and keep: exited terminals staying listed, kept terminals
coming back, the sessions file (see Sessions, Exited and
kept terminals),
and exec, files and put on this machine (see Other machines),
looking at a terminal, asks and how they end, handing back, role changes
and each session's history (see Sessions, The
session history), and agents' status for every subscriber, each person's
seen, helpers and `send`'s rules.
The rest is **Draft**.

## Decided for M3

Settled on 2026-11-04. Each stays **Draft** here until built.

- **A session** is a named set of terminals on one machine, in the order
  they were started, with its members and their roles; no tabs or panes
  yet. A terminal never moves to another session, but for a session's Owner taking one out of a shared session into a new private session of their own (**built**: Sessions, "Taken private"); a session with
  no terminals left is removed. **Built**: see Sessions.
- **Roles:** the transport grants Owner of the machine or a role in some
  sessions; a connection joins a session and is a member with the role
  its grant gives there (D18). Owners start and end any terminal;
  Editors start terminals and end the ones they started; Viewers do
  neither. **Built**: see Sessions.
- **Watching and driving are per terminal:** one member may drive several
  terminals, each following its own driver's size. **Built**:
  see Sessions, Members and control.
- **An exited terminal stays listed** with its last screen until removed,
  at most 32 per session (the oldest goes first); its listing changes
  before `Exited` is sent. A lost one leaves the list.
  **Built**: see Exited and kept terminals.
- **State:** `state/sessions.state` keeps sessions, terminal records, the
  exited terminals and the event `seq`; members aren't kept.
  **Built** without the `seq`: the
  event epoch and `seq` are carried across a planned restart in
  `state/restart.state`. Who started each terminal is kept from
  M4: see Sessions.
- **Events:** a subscriber gets a snapshot of the sessions it may see and
  the `seq` it reflects, then every change; it resumes after a `seq` while
  the last 1024 events are kept; a crash starts a new epoch.
  **Built**: see Sessions.
- **Keep:** a kept terminal whose program is gone without ending by itself
  comes back as a login shell or [resumed chat](kept-chats.md) in its last known folder when the
  daemon next starts. **Built**: see Exited and kept
  terminals.
- **exec, files, put** as in "Other machines" below, with its bounds.
  **Built**, on this machine, and on another over
  QUIC.
- **Holders:** a daemon releases at once each terminal it won't watch, and
  the hold cap becomes 30 s (**Built**: Lifetime and recovery). The
  daemon strips OSC 52 clipboard queries from output and redraws (**Built**:
  Screens).

## Terminals

- A terminal is one program in a PTY, in one session for its whole life.
  It has an id (unique on its machine, never changing), a number in that
  session (1 for the first, then in start order, never reused there), an
  optional name given when it starts (unique in the session, never a
  number, not starting with `#`, without `/`), the command, working
  directory, size, title, and its **foreground program**. Built:
  the id, the number, the name and the command; the foreground program
  since M5b; the rest is Draft.
- Its **foreground program** (Built) is the leader
  of the process group in its PTY's foreground, by name only: the file
  name it was run by (`vim`, `sleep`, `zsh`; on macOS from `argv[0]`,
  so a `claude` linked to `versions/2.1.319` is `claude`), and, for an
  interpreter on a short fixed list (`node`, `python3`, `bun`, `deno`,
  `ruby`), the file name of the script it runs. Never its pid or arguments
  (arguments can hold secrets: `mysql -p…`, tokens).
- Its **folder** is the one its program last reported (OSC 7), else the
  one its foreground process is in, as the system says (a plain `bash`
  reports none, and is still listed in the folder it `cd`s to), else the one
  it was started in. The holder reads the foreground process's folder with
  its foreground program (above), and the listing changes as it does for a
  title, at most once per 100 ms. Its holder reads it
  only after output (or the program's start), at most once a second per
  terminal and once more a second after the last such read, so an idle
  terminal costs nothing; the listing changes only when it does. It is
  listed while the program runs, to whoever may see the terminal (D18),
  and shown by `yori ls`; the app matches it to the agent catalog for the
  pane bar's icon. protocol.md, Events and snapshots, has the
  rules for each name.
- Its **agent status** (agents.md, Status
  reporting): the program's own status record, with its words, how long
  its state has held and who started the terminal, is in its listing for
  everyone who may see it (D18), attached or not, changing at most ten
  times a second; its records go when the program ends, and when the
  program that wrote them, run from the terminal's own (a tool from the
  shell), has ended.
- What each person has **seen** of its agent:
  the highest of its turns one of their clients has said it viewed, per
  person (D26), never lowered and never past the turns counted, told only to
  that person, kept in its record in `terminals.state` (so a restart and a
  crash keep it; after a crash its agent's turns count on from the turns
  written with it), forgotten for a person no longer trusted, and gone with
  the terminal.
- The agent's **conversation** its program runs (product.md, Conversation),
  when `Create` or `Start` said one: in its listing while the program runs,
  kept in its record in `terminals.state` (state format 14) so a planned
  restart keeps it, and ended with its program. A kept terminal that comes
  back as a shell comes back without it. The daemon checks it before
  anything starts: its id at most 64 characters of printable ASCII without
  spaces, its program a catalog id (lower-case letters, digits and `-`,
  at most 32), and its id one whole argument of the command, so the
  value and the command never disagree. A conversation runs in at most
  one terminal of the machine: a start of one that runs here (listed, or
  only in the records of `terminals.state`, as one whose holder hasn't
  answered yet since a crash is), or is being started, is refused ("that conversation is running in api/2"),
  checked and its place taken in one step under the sessions' lock, as
  a member's terminal count is, so of two starts at once
  one starts. An agent run by hand outside Yori with the same id is a
  known limit: the daemon can't know of it.
- Its **ports** (Built, M8f): the TCP ports its processes listen on,
  with the address each listens at, told to an Owner of the machine
  only, never to a member (protocol.md, A terminal's ports). Its
  processes are those in its cgroup (Limits, below; at most 4096), or,
  without one, its program and every process descended from it, or,
  while its program isn't known, those carrying its terminal token
  (Lifetime and recovery); a lookup that finds more than 4096 fails
  rather than tell part. Not told: a server run under `sudo`, a port
  Docker publishes, a process that leaves the program's tree without a
  cgroup (`(server &)`, `setsid`), and one moved out of its cgroup
  (`systemd-run --scope`). The daemon looks them up a quarter second
  after its program starts or writes output, at once as it takes a
  running one over, and when a process holding one of them ends, at
  most once a quarter second, never on a timer: an idle terminal costs
  nothing. They are listed while its program runs, and gone once it has
  ended; a lookup that fails leaves them as they were told.
- Its **address** is `<session>/<terminal>`, the terminal by name or by
  number (`pair/build`, `pair/2`), or `<session>` alone when the session
  has exactly one terminal. An address naming one of several is refused,
  listing them; nothing ever picks one. An id
  (`#9e3779b97f4a7c15`) works too (see Sessions).
- Default program: the user's login shell. `TERM=xterm-256color`.
  `YORI_SESSION` (the session's name) and `YORI_TERMINAL` (the terminal's
  name, or its number when it has none) are set when it starts, so
  programs (and agents) can find themselves (Built; names never
  change). `YORI_TERMINAL_TOKEN` (Built, M2) is the terminal's
  token: 128 random bits, different for every terminal, that everything
  the program starts inherits, so it ends with the terminal (see Lifetime
  and recovery). `YORI_PROGRAMS` (Built) names `YORI_HOME/bin`, which
  holds only `yori` and is first on `PATH`, so everything in a terminal
  finds the `yori` this daemon was installed as. At a zsh, bash or fish
  prompt it is put first again after the person's startup files. With
  `YORI_SHELL_INTEGRATION=0` it is only on the `PATH` the program starts
  with, and `YORI_PROGRAMS` isn't set. Otherwise it gets the holder's environment (the
  daemon's), except `YORI_BIN` and `YORI_APP_YORI`, which say which
  `yori` the app and the client crate run: no terminal or exec ever gets
  either, even one that asks for it, so a `yori`, `just scenarios` or an
  app started inside a terminal never runs the build its daemon was
  started with (the holder's spawn,
  `NEVER_PASSED_ON`).
- States: **running**, **exited** (with exit code or signal), **lost**
  (the program disappeared without an exit status, e.g. its holder died).
- An exited terminal stays listed with its last screen until removed, so
  panes don't vanish and people can read what happened (Built:
  removed by an Owner or the Editor who started it, at most 32 per
  session; see Sessions, Exited and kept terminals).

## Screens

- The daemon parses every terminal's output into its **screen**
  (`yori_vt::Screen`, libghostty-vt, D14) with scrollback (default 10,000
  lines). Joining sends the current screen as a **redraw** (in `Attached`);
  falling behind sends a fresh redraw (`Screen`). A pane that shows a
  terminal for the first time also asks for its **history** (below).
- **One redraw per screen state**. Every
  client keeps its own screen with libghostty-vt and is sent bytes: a
  redraw, then live output. The redraw is the same for every receiver, so
  the daemon builds it once per state of the screen (the output it
  reflects, its size and every resize), the first time someone needs it,
  and every joiner or member who fell behind at that state shares it. Two
  guards keep it from ever being sent for another state: any output (which
  is also how modes change) or resize drops it, and its key (the output
  offset, the size and the count of resizes) is checked against the
  screen's every time it is used. The next one is built when someone next
  needs it, so a terminal nobody joins builds none, and one keeps at most
  one redraw (up to a message's 16 MiB) until its screen next changes.
  Redraws and output are shared bytes (`bytes::Bytes`): one
  copy in memory however many connections it is queued for (settled in
  protocol version 4). Preparing the receiver for it is the client's job
  (the app starts the pane from a fresh screen; `yori attach` clears its own
  alternate screen), so it never depends on who receives it.
- **A member who falls behind gets the latest redraw, never a backlog**
  (protocol version 4). Each attached terminal is on a
  channel of its own with 1 MiB of **credit**, which the client grants
  back as it shows what it was sent. Output that doesn't fit in what is
  left isn't sent: the channel is behind, and its output and presences are
  dropped until the client has caught up (granted back everything it was
  sent). Then it gets the redraw of the screen as it is now (sent whole),
  then a `Presence` (the size and who drives may have changed in what was
  dropped), both taken under the terminal's lock, then live output again.
  So at most a channel's credit is ever queued for it. A
  member whose connection is too slow to take its terminal's events (the
  1024 waiting for it overflow) is caught up the same way. One slow
  channel holds up no other, and a program never waits for any of it
  (protocol.md, Credit).
- A terminal is at most 1000 columns by 500 rows: the ceiling. A `Create`,
  `Attach` or `Resize` asking for more is **held at the ceiling**, not
  refused: the terminal and its PTY take the most they can in each direction
  that asks for more (2000 × 24 gives 1000 × 24), and `Attached` and
  `Presence` say the size it really is, which the client then fits (see
  Size). Only a size of 0 columns or rows is refused, with an `Error` ("a
  terminal needs at least one column and one row"), and changes nothing. The
  daemon holds the size before it reaches `crates/vt`, which still refuses
  anything above the ceiling itself.
- A redraw must fit in one message. If it doesn't (a big screen whose cells
  are all styled differently), a program on the alternate screen loses the
  primary screen behind it first; if it still doesn't fit, a joiner gets an
  `Error` ("the screen is too big to send") and stays out, and a member who
  fell behind gets that `Error` and carries on with live output. The
  connection is kept either way, and any message that can't be sent is
  logged and replaced by an `Error`.
- If the terminal library fails part-way through a resize (it ran out of
  memory), its copy of the screen is never touched again: the screen is
  rebuilt at the old size from a redraw taken just before (losing its
  scrollback), or, if even that fails, reads as blank from then on.
- Output is applied to the screen and broadcast under one lock. This is the
  invariant that makes late join correct; keep it. A redraw is built (or
  the one already built for this state is taken) under the same lock as
  the subscription to the output after it, so the two always agree.
- **Clipboard reads never reach a client**. Under
  that same lock, each terminal's output goes through a filter
  (`yori_vt::clipboard`, the one `yori attach` uses too) before it is
  broadcast. A read is whatever libghostty-vt's parser would act on as one:
  an OSC 52 whose data is `?`, with any selection or none (`ESC ] 52 ; c ;
  ?`), or an OSC 5522 (kitty's clipboard protocol) with `type=read`; opened
  by `ESC ]` or by a bare 0x9D outside ground and strings (inside a CSI,
  say); with the C0 bytes an OSC ignores (all but BEL, CAN, SUB and ESC)
  skipped wherever they are; ended by BEL or by an ESC. The filter follows
  the parser's state over the whole output to know when an OSC opens, holds
  it back from there (at most 4102 bytes, most of it the metadata of an OSC
  5522) until it can tell, and then either sends it on
  or drops all of it, to its end, however the program's writes split it.
  A dropped read ended by BEL becomes a bare ST, which does nothing; one
  ended by an ESC keeps that ESC (it starts what follows), so whatever was
  open before the read ends on every receiver as on the daemon's screen.
  One opened by 0x9D keeps that 0x9D as an empty OSC before its end, so
  what it cut short (an APC, say) is cut short, not run, on every
  receiver too.
  It also drops what only another terminal might read: a selection of up
  to 16 bytes, a read followed by 0x9C (8-bit ST), and an OSC 5522 whose
  metadata is too long to read. Writes and everything else pass unchanged
  and in order. The screen still gets every byte; only what clients are
  sent is filtered. A redraw ends with the screen's unfinished sequence
  (below): while an OSC is held back or dropped, that end becomes a bare
  ESC, where members' terminals are, so a joiner gets exactly what members
  already there were sent, and live output is the same for both. A screen
  restored after a restart primes its filter with its unfinished
  sequence. A redraw never holds a read members weren't sent. `yori
  attach` keeps the same filter as a second line (command-line.md).
- The screen model and the app use the same library, so a redraw looks
  identical to the live output it stands for (D14).
- Programs can't resize the screen (80/132-column switching is undone at
  once): its size is always the PTY's, which follows the driver.

### What a redraw carries (D16)

A redraw is escape sequences that recreate the screen on any receiving
terminal, whatever it showed before. In order:

1. **A reset of the receiver:** what a soft reset (DECSTR) resets, done
   part by part (pen, margins, character sets, saved cursor, protection),
   every mode a program can set back to its default, the Kitty keyboard
   flags and modifyOtherKeys, any open hyperlink, then the screen is
   cleared. The receiver stays on the screen it is on (primary or
   alternate) and keeps its own scrollback, so a client that draws on its
   own alternate screen (the CLI) keeps it, and nobody's terminal history
   is wiped. Modes that are a person's keyboard preferences (autorepeat,
   backarrow, Alt/NumLock handling) are left alone, and so is a person's
   **look**: the palette, the default
   colours (OSC 10/11/12), the cursor shape and blinking (DECSCUSR, mode
   12) and alternate scroll (mode 1007), so a theme set by escape
   sequences survives attaching. (DECSTR itself isn't sent: it resets the
   palette and cursor shape too.) A fresh receiver has the defaults
   already; preparing any other receiver is its client's job: the app
   starts each pane from a fresh parser, and `yori attach` puts back the
   person's own look and clears its alternate screen first (command-line.md).
2. **What the program set:** the title (OSC 2, empty clears it), the working
   directory (OSC 7), the default foreground, background and cursor colours
   it changed (OSC 10/11/12), only the palette entries it changed (OSC 4),
   and the cursor shape (DECSCUSR) if it isn't the default. Its blinking
   and alternate scroll come with the modes (part 4) when the program
   changed them. A setting the program changed and then set back isn't
   written, so on a receiver with its own look that setting stays the
   person's.
3. **The primary screen, while a program is on the alternate screen,** so
   that when the program leaves, the shell's screen comes back.
4. **The visible screen:** every cell with its text, width and style;
   hyperlinks; soft wraps (so a later resize reflows the same lines); modes;
   scroll region; tab stops; character sets; the cursor's position, pen,
   pending wrap and visibility.
5. **An unfinished escape sequence or character,** if the output stopped in
   the middle of one (up to 64 KiB), so the live output that follows
   completes it on the receiver too. A longer one (a big clipboard write cut
   by the join) is replaced by an OSC string that does nothing (`ESC ] -`),
   so its rest is swallowed on the receiver rather than printed, and never
   read there as a numbered OSC (a clipboard query, say). An unfinished
   start of a clipboard query is left off (see Screens).

A redraw holds only the visible screen (and the primary screen behind an
alternate one). Its size follows the screen's size and how varied its
styles are: a few bytes per cell of plain text, tens of bytes per cell when
every cell is styled differently, so the biggest, densest screens don't fit
the 16 MiB frame limit (see above).

**Scrollback isn't carried in a redraw.** The receiver keeps its own
scrollback and gets none of the screen's from the redraw (a pane attaching
for the first time asks for it apart, as history: below), so when a session grows taller (its driver's window
does) and the screen pulls rows back down from its history, those rows
aren't on the receiver: it shows blank rows there until the program
redraws. Also not carried: a cursor position the program saved (DECSC),
the title stack, the last character printed (which REP repeats), which
cells are protected (DECSCA or SPA/EPA: a selective erase on the receiver
erases them), and a single shift (SS2, SS3) waiting for the next
character. A cell
with only a background colour under a cursor waiting to wrap at the right
edge comes across without its background.

A cursor waiting to wrap comes across wherever it is, not only at the
right edge: the terminal library keeps the wait when a back tab (CBT)
moves the cursor left from the edge, and starts one at a right margin
(DECSLRM). The library's formatter writes such a cursor with a plain
position, which drops the wait, so the redraw makes the wait on the
receiver before the cells (a tab stop at the cursor's column, a space
at the right edge, a back tab, DECSC) and ends with DECRC instead of the
position, checking the result on a fresh terminal first. That DECSC
replaces the receiver's saved cursor, which is otherwise the reset's
(home, with the default pen, as for a program that never saved one): so
after such a redraw, a restore the program never saved for (DECRC,
`CSI u`, or leaving mode 1049 while on the primary screen) puts the
cursor back where the redraw left it, still waiting to wrap, instead of
home, and the next character scrolls the receiver. The library's
formatter does the same when the cursor waits to wrap at the right edge
over a blank cell. One case isn't
carried: the primary screen's cursor saved by mode 1049, if it was
waiting to wrap away from the right edge, comes back without the wait
when the program leaves the alternate screen (the copy the primary
screen is drawn from is the library's snapshot, which keeps a wait only
at the right edge).

Soft wraps are carried unless a wrapped line's next row starts with erased
cells: the terminal library writes those as a cursor move, which can't
wrap, so each redraw's cells are checked on a fresh terminal, and if the
text differs the soft wraps are written as line breaks instead (the text
and cursor stay exact; a later resize doesn't rejoin those lines). After
the primary screen behind an alternate one, the redraw enters the alternate
screen and puts the scroll region, left and right margins, origin mode,
autowrap, insert mode, pen and protection back, so the alternate screen's cells land
where they were. The library formats only the active screen, by design;
its upstream pull request #14815 adds a formatter for either screen. Once
that is in the Ghostty we pin, the primary screen could be formatted
directly instead of from a snapshot copy that leaves the alternate
screen: a possible simplification of D16's fixes.
`tests/props.rs` in `crates/vt` feeds random output (editing, scroll
regions, tabs, wide characters, modes; and, in a property of its own,
soft-wrapping text mixed with every cursor move, margins and origin
mode) and checks that a redraw shows the same text and cursor, and keeps
doing so as the same output follows.

A redraw while a program is on the alternate screen copies the whole
terminal, scrollback included, to draw the primary screen behind it. That
takes about 5–100 ms (more for wider lines and more scrollback), under the
session lock (output waits). Since a redraw is built once per screen
state, that is paid once however many join or fall behind together, not
once per member: 20 viewers joining a program on the alternate screen
over 10,000 lines of scrollback took about 2 ms in all after the first
(about 7 ms, which builds it), where building for each would take about
130 ms (`time_joiners_on_the_alternate_screen` in
`crates/daemon/tests/sharing.rs`, run with `--ignored`).

### History before attaching

Built (protocol.md, History before attaching). An
`AttachWithHistory` gets, before the redraw, the newest rows of the
screen's scrollback (the primary screen's, also while a program is on the
alternate one): at most 10,000 lines and 4 MiB, the oldest left out past
either, as text with colours and attributes and soft wraps kept
(`yori_vt::Screen::history`). The lines asked for are rounded up to 100,
1,000 or 10,000, and it is built once per screen state and rounded number
(shared by everyone who asks then, and dropped with the redraw on the
next output or resize), so attaches asking for other numbers of lines
can't make it be written out again and again. It is of the same screen
state as the redraw: under the terminal's lock only a snapshot of the
screen is taken (about 5 ms for 10,000 rows at 80 columns, 16 ms at 200,
in a debug build), and the rows are written out from it on a blocking
thread, not on the daemon's async threads, before the channel sends
anything. Writing out the biggest (10,000 rows at 200 columns, 2.1 MB)
takes about 50 ms in a release build, 22 ms at 80 columns, checks
included (`time_the_biggest_history` in `crates/vt`, run with
`--ignored`); that terminal's output no longer waits for it. The
formatter writes erased cells at the start of a wrapped row's
continuation as a cursor move, as for a redraw, so rows that fit in 4 MiB
are checked on a fresh terminal and written with a line break at every
row when the text would differ; rows too long for it are written out once
and fewer tried, never checked. It goes in pieces within the channel's credit, and no more
after 10 s. The app's panes ask for it whenever they attach (each pane
attaches its terminal once); a reconnect never does, since the pane's
screen keeps its own.

### Scrollback limits

Each screen keeps at least the configured number of lines (10,000 by
default; `scrollback` in `config.toml` later). libghostty-vt drops history a
whole page at a time (a page holds about 46,000 cells), so the line limit is
set to the configured lines plus two pages' worth of rows at the current
width, and updated on every resize: a screen keeps between 10,000 and about
11,200 lines at 80 columns. There is no byte limit; memory follows the
lines kept and the width. The alternate screen has no scrollback.

## Size

Each terminal has its own **driver's** window size (held at the ceiling,
see Screens), and only that driver's (one member driving two terminals
gives each the size of their window on it): a watcher's window never resizes it, and
it is never "the smallest window wins". Every other member fits the
driver's size on their own device: the app and, later, mobile scale or
pan it (the native app shows "screen is 120×40"); `yori attach` in a
smaller terminal shows the part that fits, following the cursor, with
"screen is 120×40, cropped" in its title (command-line.md).
`Attached` and `Presence` always say the size the terminal really is; a
new driver's size is announced under the session lock, before any output
at that size. When nobody drives, the size stays as it was; when someone
takes control, it takes theirs. A driver's size given while the terminal
is unreachable, or while the daemon is connecting to its holder again,
reaches it when its holder answers. Driving is between
people (D26): when the person who drives has several connections on it
(the app and a `yori attach` window, two devices of the machine's
owners), it has the size of their **lead**, the one that last sent a key,
or a size while it looks at the terminal (a focused pane, a `yori
attach` window); another of theirs only fits it, as a watcher does, until
it types or is resized while looked at.

## Lifetime and recovery

- Terminals keep running with nobody attached. That is the point.
- **Programs run in holders** (Built in M2; architecture.md,
  Holders): one holder process per daemon version, outside the daemon, so
  restarting or losing the daemon doesn't end them. Each holder keeps the
  last 1 MiB of every terminal's output, numbered by byte offset.
- **Flow control**: while a daemon is
  connected, a program can't get more than 1 MiB ahead of what the daemon
  has been sent; past that it blocks on its next write, as it would on a
  slow terminal, until the daemon catches up. Live output is never lost,
  but a stalled daemon stalls its programs (as in M1, where the daemon
  read the PTYs itself). That holds from a program's very first byte: a
  new terminal starts watched from offset 0 for the daemon that asked for
  it, until that daemon watches it itself (or goes). And from the moment
  a daemon connects to a holder (a planned restart's new daemon, or one
  started after a crash) until it watches each terminal, the holder
  holds that terminal back from the oldest output it still keeps, so a
  planned restart never loses output once the new daemon is there:
  programs pause briefly instead. A terminal the daemon can't show (no
  screen could be made for it) it **releases** at once (`Release`), so its program runs on without
  waiting. One it neither watches nor releases (a daemon that hangs) runs
  on after 30 s, a safety net only; a holder of legacy before revision 4
  still holds it for its own 5 s. With no daemon connected
  (between the old daemon letting go and the new one connecting, or
  after a crash), programs run freely and the holder keeps the newest
  1 MiB.
- **One daemon per home.** A daemon takes `YORI_HOME/daemon.lock` before
  anything else and holds it for its life; a second one refuses to start
  ("a daemon is already running for this home"). Holding it, a daemon
  checks that the lock is still the home's lock file (a home removed, or
  removed and made again, while it waited has another) and that nothing
  answers on the home's socket before it takes that socket for a dead
  daemon's; if either fails it refuses to start, so it never cuts off
  another daemon, which would run on with nobody able to reach it. A holder serves one
  daemon at a time: anyone else who says hello to it is told it is busy.
- **Planned restart** (`just install`, `yori restart`, updates): binaries
  are replaced atomically, and each build's holders run from that build's
  own copy of its binary (`YORI_HOME/builds/<build>/yori`, made when its
  daemon starts and removed once its holders have drained), so replacing
  the installed binary never touches a running holder, and a running
  daemon's build never changes; the daemon saves every terminal's full
  snapshot (libghostty-vt's: both screens and all the scrollback, D17)
  with the output position it reflects, and the new daemon adopts the
  running holders, restores each snapshot and replays only the output
  after that position: the screen is exact, **scrollback included**,
  except that a cursor waiting to wrap away from the right edge (after a
  back tab, or at a right margin) comes back without the wait (the
  library's snapshot keeps one only at the right edge; Screens). Terminals keep running; old holders
  drain, and new terminals start in the new build's holder. Attached
  `yori attach` clients reconnect by themselves (and never start a daemon
  of their own meanwhile). The old daemon's lock goes last, as it exits;
  the new daemon waits for it. A program that ends during the restart is
  reported as ended, with its exit code (`yori restart`, `yori holders`).
  A build takes over only if it speaks the protocol major of every holder
  running terminals (or still starting) and reads every file the running
  daemon reads, needing no feature it lacks; otherwise `yori restart` is
  refused, naming those terminals ("end them first") or those files, and
  `--force` changes nothing. A file the running daemon leaves alone (a
  later release's) stays as it is and blocks nothing. Which release is
  newer decides nothing. A `yori restart` of 0.1.1 is refused by a daemon
  of 0.1.2 or later, naming the release it runs ("this machine runs Yori
  0.1.2, whose files 0.1.1 can't read: install 0.1.2 or later"). A daemon
  older than 0.1.1 is left running: `yori restart` exits with 3 and says
  to stop it.
  A snapshot that can't be decoded (damaged, another snapshot format,
  another Ghostty build) falls back to the rebuild from what the holder
  kept, marked approximate; the program is never ended for it. So does a
  restart that misses more than 1 MiB of output (written between the save
  and the new daemon).
- **Restart in place**: a daemon
  its service manager started (`yori daemon --service`, as the user unit
  and launch agent `yori connect` writes run it) restarts the same way,
  saving every screen to `restart.state`, sealing its events and sessions
  and letting go of its holders, but then replaces itself with the new
  build in **the same process** (`execve` of the new build's copy in
  `builds/`, made from the binary the daemon was started from and hashed
  again just before), so its manager keeps it as the unit's main process and
  restarts it if it fails. Only its lock and its socket cross the exec;
  clients that connect meanwhile wait in the socket's backlog. The new
  image adopts the holders and restores each screen exactly, as any
  planned restart's new daemon does, in the same epoch. If the exec fails,
  the daemon carries on as the build it was: its events go on in a new
  epoch (subscribers get a fresh snapshot), its sessions are written
  again, `restart.state` is no next daemon's any more (it keeps only an
  unreachable terminal's screen, else it goes), and it reaches its
  holders again, so every terminal carries on exactly; its asker hanging
  up afterwards changes nothing (the log says `the asker of a restart in
  place no longer under way hung up; carrying on`). Any other daemon
  (`just install` on your own machine) hands over and exits as above.
- **Daemon crash**: programs survive in their holder. The next daemon (the
  next `yori` command starts one) adopts them; with no saved screen, each
  screen is rebuilt from the holder's buffered output and marked
  **approximate**: members are told (`ScreenApproximate`; `yori attach`
  says so in its title, `yori holders` lists them), because older lines
  may be missing or drawn at another size. Right after restoring an
  approximate screen the daemon resizes the terminal one row smaller and,
  100 ms later, back to its size (its driver's), so a full-screen program
  redraws itself and the screen is usually exact again; a terminal one row
  high is left alone. The holder does it, so it is finished even if the
  daemon goes away meanwhile. The screen stays marked approximate all the
  same: the daemon can't know whether the program redrew all of it.
- **Stopped** (`yori stop`; command-line.md, "The command line: stopping
  the daemon"): the daemon exits cleanly, saving nothing, and programs
  run on in their holders, which keep their newest output. The next daemon
  (the next `yori` command, or an open app, starts one) adopts them as
  after a crash: each screen rebuilt from its holder's output and marked
  **approximate**.
- **Holder crash**: its programs are gone with it, without an exit status:
  their terminals are **lost**. Members are told (`Lost`), and a lost one
  leaves the list (an exited one stays listed); a kept one
  stays listed as **lost (kept)** and comes back when the daemon next
  starts (see Machine reboot, and Exited and kept terminals); `yori
  holders` names the terminals lost since the daemon started. Whatever their programs had
  started ends too: the daemon ends every process still carrying their
  tokens, as a holder does when a program exits (below). It keeps the
  tokens with the terminals' records (`state/terminals.state`), so a holder
  that died while no daemon ran is dealt with by the next daemon.
- **A broken connection to a live holder** is not a loss: the daemon
  connects again, and its terminals carry on from the output they had
  applied (members notice a pause). Until it has connected again, ending
  one of them (`yori kill`, `KillAll`) is refused (`… can't be ended
  now: the daemon is connecting to its holder again …`), never answered
  as if it went: nothing can tell the program. Keys typed into one
  meanwhile (here, or after a restart in place that failed) are **held**
  by the daemon, never dropped: up to
  64 KiB a terminal (`MAX_HELD_INPUT`, as much as a client passes on
  while a machine isn't answering), sent to the program in order once
  the holder is reached, before anything typed after them; from then on
  the bound on input waiting (Limits, below) counts them as any. Input
  that would take what is held past 64 KiB is refused whole and closes
  the terminal's latch, as a program that doesn't read does: each
  connection refused is told once (`pair/1 isn't taking more input for
  now …`), everything after is refused too, and each of them is told
  when the held keys have gone (`pair/1 takes input again …`), so the
  program reads what was typed up to the first refusal, in order, and
  nothing is ever reordered. If the holder turns out not to answer (its
  terminals are unreachable, below) or the terminal ends first, the held
  keys are dropped, and whoever typed them is told, as input to an
  unreachable terminal is refused (`… is unreachable: …; your input
  wasn't delivered`, or `pair/1 ended while the daemon was connecting to
  its holder again; your input wasn't delivered`). What an agent types
  (`Send`, `Keys`) is never held: it is refused meanwhile (`Ended`, as
  while unreachable), nothing typed. A size the driver gives meanwhile
  reaches the program once the holder is reached (the latest, before the
  held keys). One known limit: keys already sent toward the holder when
  the connection broke (queued to it, or on their way) can be lost
  without a word. The daemon can't send them again safely: the holder
  says how much it has written to the program (`Wrote`), not how much of
  what was sent reached it before the connection broke, so some could be
  typed twice. While the holder listens but isn't
  answering (stopped, overloaded, busy with another connection), its
  terminals are **unreachable**: still listed with the screen they last
  had, members told (and anyone who joins), their input refused with an
  error and `yori kill` refused, never silently dropped. The daemon keeps
  trying: at once if the connection had been working (30 s or more),
  then after 100 ms, doubling to 5 s between tries; it logs when this
  starts and ends, not each try. When the holder answers, they carry on
  where they were. Only when its socket no longer accepts did the holder
  die: then they are lost.
- **A holder that isn't answering across a restart** keeps its terminals
  the same way: the new daemon lists them as unreachable with their saved
  screens (kept in `restart.state` until the holder answers), and when it
  does, restores them exactly from the saved screen plus what the holder
  kept, as after any planned restart. A terminal already unreachable when
  the restart began is saved and kept alike.
- A daemon never kills a holder it can't speak to (another protocol
  generation): it leaves it running, reports it (`yori holders`) and its
  terminals as unreachable.
- **Machine reboot**: programs are gone. A terminal marked **keep** comes
  back as a login shell or resumed chat in its last known folder (OSC 7, else
  where its foreground process was, else where it started), when the daemon next starts (any `yori` command starts
  one; on a server `yori connect` installed, its user unit or launch agent
  starts it at login, and at boot with lingering on: command-line.md,
  "The command line: servers by SSH"). Its previous command is never re-run automatically (it might not
  be safe to repeat). Also when its holder died (lost). Built: see Sessions,
  Exited and kept terminals.
- An Owner, or the Editor who started it, can end a terminal (see
  Sessions): the holder hangs it up; if it is still
  running 1 s later, sends its process group SIGTERM; 1 s after that,
  SIGKILL. It stops as soon as the program has ended, and then ends what
  the program started, as below. `yori kill` says "ended" only once the
  terminal has really gone.
- **A terminal ends with its program, and so does everything it started**: a
  job left in the background or disowned, a daemon it started by forking
  twice, a process that left its Unix session, one that cleared its environment.
  When the program exits, its holder:
  1. finds every process of the same user whose environment carries
     exactly the terminal's `YORI_TERMINAL_TOKEN`, or which is still in
     the program's session (the program leads a session of its own, whose
     id is its pid; a session whose number now leads a new session, a
     reused pid, is never matched) (a look that finds none
     is believed only once two more, over the next 100 ms, find none too:
     a process in the middle of an exec reads for a moment as if it had
     no environment);
  2. hangs them up (SIGHUP, and SIGCONT so stopped ones see it), then
     terminates them (SIGTERM) 0.5 s later, then kills them (SIGKILL)
     0.5 s after that, moving on as soon as they are gone, and looking for
     them again before each step, since they may fork; the kill is
     repeated, up to 20 times 100 ms apart, while any are left (so about
     3 s at most in all);
  3. reads the program's last output (theirs too, until they ended);
  4. only then reports the exit, with its code, and hangs up the PTY.

  The same happens after `yori kill`, and when a holder dies (the daemon
  does it, see Holder crash, with the token and the session it keeps in
  `state/terminals.state`). Only processes of the same user with an
  exact token match or in the program's session are ever signalled;
  never the daemon, a holder, or pid 1. A daemon that `yori restart`
  starts (as `just install` does from inside a terminal), and the holders
  a daemon starts, run in sessions of their own and don't carry the token
  of the terminal they were started from, so ending that terminal ends
  neither. **The accepted escape, without a cgroup only:** a process that
  both leaves the terminal's session and clears its environment (`env -i
  setsid …`) isn't found, and survives. One that only clears its
  environment and stays in the session is ended. **On macOS** (System
  Integrity Protection on, the default), the system never shows another
  process the environment of Apple's own programs (`/bin/sh`, `/bin/zsh`,
  `/bin/sleep`, `/usr/bin/perl` and the rest of `/bin` and `/usr/bin`),
  so one of those that leaves the terminal's session isn't found either,
  environment kept or not. Other programs (Homebrew's, anything you
  build) are found by their token as on Linux, and everything still in
  the session is ended. With a cgroup there is
  no escape: everything in it ends. There is no opt-out. Windows (later):
  each terminal's processes go in a job object, which ends them all when
  it closes.

  **With a cgroup** (below), step 2 comes first for the terminal's whole
  cgroup: hangup and terminate, 0.5 s apart, then `cgroup.kill`, which
  kills everything in it at once, so even processes that keep forking
  under new pids can't outrun it; the holder waits up to 5 s for it to be
  empty. Then the sweep above runs anyway, by token and session, for
  anything that left the cgroup.

## Limits

Built: no terminal can take the machine
down, and there is no switch to turn this off.

- **With a systemd user manager** that delegates cgroups (most Linux
  desktops and servers): each terminal's program, and everything it
  starts, runs in the terminal's own cgroup, capped at **4096 processes
  and threads** (`pids.max` counts both). A fork bomb stops there: forks beyond the cap fail
  (`Cannot fork`, `Resource temporarily unavailable`) and the rest of the
  machine carries on. Every holder and terminal, and the daemon when
  `yori` started it, run in one systemd slice, `yori.slice`, which may use
  at most **80% of RAM** together (the **memory guard**); there is no
  per-terminal memory cap, so a big build in one terminal isn't killed
  for its size. The cgroups belong to the holders, so terminals keep them
  across daemon restarts and `just install`. If a holder dies, the daemon
  kills each of its terminals' cgroups (it keeps where they are), so
  nothing in them survives the holder either.
- **Otherwise** (macOS, a container, no user manager or no delegation, a
  daemon started with no `XDG_RUNTIME_DIR`): each program gets
  `RLIMIT_NPROC` before it starts, 4096 or the limit it already had if
  lower. That is a cap **per user, not per terminal**: it counts all of
  the user's processes. There is **no memory guard** in this mode. If
  you already run so many processes (and threads, on Linux) that the cap
  would block you (within an eighth of it, 512 of 4096, or over it), a
  new terminal gets **no process cap** rather than one where every fork
  fails, and Yori says so: `yori holders` shows "no process cap: you
  already run N processes and threads (a per-user cap of 4096 would block
  you)" ("N processes" on macOS, where the cap counts only processes),
  and so do the holder's log and, at start, `daemon.log`. If your
  own limit is below 4096, it is what would block you, and it still
  applies (Yori never raises it): `yori holders` says "your own per-user
  limit of N still applies" instead.
- **Input waiting for a program**: at
  most 16 MiB of a terminal's input waits for its program, in the daemon
  and its holder together (sent, and not yet written to the PTY), so a
  big or repeated paste into a program that reads slowly or not at all
  (or a flood of answers to its queries) can't grow a holder without
  limit, whatever a client sends; and at most 64 MiB waits for all the
  programs of one holder together, counted only past the first 64 KiB
  each terminal has waiting. One holder serves every session's terminals
  (every terminal of a build), so that bound is the whole machine's; the
  floor means a member flooding terminals of their own can never stop
  anyone typing (or pasting up to 64 KiB at once) into a terminal of
  another session: at worst 64 MiB and 64 KiB (and 6 bytes) for each
  terminal wait. Just after the daemon watches a terminal again (a
  restart, its holder reached again) the count starts afresh while what
  was sent before still waits in the holder, so for a moment the memory
  really used can be up to twice that.
  Input that would go past a bound is refused whole, and the terminal's
  **latch** closes: every input to it after that is refused too, whoever
  drives, until the program has read everything that waited for it,
  whatever other terminals have waiting. One refused only by the holder's
  bound with nothing of its own waiting (more than 64 KiB at once while
  other terminals fill the holder) is refused just that input, told so
  in a notice of its own (`pair/1: this input wasn't delivered: too much
  input is waiting on this machine; smaller input still gets through`,
  no "taken again" after it: the app shows it until keys go again),
  and no latch closes: typing to it gets through at once, so nothing
  another session does keeps it refusing. So it reads what was
  sent up to the first refusal, in order, then nothing more until it has
  caught up. Each connection whose input the latch refuses is told once,
  about this terminal only, never why another's input counted (`pair/1
  isn't taking more input for now: this input wasn't delivered, and none
  will be until it does again (you'll be told)`): the driver it closed on,
  someone who takes over, the same person reconnected. When the latch is
  let go, each of them is told (`pair/1 takes input again: your input is
  delivered again`), and one whose channel lost that notice, falling so
  far behind it was redrawn, is told after the redraw (twice, at worst,
  in a race with that redraw: harmless). From protocol 20 these three
  are told as values a client words (`Notice::InputRefusedOnce`,
  `InputStopped`, `InputTakenAgain`); a client before 20
  is told them in these words, and matches the last whole
  (`yori_proto::input_taken_again` of the terminal's address) to tell it
  from a refusal, so it cuts no paste. A connection that stops watching
  the terminal is told nothing more of its latch. If what was sent left the program inside a bracketed
  paste (an `ESC [200~` with no `ESC [201~` after it), the daemon ends the
  paste itself as the latch closes (those 6 bytes past the bound), so the
  program never stays in paste mode waiting for an end the latch would
  refuse. What waits, the latch and whether a paste is open start again
  when the daemon watches the terminal again (its holder reached again, a
  restart): a paste left open across that isn't ended, and its program
  waits for the end a client sends. Typing and pastes of a few MiB never
  come near it. A holder of an older build, still draining after `yori
  restart`, doesn't say what it wrote, so its terminals aren't bounded
  for as long as it runs.
- **Seeing them:** `yori holders` shows the memory guard as the slice's
  cgroup has it in force (or why there is none), each holder's cap for new terminals, and each terminal's cap,
  and says when a terminal **hit its process cap**; the holder's log
  (`holders/<build>.log`) says so once, when it happens. `daemon.log`
  says which limits are in force when the daemon starts.
- **Changing them:** the memory guard is the slice's `MemoryMax`. Yori
  sets 80% for the current boot only if nothing else set it, so your own
  setting wins: `systemctl --user set-property yori.slice MemoryMax=90%`
  (kept across boots), or a drop-in made with `systemctl --user edit
  yori.slice`; systemd applies it at once, nothing needs restarting.
  Any value you set is kept, even `MemoryMax=infinity` (no guard at all,
  which `yori holders` reports as your own setting): Yori looks for a
  `MemoryMax` in the slice's unit file and drop-ins (`systemctl --user
  show yori.slice -p DropInPaths`), which every `set-property` writes,
  and sets 80% only when none has one.
  `systemctl --user revert yori.slice` goes back to Yori's default at the
  next daemon start. The process cap is fixed at 4096 processes and
  threads per terminal (raised if we hit walls). `YORI_SLICE`
  names another of Yori's own slices (`yori….slice`); any other name is
  refused.

## Sessions

- A session is a named set of terminals plus, once it is shared, its
  structure (its tabs and splits: Structure, below) and its members. In
  M3 it held terminals in order, with no structure yet; M5b
  added it, and M5h keeps it only for a shared
  session (a solo session's tabs are each device's own).
- Members and roles are per session. Control is per terminal.

Built (as the owner changed it on 2026-11-04;
`yori_daemon::session`):

- **Ids are the identity; names are set once.** Every session and every
  terminal has an opaque id: 64 random bits, unique on its machine, the
  same for its whole life, across restarts and crashes. It says nothing
  about how many there are. Everything internal refers to ids (a `yori
  attach` reconnecting after a restart, the state files). Nothing is ever
  renamed: there is no renaming, so a name clash can't reveal a session
  someone can't see.
- **A session's name** comes from the folder it was started in, when it is
  created: the repository there (the nearest folder above, itself
  included, with a `.git`), else the folder itself (its home when no
  folder is given; `session` for `/`), made unique as `api`, then
  `api-2`, `api-3`. Only the machine's owner creates sessions, and it sees
  every one, so the suffix tells nobody anything. A folder name is made
  fit to be one (no `/`, control characters or leading `#`, at most 64
  characters).
- **A terminal's name** is its number in its session (1 for the first,
  then in start order, never reused there), or a name it was given when
  it started (`yori new build`, `yori new --in pair build`): unique in its
  session, never a number, never starting with `#`, no `/`.
- **Addresses:** `<session>/<terminal>` (by name or number), `<session>`
  when it has one terminal, or an id, written `#` and 16 hex digits
  (`#9e3779b97f4a7c15`): a terminal's alone, or a session's in place of
  its name (`#5f0e2a9c41d3b7e6/2`). Names never start with `#`, so the two
  can't clash. `yori ls` shows every id.
- **Its terminals,** in start order, each in it for its whole life (but
  one taken private, below). A session whose last terminal is gone (removed once it exited, or lost) is
  removed, and its name is free again, unless it holds a kept terminal
  that comes back (see Exited and kept terminals); one whose first
  terminal fails to start is never listed. Sessions are listed in the
  order they were started. A session removed takes its invites, and every
  member's role in it, with it, written to `trust.json` (a member with no
  session left is no longer trusted, and connections that lose it are told
  as a removal tells them): its id is never used again.
- **Members and control** (built): a connection is a
  member of a session from when it joins it (`Join`), or attaches to,
  starts or creates a terminal in it, until it leaves (`Leave`) or hangs
  up, with the role its grant gives there; leaving closes all its
  channels in the session. One with no grant for a session can't join it.
  For each terminal a member **watches** it (has it attached on a
  channel) or doesn't, and control is per terminal, and between **people**
  (D26): this machine's owners (its own
  socket and every key it trusts as a device) are one person, and every
  other key is a person of its own (`terminal::Person`). At most one
  person drives a terminal, and every connection of theirs that watches
  it types into it. The first who may drive and attaches a terminal
  nobody drives drives it, and so does the first key typed into it by
  anyone watching who may drive (it takes it, and is sent); closing the
  last channel of the person who drives leaves nobody driving that
  terminal, and nothing is held for anyone (no owed terminal, no driving
  coming back, no timer); one person may drive several terminals at once;
  each terminal follows its own driver's size (Size, above). Every key
  is checked against its connection's grant that moment; one the daemon
  is closing types nothing, and while a key's trust is being changed no
  connection of it starts driving, by a first key, a take, an ask, being
  handed it or becoming the lead (`Watcher::may_type`,
  `may_start_driving`).
  Asking, handing over, taking and handing back act on one terminal, by
  role: Owners take, Editors ask (its driver is asked), the driver hands
  over (to a member who watches it and may drive), anyone driving hands
  back; Viewers never drive. A refusal is an `Error` and changes nothing.
  It is decided by the member's role now: a role their grant changes
  (`MemberRole`, `Untrust`) reaches every terminal they watch at once, and
  a driver who becomes a Viewer stops driving.
- **Handing back and control news** (D27; protocol 20): each terminal keeps
  who drove before (`drove_before`, one person: whoever drove just before
  the person who drives now, none when nobody did, gone once nobody drives).
  `HandBack` from the driver gives control to a connection of that person
  that watches it and may start driving now (the one that looks at it, if
  any), else nobody drives and every ask ends. Every move of control is
  told to every watcher as `ControlMoved`, after the `Presence` that
  shows it: from whom, to whom, and how (took, handed by whom, handed
  back, a first key, an attach, released, the driver left, lowered by
  whom, the program ended); one person's lead moving between their own
  windows is not a move. A watcher whose keys are dropped is told once
  per streak (`nowhere`: the streak ends when control moves or its keys
  reach the program), `Notice::KeysGoNowhere`, naming who drives; a
  first key that lost the race to take it included. A client of 19 or
  older is told none of this, and its input notices and "Not now" come
  in words, as before.
- **Asks** (protocol 18): the terminal keeps the
  asks of its driver, one per person, in the order made, at most 16
  (`MAX_ASKS`), each with the connection that asked and when it was put
  to the driver it waits on. Every watcher sees who asks (`Present`'s
  `asking`) and, from protocol 20, each ask's place in that order on the
  window that asked (`ask_order`); the driver's
  connections are asked (`ControlRequested`). An
  ask ends handed (the asker's person drives now), turned down (the
  driver's "Not now", `TurnDown`: that person's next ask there is refused
  for 10 s, saying when), cancelled (`CancelAsk`), unanswered (2 minutes,
  `ask_wait`, on one timer per terminal that runs only while an ask
  waits; the tests' short timers shorten it: testing.md, "Timers in
  tests"),
  or ended (the program ended, the asker detached, left or may no longer
  drive, or nobody drives any more), and both sides are told how
  (`AskEnded` to the asker, `AskWithdrawn` to the driver's connections).
  When someone else drives instead, every other ask is put to them, its
  wait starting again, and each asker is told it moved.
- **The member list** says, for each member, their role and which of the
  session's terminals (by id) they watch and which they drive
  (`MemberInfo`, read by `events::member_info` from what each terminal
  tells the event log of its own watchers and driver, so the two never
  disagree), so a client can show who watches what. Every change of
  control (taking it, handing it over or back, a driver detaching or
  leaving, a role refresh that stops a driver, a terminal ending) is told
  to the event log under that terminal's lock, so subscribers get it as a
  `Member` event; leaving (or hanging up) is `MemberLeft`. Each
  terminal's `Presence` carries the session's members with whether each
  watches and drives that terminal, and is sent whenever that changes
  (someone attaches, detaches, joins or leaves, control moves, the lead
  or its size changes, an ask is made or ends). Every connection of the
  person who drives is listed as driving.
- **What is each receiver's own** (protocol 20): the
  daemon marks, in each `Presence` and each listing it sends, which
  members are the receiver's own person (`you`: every connection of this
  machine's owners to an Owner of the machine, else the same key), and
  puts in each session's listing the role the subscriber's grant gives
  it there now (`SessionInfo::role`), told again as `Change::Role` when
  it changes (`events::personal_session`, `role_changed`). An Owner's
  subscription is told when who has access to the machine changes
  (`AccessChanged`, sent by `write_trust` when its devices, members or
  invites change: `who_has_access`).
- **Looking at a terminal** (protocol 16;
  protocol.md, Looking at a terminal): each client says, on a terminal's
  channel, whether its person looks at that terminal now (`Looking`), and
  the terminal keeps which of its watchers do. It takes a report only from
  a connection that watches it, forgets it when that channel closes (a
  detach, `Leave`, hanging up), and tells it only to its own watchers, as
  `looking` in its `Presence`, when it changes: never to the event log,
  so no subscriber hears it and people moving between panes never churn
  the last 1024 events, and nobody outside the terminal's watchers (in
  another session least of all) learns anything of it. A connection's
  reports are taken at most 4 a second (`LOOKING_PER_SECOND`), one past
  them waiting, the latest for each channel winning, until the second has
  passed. It is a report that decides nothing: no request, permission or
  control reads it, and no setting hides it.
- **Driving coming back**, built in M4 and M5b for one person's windows
  (`Instance`, owed terminals, a timer looking for a silent driver), is gone
  (D26): one person's windows all type, so there is nothing to come back to.
- **The listing, and events** (protocol.md, Events and
  snapshots): a connection that subscribes gets a snapshot of the sessions
  its grant lets it see (each with its members and its terminals: id,
  number, name, command, folder, title, size, state, whether its screen is
  approximate and whether it hit its process cap) and the `seq` it
  reflects, then one event per change after it, in order. Every change is
  told to the daemon's event log under the lock that guards it (the
  sessions' lock, or the terminal's), and the log, whose lock is taken
  last, turns it into the changes to the listing, so a snapshot and the
  events after it always agree. A terminal whose program ends shows it
  exited, and stays listed until it is removed. Titles and folders change
  the listing at
  most once per terminal per 100 ms. The last 1024 events are kept, for a
  client resuming after a `seq` on a new connection; at most 1024 wait
  for one subscriber, and one that falls further behind is sent `Missed`
  and a fresh snapshot instead. `seq` carries on across a planned restart
  (in the same epoch, though the events aren't kept across it); a daemon
  started after a crash starts a new epoch. Whenever a change to the trust
  store changes the machines this home dials as `Machines` answers them
  (one added, removed, renamed, its addresses or its SSH address changed,
  a refusal kept or cleared), every subscription of an Owner of the
  machine is told so, one `Machines` event with nothing of them in it,
  and its client asks again (protocol 14): the app lets go
  of a machine forgotten at the command line at once, and an SSH address set there (`yori machines ssh`,
  `MachineSsh`, protocol 15) reaches its pins' editor button at once. A
  member's subscription is never told.
- **Grants** (D18): the transport that accepted a connection grants it
  either Owner of this machine (the local socket, or a paired device's
  key) or a role in some sessions (a member's key; the scenario harness's
  in-process machines). A session the grant gives nothing in is refused
  exactly as one that doesn't exist (`no session called "x"`, or for an
  id `no terminal or session "#…"`), so nothing about it is sent, not even
  that it exists. A network connection's grant is what this machine's
  trust store gives its key, and it changes at once when the store does
  (protocol.md, Sessions, ids and grants): a session
  taken away has its channels closed and is told so, a role lowered is
  taken by every terminal at once, and a key with nothing left is
  disconnected, all before the change is answered.
- **Taken private** (protocol 27, `MovePrivate`;
  `yori_daemon::private`; protocol.md, The private move): the one case
  where a terminal changes session. An Owner of a **shared** session (by
  the role their grant gives there) takes one of its running terminals
  into a new session of this machine of their own, named after the old
  one with the first free number (`api-2`, as every name is made unique),
  with only their person in it. Shared is the daemon's one fact of it,
  the one the listing says (`SessionInfo::shared`): a
  person other than this machine's owners has a role there, connected or
  not. The terminal keeps its id, number and name (`api/2` is `api-2/2`),
  its holder, PTY, screen and scrollback; nothing of its program is touched.
  In one step, under the sessions' lock and the terminal's: every watcher
  who may not see the new session stops watching it, its forwarder passing
  nothing more on; control of it ends, whoever drove
  (`ControlHow::TakenPrivate`, said only to those who stay), with every
  ask;
  those who stay (this machine's owners, and a grant of some sessions
  that let an Owner move it, given the new one) are the new session's
  members; its pane leaves the old session's structure (an edit naming
  it says `that pane was closed: its terminal api/2 was moved to a
  private session`); and the event log hears of the new session first,
  then of the terminal leaving the old one (`Change::TakenPrivate` to
  those who may see where it went; to everyone else a terminal removed).
  Then each other member's channel on it is closed, with no word of why
  or of who moved it: to them the pane just goes as the shared layout
  updates. Written
  down first: its record (`terminals.state`) names the new session, then
  the sessions file is written with the change made in memory under its
  write lock, so after a crash it is back in one session, never both,
  and once its record is written, the private one; no state format
  changes. A move that ends short of that change in memory, refused or
  its request dropped at any point (its connection gone, its key no
  longer trusted), is given up whole: each record as it was, written
  again, the new session gone and its name free, no role in it given;
  one already made in memory stands. No session's history records it.
  Refused, in the daemon's
  words and changing nothing: anyone but an Owner of the session, a solo
  session, a terminal that has ended, a session's
  only terminal, or an agent and helpers that are all of its terminals,
  a terminal that is its tab's only pane (`api/2 is its tab's only
  pane: it can't leave api`: only a pane of a split is taken
  private), an agent any of whose helpers is its tab's only pane, or
  that with its helpers is all of a tab's panes (a private move
  never closes a tab of the shared layout; the whole move is refused,
  naming the helper), a helper on its own (its parent decides), and while handing
  over. One move at a time. **Helpers go with their parent**: moving
  an agent takes its helpers, and theirs, from its session, in the
  same step and by the same rules (those in no tab too), each still its parent's helper there;
  one that has ended goes too, listed with its last screen.
- **Changing a member's role** (protocol 19,
  `MemberRole`): an Owner of the machine, at its socket or over the
  network (the app's Share dialog, `yori trust role`), gives a member
  Viewer or Editor in a session where they have a role already, never
  Owner. It is written to `trust.json` first, keeping when and by which
  invite they came, and only then taken by each of their key's
  connections, one after the other, none of them starting to drive
  meanwhile: every terminal of the session they watch takes the new role
  at once, a driver lowered to Viewer stops driving (nobody drives then,
  D26), any ask of theirs ends (`AskEnded { Ended }`), and every watcher
  is sent the new `Presence`. Answered once all of that is done.
- **What each may do** (sharing-and-security.md):

  | | Owner of the machine | Owner | Editor | Viewer |
  |---|---|---|---|---|
  | Start a new session | yes | no | no | no |
  | Start a terminal in the session | yes | yes | yes | no |
  | End a terminal | any | any | the ones they started | no |
  | Remove an exited terminal, keep a terminal | any | any | the ones they started | no |
  | Take a terminal of a shared session private | yes | yes | no | no |
  | Watch; drive when given control | yes | yes | yes | watch only |
  | See the daemon's status, restart it | yes (restart: this machine only) | no | no | no |
  | See and change who may connect, give the machine a new key | yes (add a device: this machine only) | no | no | no |

  "The ones they started" means started by the same **key**: a terminal's
  starter is the device key its connection proved, or this machine's own
  socket, and any connection with that key counts (another window of the
  same device, a reconnect). `sessions.state` keeps it (state format 9), so
  it holds after a planned restart and a crash; terminals from builds before
  M4 have none, so only an Owner ends those. A member (any grant of some
  sessions) may run at most 16 terminals they started in one session
  (`MEMBER_TERMINALS`), counting the running ones, the lost and kept ones
  and their starts in progress, checked and held under the sessions lock in
  one step; the 17th is refused (`you already run 16 terminals in pair`),
  and Owners aren't capped by it. Ending every terminal of a session
  (`KillAll`) is decided and done under the sessions' lock, all or none: one
  that isn't the Editor's, one that is unreachable, or one being started at
  that moment refuses it whole. A start counts as being started from when
  its place is taken until it is listed or given up: refused, failed, or its
  request dropped at any point (its connection gone, or its member's access
  taken away), so one given up never holds `KillAll` off. One given up
  once its holder was asked to start its program, before it was listed,
  has its holder end that program, whose record goes. A refusal is an
  `Error` and changes nothing.
- **Across restarts**:
  `state/sessions.state` keeps each session's id and name, in the order
  they were started, written atomically as they come and go; each
  terminal's record in `state/terminals.state` (format 5) keeps its
  session's id and its own id, number and name. So a planned restart or a
  crash puts every terminal back in its session exactly as it was, and
  nothing new takes an id a restart may bring back. A terminal's record
  is written before its holder is asked to start its program, with its
  place, its token and who started it, so a crash or a restart at any
  moment of a start leaves the next daemon a record of every program
  started (which it adopts as its starter's); a start whose record can't
  be written then is refused, and nothing is started. A start is
  answered only once its record is written again with what its holder
  said (a kept one also once the sessions file says it started), so a
  crash any time after the answer brings it back with the id the answer
  gave: the record alone says where it belongs, so for one not kept the
  sessions file is written in the background. A kept start whose record
  can't be written that second time is refused, with nothing left
  running; for one not kept that is only logged, its first record
  standing. A holder of major 1 says each terminal's token with its
  terminal list (`token`), the one its program carries, so the next
  daemon sets the record right from it: a record with another token
  takes the holder's, and one its holder has that no record names
  (`terminals.state` lost, damaged or left alone, or its record one this
  release can't hold) has its record made again. Its starter is the one
  its entry in `sessions.state` names only if that entry carries the
  hash of the token (an entry found by the address alone may be another
  terminal's, one that came back renamed; nobody named there: this
  machine's owner, as for a terminal of a build before M4). With no
  entry, an entry carrying another token's hash, or one of a build
  before that kept no hash, nobody the daemon can know started it: a
  call from inside it is then refused. A holder that answers only after
  the daemon started is checked the same way once it lists its
  terminals; until then they are listed unreachable, started by whom
  their entry names, or by nobody known with no entry. A holder of
  legacy says no token: a terminal of one that no record names (one
  whose start a hand-over from 0.1.1 overtook, say) has its record made
  again from the token its running program's environment shows (read
  again twice over 100 ms while it shows none, as a program in the
  middle of an exec does, then taken from the other processes of its
  Unix session, if they all carry the same one), unless
  another record carries that token; with none to be had, nobody the
  daemon can know started it, and a call from its program's Unix
  session is refused while it lasts. Each is said in the log. A record
  made again keeps no Unix session or cgroup of its program, so if its
  holder dies, only what carries its token is ended. One its holder has
  that no record names (started by an
  earlier build, which wrote the record only once it was listed, or
  `terminals.state` lost or damaged) is found in `sessions.state` by
  the address its holder was given when it started: the one running (or
  pending) terminal there at that address that no record claims, the
  holder's running terminals tried before those that ended while no
  daemon ran. It comes back as itself, with its id, number, name, keep
  flag, folder, starter and the agent's conversation its program runs, in
  its session. A start written down stays in the sessions file, pending,
  through every write until it is listed or refused (its session keeps
  its entry meanwhile), a handover's last write included, so a planned
  restart that overtakes a start (its program started in its holder, not
  yet listed) leaves the next daemon what it needs: the entry
  (state format 15 keeps the conversation in it, written before the start),
  and the folder its holder says the program started in with its terminal
  list (`started_in`; from a holder of legacy, `StartedFolders`). That daemon lists it with its
  conversation, refuses a second start of it, and records its start in
  the session history as the old daemon would have (by its starter, with
  its conversation and that folder; a helper's as its parent's helper,
  `HelperStarted`), unless the history has it already: a start the old
  daemon recorded before handing over is never recorded twice. A start is
  recorded in its history before it is listed, and a handover writes the
  sessions file before it seals the history, so a start written down not
  pending was recorded, and one recorded too late is still pending for
  the next daemon: never neither. Its session keeps a start's entry only
  while the start goes on: once it is listed or refused, or its request
  is dropped (its connection closed by the daemon), the next write leaves
  it out, even when the write meant to take it out failed. A holder that
  hangs up between its terminal list and their folders is reached again,
  never adopted without them. The address is the one the
  file has, which stays the holder's unless the terminal once came back
  renamed or renumbered (its session's name, or its number, taken
  meanwhile): such a one, with no record, comes back in a session of its
  own. While a holder isn't answering at start, every terminal that may
  be in it is held by its session, kept or not, unlisted, and in the
  sessions file too, so another crash meanwhile keeps it: it comes back
  as itself when the holder answers. One may be in it if its record
  names that holder, or if it has no record and the holder may yet
  answer (it is slow, stopped, busy or can't be reached). A holder that
  answered as none this daemon can speak to ever could (another
  protocol generation, a hang-up or reset with no hello, something
  unreadable) never holds back one with no record. Once no holder may
  have it (its holder died or answered without it; for one with no
  record, no holder that may answer is left), one not kept (or still
  pending) goes, and a kept one is listed `lost (kept)` with a blank
  screen, as one lost while the daemon runs: removed or
  no longer kept, it never comes back; otherwise it comes back as a
  fresh shell when the daemon next starts. A daemon that starts with
  no holder that may have it brings a kept one back as a fresh shell at
  once, and drops one not kept. Bringing one back is a start like any
  other, so it needs `state/terminals.state` writable: its record is
  written before its shell starts. One that can't come back (that file
  can't be written, no holder can be started, or its shell can't start)
  is said in the log and listed `lost (kept)` with a blank screen, its
  entry kept in the sessions file as it was, so the next start tries
  again. A terminal of a build from before sessions (M2), or one
  neither file has, comes back in a session of its own, named after it
  (so a restart from an M2 build loses no terminal). From state format 7
  `sessions.state` also keeps each session's terminals (below).

### Helpers and agents' typing

Built (agents.md, Orchestration; protocol.md,
Orchestration). A call from inside a terminal acts as that terminal's
starter, found by the daemon from the calling process.

- **Helpers.** `yori run` starts a terminal in the calling terminal's
  session whose **parent** that terminal is (listed, and kept in
  `sessions.state` with whether it outlives it), started by the parent's
  starter, in no tab (the app gives a session it opens with no tabs one
  of its terminals that aren't helpers, and a helper its own tab only
  when someone opens it), never kept. When a parent's program ends
  (exits, is ended or lost), each running helper not started
  `--outlive` is ended as `yori kill` ends one, and theirs as they end;
  a daemon that starts ends the helpers whose parent ended while none
  ran, never one whose parent may still run: a later release's terminal
  it keeps whole, or one whose holder hasn't answered yet. Removing a parent removes its exited helpers. At most 32 running
  per parent, 256 per session.
- **Typing as an agent.** `Send` and `Keys` type as the caller's person,
  never taking control (D26): while that person drives, or nobody does
  and they may drive; never while another person drives. Each waits
  until no person's keys have reached the terminal for 1 s (at most
  30 s), so it never lands among someone's typing, and goes to the
  program at once, encoded by the terminal's own screen in its modes
  (bracketed paste, cursor-key and keypad modes, the keyboard protocol).
  Delivered, the terminal's agent record notes the turn it is at, which
  `yori wait` reads.
- **Reading.** `Read` gives the screen as plain text for anyone who may
  watch the terminal, without attaching it.

### Structure

Built (D23; `yori_daemon::structure`;
protocol.md, Structure): the daemon keeps each **shared** session's tabs
and splits, and this machine's pins and groups.

- **Shared or solo** (D27): a session is shared while a
  person other than this machine's owners has a role in it (a member's
  key the trust store gives one, or a key the scenario harness gave a
  grant of it); this machine's own devices, and an invite not used yet,
  don't make it so. The daemon decides it again whenever the trust store
  changes (`Daemon::reshare`) and tells the sessions
  (`Sessions::set_shared`), which say it in the listing. A **solo**
  session keeps no structure: its tabs and splits are each device's own,
  in its app's `layout.json`, never sent, and every edit is refused (`api
  isn't shared: its tabs are each device's own`).
- **Becoming shared**, a session has no tabs until an Owner gives it its
  first (`Begin`): the first of the owner's devices the daemon hears from
  sends its own layout; any other edit waits for
  that (`api's tabs come from its owner's device first`).
- **Going solo** (the last other person leaves for good or is removed),
  its structure is dropped: the listing says it is solo first, then that
  it has no tabs, so each device keeps a copy of the shared structure as
  its own; the structure file keeps it no more.
- **When this build first starts**, the tabs the structure file kept for
  solo sessions are dropped, nothing copied, and the file is written
  again without them; the log says how many.

What follows is the structure of a shared session.

- **A session's structure** is its tabs in order, each a tree of splits
  (side by side or one above the other, with the first part's share) whose
  panes each show one of the session's terminals, each terminal in one
  pane at most. It is in the session's listing, so it reaches exactly
  those who may see the session, and every change to it is a `Structure`
  event. A shared session started at the command line has no tabs until an
  Owner's app opens it (or offers its own layout) and gives it its first
  (its terminals side by side); a second first is refused (`api has its
  tabs already: it keeps those`), so two devices opening it at once end
  with one.
- **The machine's pins and groups**: folders (resolved, symlinks
  followed, by the daemon, which refuses what isn't a folder), at the top
  or in named groups of at least two; a group left with one pin is
  undone. Only an Owner of the machine is sent them (in its snapshot of
  every session, then each change as a `Pins` event) or may change them
  (`only an owner of this machine can pin its folders`).
- **Edits** (`Arrange` for a session's, `EditPins` for the pins) are
  applied one at a time, in the order they reach the daemon, under the
  sessions' lock. Owners and Editors of a session change its structure (by
  the role their grant gives at that moment, read under that lock, so a
  role lowered just before is never passed over); a Viewer is refused
  (`only owners and editors change pair's layout`) and sees it as it is.
  Each is answered only once the asker's subscription has been sent its
  change. An edit naming something that has gone is refused
  with what took it, from the last 256 ids each document lost: `that
  pane was closed on desktop` (where it was closed: a device's name, or
  this machine's), `that split was undone when a pane in it was closed on
  desktop`, `that pane was closed: its terminal api/3 was removed`. One
  past a bound is refused saying which: 64 tabs, 16 panes in a tab, splits
  8 deep and 64 KiB for a session; 256 pins, 64 groups, paths of at most
  4096 bytes and 256 KiB for the pins; a group's name at most 64
  characters, no control characters. A refused edit changes nothing. An
  edit while the daemon hands over is refused (`the daemon is restarting;
  try again in a moment`): the last write of the structure and the refusal
  of every edit after it are decided under the sessions' lock, so an edit
  is in that write or refused, never answered and then lost.
- **A pane goes with its terminal.** Removing an exited terminal (or one
  lost), or taking one private, takes its pane out of its
  tab in the same step, its sibling taking the split's place, and a tab
  left with no pane goes; an exited terminal's pane stays
  until then (panes don't vanish). A session's structure goes when the
  session does.
- **Across restarts** it is in `state/structure.state` (architecture.md,
  Persistence), written a moment after each change; a planned restart
  writes it last before handing over, and the next daemon gives each
  session its tabs as its terminals come back. A pane of a kept terminal
  whose holder isn't answering yet stays; once every holder has been
  tried, the panes of terminals that didn't come back leave their tabs,
  and a session that didn't come back loses its tabs, unless it may
  still be there (the sessions file keeps it for a later release's
  terminals, or is a later release's, left alone): those are written
  back as they were read. A session removed while the daemon runs keeps
  its tabs by the same rule. A
  file a later release of its file major wrote is read, and a tab or
  pinned item this release can't show (one holding a kind it doesn't know
  or a path that isn't UTF-8, or past this release's bounds) is kept in its place, unseen, and written
  back as it was; no edit takes a terminal, path or id one holds. How many
  tabs a session keeps unseen, and how many pinned items the machine does,
  is told to clients in major 1 (`kept_unseen`), so an app says so. A file of a newer file major, or
  needing a feature this release lacks, is left alone, and every session's
  structure then says why it can't be changed (`read_only`), every edit
  refused with that reason; a damaged one is moved aside, and sessions
  start with no tabs. A damaged sessions file ends its sessions as the
  daemon starts (architecture.md, Persistence): their tabs go.

### Exited and kept terminals

Built:

- **An exited terminal stays listed** until it is removed. When its
  program ends, its listing says *exited (code)* (an event), then its
  watchers are sent `Presence` (nobody drives it) and `Exited`. From then
  on it is read-only: nobody drives it, attaching it shows its last
  screen, then `Presence` and `Exited`, control
  requests and `Kill` are refused, a resize changes nothing, and `KillAll`
  ends only a session's running terminals. A program that ended while no
  daemon ran is adopted from its holder, drawn as it ended, and listed
  exited too, exiting after every exited terminal the sessions file had;
  once a daemon has listed everything, each session keeps at most 32
  exited terminals again.
- **Who ended it:** a terminal whose program ended after a person's end
  (a checked end, `Kill`, `KillAll`, or its parent's, for a helper not
  ended first by someone else) is listed exited, ended by them: the first
  whose end was sent. Who is ending it is written in its record before
  the end is sent to its holder, and with its exit in its sessions entry,
  so the next daemon names them, after a planned restart or a crash that
  came after that write; one that came before it names nobody. An end
  sent on a holder connection that broke, the program still running when
  the holder is reached again, names nobody (it may never have reached
  the program). Every end is refused once a hand-over has begun, as the
  next daemon has the terminals then.
- **Removing:** `Remove` (`yori rm pair/2`) takes an exited terminal off
  the list (`TerminalRemoved`): an Owner any, an Editor the ones they
  started. A running one is refused (end it first). A session keeps at
  most 32 exited terminals (`MAX_EXITED`): when another exits, the one that
  exited first is removed. A session whose last terminal is removed goes:
  its subscribers are told the terminal's removal (naming who removed it,
  none when the daemon did), then the session's.
  The number of sessions isn't capped yet.
- **Keep:** a terminal started with `keep` (`yori new --keep`) or marked
  later (`Keep`, `yori keep pair/1`, `yori keep --off pair/1`; an Owner,
  or the Editor who started it) is listed `keep`, until its program exits
  (an exited terminal never comes back, so it is no longer kept). When a daemon starts,
  once it has tried every holder, each kept terminal that no holder has
  (after a reboot, or its holder died) comes back as a shell or [resumed chat](kept-chats.md)
  in its last known folder, with its id, number and name, at 80×24 until
  someone attaches; its old command is never run again. A planned restart
  or a crash finds it in its holder, so nothing comes back then; there is
  no boot id. One whose holder listens but isn't answering waits for it.
  One lost while the daemon runs is listed **lost (kept)**
  (`TerminalState::LostKept`, `yori ls` says `lost (kept): comes back
  when the daemon next starts`): read-only with its last
  screen, as an exited one is, and it comes back when the daemon next
  starts. Removing it (`yori rm`), or no longer keeping it (`yori keep
  --off`), takes it off the list and out of the sessions file, so it
  never comes back. An exited one, or one someone ended, never comes
  back, and can't be marked kept (a `Keep` it exits during is refused,
  not answered `Done`). A terminal started without saying whether to
  keep it (`Create` and `Start` with no `keep`; `yori new` without
  `--keep` or `--no-keep`) is kept if `keep_by_default` in `config.toml`
  says so (Settings, below).
- **The sessions file** (`state/sessions.state`, state format 9) keeps,
  for each session, every terminal listed and every kept one waiting to
  come back: its id, number, name, command and last known folder (each at
  most 4 KiB, cut on a character boundary and marked `…`), keep flag, who
  started it (a key, or this machine; format 9; format 8
  files are read with none), and for an exited one its exit code, exit
  order and size. It is written
  atomically on every change to any of it (a write that is waiting takes
  the changes that come meanwhile), a kept terminal's folder included, so
  after a crash or a reboot it says what the daemon last knew, and it is
  never written past 32 MiB (half the 64 MiB a daemon reads): the
  terminals that exited first are left out of it, then running ones that
  aren't kept, never a kept one. A request whose change can't be written
  down is refused and changes nothing (`Remove` and `Keep` write first and
  change memory once it is written; `Create` and `Start` write their
  terminal's place first, marked pending, and start nothing if that fails;
  a start then refused, because its program can't start, is taken out of
  the file again before the refusal is answered, and if even that write
  fails, the pending entry left behind never comes back as a shell (a
  holder that has it after a crash shows it started: it is adopted as
  itself); every start is answered only once its record is written
  (Across restarts, above), and a
  kept one only once the file says it started, so a reboot
  any time after the answer brings it back, and if that can't be written
  the terminal just started is ended, taken off the list and refused,
  with nothing left running). A
  daemon that is handing over refuses `Remove` and `Keep` too (as it refuses new
  terminals, execs, file requests and puts), and writes the file no
  more once its last write for the next daemon is done; a program that
  exits after that write is left to its holder (its record kept, the
  holder not told to forget it), so the next daemon lists it exited, as
  one that ended while no daemon ran. Who started a
  terminal isn't kept (a connection).
- **An exited terminal's last screen** (a redraw: the visible screen, no
  scrollback; at most 1 MiB) is a file of its own,
  `state/screens/<id>.screen`, written once when it exits (under the
  sessions file's lock, and only if it is still listed, so a `Remove` that
  comes first leaves none behind) and removed with
  it; one too big, or whose file is gone, comes back blank, marked
  approximate. A daemon starting removes the screens no exited terminal
  names any more (none, if it couldn't read the sessions file: a later
  release's, left as it is, or a damaged one moved aside), and the temp
  files of writes that stopped half way.

### The session history

Built (`yori_daemon::history`). Each
session's machine keeps an append-only record of what happened in it,
as values its daemon decided (protocol.md, Session history), never
content (no input, output, titles, looking, asks or "Not now", and no
folders but a resumable start's, below; input is never recorded,
and no setting records it):

- **What**: a person joining (their first connection in it, with
  the role it gives them there) and leaving (their last out); a role
  changed or taken away, and which owner did it (a role an invite gives
  is the invite's use); an invite made (by whom, for what role, working
  how long), used (by whom: held a minute for their coming in, which is
  then one entry, their join with the invite, else the use alone) and
  ending unused (revoked, by whom; expired;
  revoked after 3 failed joins); control moving on each terminal, the
  same `ControlMove` every watcher was told (who drove, who drives now,
  how: took, handed over and by whom, handed back, a first key, attached,
  released, the driver left, lowered and by whom, ended); a terminal
  started (by whom, or by the daemon bringing a kept one back, and its
  command, at most 1 KiB of it; for one started with an agent's
  conversation, and only then, that conversation and the folder its
  holder started the program in, as the holder says it with the start
  (`Started`): the one asked for if it is a folder, else the
  holder's home, else `/`, which is where the agent ran and keeps its
  conversation (none is recorded from a holder of legacy before
  revision 9, which this daemon never starts a terminal in): these entries alone
  name a folder, since a resume needs it; one longer than
  4096 bytes names no folder and isn't kept), ended (its exit code), lost, removed (by
  whom, or by the daemon, the oldest of too many exited), kept or no
  longer (a terminal taken into a private session is not recorded, nor
  control ending with it); a helper started (`HelperStarted`, in place of
  its start: by which terminal, for which person) and each agent's
  `Send` and `Keys` (`TypedInto`: who, from which terminal, into which,
  how many times, never what; a client before protocol 25 is sent
  neither; counted per minute and bounded on their own: Typing, below);
  and the session ending. A person is a key, or the machine's
  own socket (one person, with no fingerprint), named as the machine
  called them then; `you` marks the machine's owners (every reader is
  one). Each entry has a number (1, then one more each, never reused)
  and a time (milliseconds since 1970, by the machine's clock).
- **Reconnects**: a leave is held a
  minute, and a person back within it records neither; so is "nobody
  drives because the driver left", and that person driving that
  terminal again within the minute records neither. Anything else about
  that terminal records the held move first, at its own time. Who is in
  each session and who drives each terminal are read back from the
  entries when a daemon starts, so people back within a minute of a
  planned restart, or of a daemon starting after a crash, record
  nothing, and whoever isn't is recorded leaving at the daemon's start.
  Once a handover has written the sessions for the next daemon (from
  then on a terminal's end is the next daemon's to list), nothing more is
  recorded, an invite's use still held recorded at once first, and the
  next daemon reads the entries whole. An attach decides who drives before
  the person joins; a terminal's start is recorded before anything of its
  program can say it ended, so before its starter joins.
- **Order:** entries are numbered in the order the daemon decided them;
  a held one is numbered when it is recorded, with the time it happened.
  An attach decides who drives before the attacher joins the session, so
  "kai drives api/1" comes just before "kai joined". A terminal's end is
  recorded as its program exits, while it is still listed running, so it
  comes before what the end brings about (control ending, "nobody drives
  api/1") and before a removal, however soon one follows: every terminal
  that ends has its "ended" entry.
- **Where**: `state/history/<session id, 16 hex digits>.log`
  (0600, in a 0700 folder), its own format (`yorihist`, format 3, the
  history's file major), then its header (the session's name, and the
  features its entries need) and each entry, length-delimited, in
  Protocol Buffers, no part over 64 KiB (a rule of the file major). An
  entry is never encoded again once written: rewriting a file copies each
  entry as it was read, so an entry a later release of the file major
  wrote that this release doesn't understand (one holding a folder that
  isn't UTF-8 too), or one saying what Yori can't hold (said in the
  log), is kept in its place, never shown, and
  what a later release added to the header or to an entry this release
  does understand is kept too. An entry needing a feature the header
  lacks is written with the whole file again, the header then requiring
  it. Formats 1 (up to v0.4.28; a start without its
  conversation and folder) and 2 (v0.4.29 to 0.1.1) are read, and
  written whole again in format 3 as the daemon starts, before it
  answers anyone; if that write fails, nothing is appended to the file
  as it is, and the next entry writes it whole. The files take the shared rule for kept files
  (`yori_net::file_format`): every format a released build wrote is
  read, each body by its own format, and never moved aside for its
  format; a session's files a later release wrote (a later format), or that
  need a feature this release lacks, are left as they are, said in the
  log, and this release keeps none of that session's history on disk
  (never writing over or deleting them). A writer
  thread of the daemon appends each entry as it is decided, never before,
  and syncs within a second: a crash loses at most that second, and a
  planned restart waits for every write first. A write that fails part
  way is cut back off, so the file stays whole (that entry missing from
  it). A torn last entry (a crash while writing it) is cut off, said in
  the log; a file that can't be read otherwise (damaged) is moved aside
  (`….log.corrupt-<seconds>`), said in the log, and a new history
  started; what is moved aside is deleted after 30 days. The daemon also keeps every history in
  memory (within the machine's bound), so a read never waits on the disk.
- **Bounds**: at most 10,000 entries or 2 MiB a session, typing
  entries apart (Typing, below): past either, the oldest tenth goes, and
  the first entry left says how many went (`Dropped`). At most 64 MiB for
  the machine: past it, typing entries go first, then the oldest
  tenth of the history whose session ended longest ago (then
  of live ones, the oldest first), an ended history left with nothing
  but that note deleted; a live one always keeps its newest entry, its
  numbering and who is in it.
- **Typing** ("Ok then
  history can remain short and capped I would say"): `yori send` and
  `yori keys` make one `TypedInto` per caller (the terminal it came from
  and the person), terminal typed into and minute, from the entry's
  first: more within that minute count on it (`times`, and `last`, when
  the last was), and it is told again to the history's readers with the
  same number, which replaces the one shown ("api/1 (alice) typed into
  api/2 (12 times)"). Nothing waits for a minute to end: the next send
  after it makes a new entry. Typing entries (`TypedInto`, and any other
  per-send kind) have their own bound, the newest 500 a session: past it
  the oldest go, and the first left of them says how many went
  (`TypingDropped`, where the newest that went was). They never count
  toward the 10,000 entries or 2 MiB, and never make any other entry go;
  for the machine's 64 MiB they go first, those of the history that
  ended longest ago first. They are kept in a file of their own,
  `<session id>.typing.log` (the same format), written whole as each
  typing entry is made (so the one before it is written with its final
  count), at a handover, as the daemon stops and as the session ends,
  never for a count alone: a crash loses at most the counts of the
  minutes still open, never an entry. A daemon that starts has nothing
  open: the next send makes a new entry.
- **Kept**: 30 days after its session ends (`SessionEnded`), then
  deleted, by a timer that waits for the next expiry (looked at again at
  least hourly, the wall clock may jump) and on start; nothing is
  recorded in it after its end. A session that didn't come back after a
  daemon started and isn't there (it ended while no daemon ran) ends
  then; none does while the sessions file is a later release's, which
  sessions are there not being known, and one removed while the daemon
  runs ends only once it isn't there (architecture.md, Persistence). A
  damaged sessions file's sessions ended as the daemon started: theirs
  end then, but those whose terminals still run.
- **Who reads it**: an Owner of the machine only, over the network
  too (`SessionHistory`, `SessionsEnded`); a member is refused as for a
  session they may not see, and only an Owner's subscription is told of
  each new entry (`HistoryAdded`). The app's history tab and `yori
  history` (command-line.md) read it; `--json` is the export.

### Chat

Built (`yori_daemon::chat_relay`;
protocol.md, Chat in a session). Everyone with a role in a session can
write to everyone else in it, Viewers too. The messages are sealed by
the clients of the people in it (MLS, `crates/chat`); the session's
machine is the chat's **chat relay** and holds no key that opens one:

- **One chat a session**, the first that a device with a role opens. It
  lives as long as the session: when the session ends (its last terminal
  gone) its chat is deleted from the machine with everything held, at
  once. What each person's client keeps of it is the client's.
- **The daemon orders and passes.** It follows the chat's public state
  (who is in it, each device's chat key), takes
  the first commit made for each epoch and refuses the rest saying which
  epoch the chat is in, numbers everything it takes in one order with
  the time by its clock, and passes each thing to every device in the
  chat; a welcome and the pieces of the chat's history only to the
  newcomer they are for.
- **It holds what a device hasn't taken**, on disk
  (`state/chat-relay/<session id>/`, 0600 files in 0700 folders), each
  change written before it is answered, for up to 30 days, within 8 MiB
  or 10,000 items a chat (2 MiB of it one device's posts) and 64 MiB
  for the machine past each chat's first 256 KiB: one session's chat lets go
  of its own oldest to make room, never another's. A device says what it
  took once it has kept it; what it didn't comes again when its client is
  back. A device whose item went before it took it is **behind**: the
  daemon asks the chat to remove it, as for a lost role, and its client
  starts afresh and is let in again.
- **Who is in it** is decided by clients, never the daemon: a
  device that opened chat gives key packages and waits; a device in the
  chat adds it, with the one key package of that device the daemon
  gives it. The daemon refuses a commit that adds
  a device with no role in the session, anything posted by a device that
  isn't in the chat, and any proposal a device posts.
- **Who may remove**: the daemon takes a commit's
  removals only when it asked for them itself (a lost role, a device
  behind), or the commit is by a device of an owner of the session's
  machine: that removes a device from the chat alone, and it keeps its
  role. A member's commit removing anyone else who has a role is refused.
- **A chat nobody can follow** (each device in it lost its role or is
  behind) is deleted, so the next to open chat starts one afresh. While
  the trust store can't be read, nothing of a chat is changed.
- **A role taken away** ends that key's watch at once, and the daemon
  asks the chat to remove its device, signed with the machine's **relay
  key** (`chat-relay.key` in the home, made once, 0600, bound by the
  device key; it opens nothing), again after every commit until the
  device is gone. The first client that takes the request commits it.
- **The session history records nothing of chat**: not that a
  chat was opened, who is in it, nor that anything was said.
- **From inside a terminal** chat is only for the machine's own user's
  terminals: a member's terminal's calls are refused, since that
  member's keys aren't on this machine.

## Other machines: exec and files

For clients and agents, on any connected machine they have Owner on:

- **exec**: run a command without a terminal; return exit code, stdout,
  stderr (bounded), and whether it timed out. The process tree ends at
  exit, timeout or disconnect.
- **files**: read text (bounded), write atomically, edit by exact
  replacement (all edits apply or none do). Used by the app's file
  viewer and by agents.
- **put**: send a file or pasted image next to a terminal on its machine,
  and return the path (so pasting an image into a remote terminal works).

Settled for M3: exec and files are Owner only; put is
for an Owner or the terminal's driver, into a private folder per terminal
that is removed with it. Files can also list a folder and read bytes, not
only text. M3 proves them on one machine. From another machine they are the
same requests over QUIC, decided by the key that machine's connection
proved: a paired device is Owner of the machine (so it may run commands and
touch files), a member isn't. A relative path, and an exec with no folder,
start in this machine's home (`Places::home`): the folder the asker is in on
their own machine means nothing here. An exec ends with its connection,
which a link that goes quiet ends once the idle timeout has passed
(`network.idle_timeout`).

Commands run through the user's login shell environment, so the user's
PATH applies even when the daemon was started by SSH or at boot.
`YORI_HOME/bin` goes before it, so `yori` is found there too.

Built (`yori_daemon::transfer`, `files`, `holder::exec`; the messages are in
protocol.md, Exec, files and put):

- **The daemon decides.** Exec and the file requests need the grant of
  Owner of this machine: a connection granted some sessions, whatever its
  role there, is refused (`only an owner of this machine can run
  commands`), and the refusal names nothing. A put needs an Owner of the
  terminal's session or the connection that drives it when the put
  begins; one for a terminal outside the grant is refused as one that
  doesn't exist.
- **An exec runs in the current holder**,
  so it runs under exactly a terminal's limits: its own cgroup
  (`exec-<id>-…`, at most 4096 processes) in `yori.slice` with the memory
  guard, or `RLIMIT_NPROC` without cgroups, and a token of its own
  (`YORI_TERMINAL_TOKEN`), leading a session of its own with no
  controlling terminal. It runs `$SHELL -l -c 'exec "$@"'` with its
  arguments (fish: `exec $argv`; a shell that takes neither, such as
  nushell or csh: `/bin/sh -l` instead), in its folder (absolute or
  relative to home, checked to be a folder; the daemon's home, passed
  explicitly, if not given), with its `env` added to the daemon's
  environment (never `YORI_BIN` or `YORI_APP_YORI`, as a terminal), and its input (at most 1 MiB) or none. Its stdout and
  stderr are read through pipes as it writes them and sent on its
  channel within its credit, at most 1 MiB of each; the rest is read and
  dropped (cut), so it never waits on a full pipe.
- **An exec ends with everything it started**, as a terminal does: when
  it exits (then its cgroup is killed and its token and session swept
  before its end is told), at its timeout (60 s, at most an hour), when
  its channel is closed or its connection goes (the daemon asks the
  holder to end it: hangup, terminate, kill, 1 s apart), and when the
  daemon goes (the holder ends the execs of a daemon connection that
  ends). **A restart ends execs too**, a planned one included (`yori
  restart`, `just install`): terminals carry on in their holders, but a
  command run without one belongs to the daemon that ran it, and `yori
  exec` says `the daemon restarted; the command was ended`. If its holder
  dies, the daemon kills the exec's cgroup and sweeps its token and
  session itself. Once a daemon is handing over, new execs, file requests
  and puts are refused too (`the daemon is restarting; try again in a
  moment`), as new terminals are; a read or an upload under way ends when
  the daemon exits, as when its connection goes (an upload's partial file
  removed).
- **A holder with nothing to run exits:** after its last terminal or exec
  ends (the daemon sends `Retire`), and when its daemon goes while it has
  none, so an exec never leaves an idle holder behind; on a machine with
  no terminals each exec starts one first.
- **Files** are resolved in the daemon: absolute, or relative to home,
  at most 4096 bytes, symlinks followed (a write replaces the file a link
  leads to and keeps the link), `..` as the file system has it; the Owner
  may name any path the user can reach. Reads send at most 8 MiB (then
  cut); writes and edits make at most 8 MiB. A write goes to a temporary
  file in the same folder (`.<name>.yori-<random>`, 0600), flushed, given
  the file's mode (0644 for a new one), renamed into place, then the
  folder flushed; a write that fails or is cancelled removes it and the
  file is as it was. "Only if unchanged since" (a stamp: size, mtime,
  inode and ctime) is checked as it begins and just before the rename.
  Being a new file put in place, it keeps neither the old one's other
  hard links (they keep the old bytes) nor its extended attributes, so a
  file of another user's and a read-only file are refused. Files are
  opened `O_NONBLOCK` and must be regular files (a FIFO is refused at
  once). An upload with no byte for 60 s is cancelled.
  Edits apply in order, each old text exactly once, all or none. A
  listing holds every entry (hidden ones too) by name, at most 10 000.
- **Put** writes into `<base>/yori-<uid>/put/<terminal id>/` (`base`:
  `YORI_PUT_BASE` when it is set, which any daemon honours, a production
  one too, and which tests set to a folder in their scratch home
  (testing.md, Safety); else the daemon's `XDG_RUNTIME_DIR` when it is
  set and private, which no other user can reach; else its `TMPDIR`, else
  `/tmp`). Whichever base it is, a put checks it: it must be the user's
  or root's, and nobody else may write to it unless it is sticky (as
  `/tmp` is), so nobody else can rename what is in it; otherwise the put
  is refused (`… can be written by others and isn't sticky`). Below the
  base, everything goes through file descriptors, never a path twice:
  each folder is made 0700 and opened as itself, never through a symlink
  (`openat` with `O_NOFOLLOW`), checked to be the user's own and made
  private on the folder as opened; the file (0600, at most 64 MiB) is made
  in it as opened and linked to its name there, under a plain name of at
  most 255 bytes with no control character, never over a file already
  there (the next free name, `shot-2.png`). So a folder renamed, or
  swapped for a symlink, along the way meanwhile can't lead a put
  elsewhere. It is allowed as it begins and checked again as it ends
  (the terminal still runs; the sender is still an Owner or its driver):
  an exited terminal, which stays listed until removed, takes no files.
  The folder is removed when the terminal leaves the list (removed, the
  first of too many exited ones to go, or lost; an exited one still
  listed keeps it), the same way: each folder on the way opened as itself
  and checked to be the user's own and not writable by others, making
  nothing, then the files in the terminal's folder (never what a symlink
  there leads to) and the folder removed, each in its folder as opened.

## Settings (daemon `config.toml`)

`YORI_HOME/config.toml`, read once when the daemon starts (**Built**:
`name`, `keep_by_default` and `[network]`; `check_for_updates`). An unknown
key, a value of the wrong kind or one out of range is ignored, saying in
the log and in `yori net` what is used instead (`config.toml:
network.idle_timeout must be a whole number of seconds from 3 to 300; 30 s
is used`); a file that isn't TOML leaves every default. A typo never stops
the daemon. At most 64 KiB is read.

| Key | Default | Meaning |
|---|---|---|
| `name` | the host name | What this machine calls itself: offered when pairing or joining, shown by `yori key`. Made fit to be a name (no `/`, `:` or control characters, at most 64 characters). |
| `keep_by_default` | false | A terminal started without saying is kept: it comes back as a shell or resumed chat after a reboot. |
| `check_for_updates` | true | The daemon looks for a new release when it starts and every 5 minutes, and tells its owners (`yori --version`, the app's Update pill; protocol.md, New releases). `false`: it never contacts the releases' host by itself (`yori update` still does, when you run it), and says so in its log. One that can't be read is ignored as any other is, saying so (`config.toml: check_for_updates must be true or false; true is used`), and a `config.toml` that can't be read leaves it on. |
| `network.listen` | true | `false` never listens; a list of IP addresses (`["100.64.0.2"]`) listens only there (built: only while someone may be let in). An empty list is `false`. Fail closed: a value that can't be read, a `network` that isn't a table, or a `config.toml` that can't be read at all means nothing is listened on until it is fixed, saying why. |
| `network.port` | 4710 | The UDP port, the same on every machine (whether IANA has it is still open). 1 to 65535: `0` is refused. A port in use is said in `yori net` and tried again every 2 s, never swapped for another. The scenario harness and tests alone set `YORI_TEST_ANY_PORT`, taken only by a daemon a test started (`YORI_TEST_STARTED`, testing.md "Settings for tests"), which makes the daemon bind a port the OS picks on each listen address, said in `yori net`. |
| `network.announce` | true | Say so on the LAN while listening, where a LAN can reach it (built). |
| `network.lan` | true | `false`: nothing on the LAN at all, no announcing and no looking (`Nearby` and `WatchNearby` refused); one that can't be read is `false`, and so is it when `config.toml` can't be read or its `network` isn't a table. Every test daemon sets it. |
| `network.idle_timeout` | 30 | Seconds without a packet before a connection ends: 3 to 300. |
| `network.keepalive` | 5 | Seconds between keepalives while a connection is open: 1 to 60, and shorter than the idle timeout (half of it is used otherwise). |
| `network.relay` | Yori's hosted relay | This machine's **home relay** (built): `"relay.example.org"`, with `:port` when it isn't 443 and `#sha256:<64 hex>` for a relay known by its pin (the one `yori-relay` prints), or `"off"`. The daemon is at it only while it listens and someone needs the relay to reach it. One that can't be read is `"off"`, saying so: a typo never sends a machine to a relay its owner didn't name. The hosted relay has no name yet: until it has, the default (`relay.yori.invalid`, also when written by hand) is **no relay**, told to its owners as that (`NoRelay::Unnamed`): nothing for anywhere is made, and `yori pair --anywhere` and `yori invite --anywhere` say why. |
| `shell` | login shell | Program for new terminals (not read yet). |
| `scrollback` | 10000 | Lines kept per terminal (not read yet). |

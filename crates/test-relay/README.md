# yori-test-relay

Tests only: the relay program, `yori-relay`, started for a test.

The daemon side's tests (`yori-net`, `yori-relay-client`, `yori-daemon`,
`yori-client`) and the daemon's scenarios reach a relay as machines do:
a program of another repository, a released one once the relay has its own.
This crate runs it and reaches it only through what the relay keeps for
tests outside its repository, its interface for tests: the settings for
tests, the listening line, the counts socket and the stop. It uses nothing
of the relay's library and no daemon crate, so `yori-net`'s tests depend on
it without a cycle.

## Which relay

The program `YORI_RELAY_BIN` names. Every recipe that runs tests sets it
through `scripts/with-test-yori.sh`, when it is unset, to a release's
`yori-relay`, fetched and checked by the scenario runner; without it a
test fails saying so. A runner that had a relay for its runs some other
way (the daemon's end's fetches a release's when the variable is unset)
gives it with `use_program`, which beats the variable. A test that needs
one release's relay beside it names that program in its `Options`
(`program`), which beats both, for that relay alone.

## What a test gets

- `TestRelay::start()`, or `TestRelay::with(Options)`: where it listens
  (a port on 127.0.0.1 the OS picks, unless given), TCP elsewhere, its
  limits file's text, its timers, what certificate it shows and, where a
  test needs another, the relay program. It runs
  with nothing of the test's environment but the marker (the test's own
  process, its parent) and the settings asked for, in a process group of
  its own, its files in a scratch folder under `/tmp`. A start whose port
  is taken is tried again until it is free.
- `where_udp_is_blocked()`, `where_tcp_is_closed(limits)` and
  `with_tcp_at(port)`, for machines whose network blocks one of the two.
- `udp_addr()`, `tcp_addr()` and `pin()`, from its listening line; its
  certificates (`certificates.roots()`, `another()`, `expired()`), for a
  machine that checks it by name.
- `release()`: which release it is, as its `--version` says, for a
  test whose subject only a release from some point on has, which is
  then skipped with an older one, saying so.
- `counts()`: its counts, taken as it is asked; `logged()`: everything it
  said, in every start.
- `stop()`: SIGTERM, which tells every machine, and its exit waited for;
  `start_again()`: at the same addresses, showing the same certificate.
  Dropping it kills its process group; a relay whose test process is gone
  stops by itself.
- `WAIT`, `SHORT_GRACE` and `eventually` (`waiting`).

It lives on no runtime: its log is read on a `std` thread and its counts
asked on a `std` socket, so a test that drops its runtime mid-test reads
both still. The async forms run the same code off the test's runtime; a
test with no runtime calls `start_blocking()`, `counts_blocking()` and
`stop_blocking()`, and so does a synchronous closure that needs the counts.

## Tests

`src/` tests reading a release from a version line, the counts parser (a name it doesn't know passed over, one it
needs missing named), the listening line's two shapes, a relay without the
interface for tests refused naming its version, a taken port told apart
from a failure, and the scratch folder. `tests/` runs the relay program:
its counts, the settings passed to it, a taken port waited out, a start
again, and a test that drops its runtime.

```sh
scripts/with-test-yori.sh cargo nextest run -E 'package(yori-test-relay)'
```

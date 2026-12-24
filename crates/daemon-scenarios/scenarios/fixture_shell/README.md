# Scenario login-shell stand-in

The checked-launch scenarios select this typed executable explicitly through
MachineBuilder::shell. It never reads login profiles. Login adapter arguments
are validated and passed directly to their executable; ordinary source shells
use a non-login system shell with ENV/BASH_ENV removed. Production environment
capture still runs its fixed utility and decodes the dedicated pipe.

The companion fixture compiler writes warning-denied binaries under this
worktree's target directory, separately for each run. To use it in another
scenario, compile before creating the machine, pass its path to `.shell`, and
assert the capture marker in the reviewed fixture folder after checked launch.
Only the exact fixed environment-capture argv writes that marker: ordinary
remote exec and recovery cannot do so. This proves initial checked capture,
not another capture during adoption of an existing holder after restart.
It is plumbing evidence, not installed-shell or provider interoperability.

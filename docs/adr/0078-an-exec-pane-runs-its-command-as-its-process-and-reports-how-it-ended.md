# ADR-0078: An exec pane runs its command as its process and reports how it ended

A caller that starts a program in a pane and supervises it itself needs two things Wheel did not give: how the program ended, and a promise that wheeld will not start it again. `wheel pane run` types the command into the pane's shell, so no exit code exists (the shell stays and its status is the shell's), and a restart of wheeld types the command again into the restored pane's new shell while it was still running, unless the restore rules refuse it (sudo, su, doas, seen as root, or a `[restore]` deny rule) (ADR-0063 keeps terminals across a re-exec, but a full restart does not). A caller that records crashes, counts restarts and chooses what to resume then sees its program started twice. Both gaps are generic: any script that supervises a worker, a build or a server in a pane has them, and nothing in the change names a caller.

`wheel pane run --exec <pane> <command>` makes the command the terminal's process instead of a line typed into a shell. wheeld starts the pane's shell program (the `shell` setting for the folder, else `$SHELL`, else `/bin/sh`) as `<shell> -c <command>`, with the environment a pane's shell gets (`WHEEL_*`, `PATH`) and no startup files. The pane keeps the terminal's screen after the command ends. The pane's record in the layout gains `exec: {command, end}`; `end` is absent while the process runs.

`end` has three forms, written into the layout the moment the process ends (and so saved, and carried across a re-exec):

- `{"how":"exited","code":N}` — the process returned.
- `{"how":"signaled","signal":"Terminated"}` — a signal ended it; no code exists. The name is the C library's `strsignal` text, which is what `portable_pty` reports for a shell it started.
- `{"how":"lost"}` — wheeld restarted (not re-executed in place) while the process ran. A restart restores an exec pane as a plain shell in the same directory, never runs the command, and writes `lost`. An exec pane whose process had already ended keeps its `end`.

`pane_exit` (`wheel pane exit <pane> [--wait [--timeout S]] [--json]`) reads it: `{"state":"running"}`, `{"state":"ended","how":…,"code":…,"signal":…}` or `{"state":"gone"}` (no such pane; a closed pane is gone, so the answer survives only until the pane closes). With `wait_ms` the op waits that long for the end or for the pane to go and answers `running` on a timeout; the wait wakes on a notification wheeld raises when a terminal ends or the layout changes, never on a poll. A pane that is not an exec pane reports its shell's own end. A pane that is not a terminal is an error.

`wheel pane reload` on an exec pane starts a plain shell and drops the `exec` record: the process the record describes is the one the reload ended.

Alternatives considered: typing the command with a wrapper that writes `$?` to a file (a workaround that moves the launcher script into Wheel, and shell-specific); a `--no-restore` flag that keeps the shell (no exit code, since the pane's process would still be the shell); reading the process's exit code from the shell's prompt marks (not every shell marks them). Making the command the process is the one design where wheeld is the parent that waits on it, so the code and the signal are the kernel's.

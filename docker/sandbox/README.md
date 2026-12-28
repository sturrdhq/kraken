# Playground sandbox

This lets Pier safely run code that strangers write. It is only the sandbox and its
tests. The playground is in `server/`, and uses it if `KRAKEN_SANDBOX` is set.

The website uses it since December 2026. What the whole server lets visitors do is in
`server/SECURITY.md`. Deploying needs Jeremiah's approval first.

```
scripts/sandbox-test.sh
```

This builds the sandbox and attacks it in local Docker, with the same container
settings that Pier gives an app.

## How it works

The server puts the code in a folder of its own and runs two stages:

```
sandbox compile /tmp/kraken-a1b2c3 20017    # main.kr -> main, in that folder
sandbox run     /tmp/kraken-a1b2c3 20017
```

To format code, it runs one stage in a new folder:

```
sandbox format /tmp/kraken-d4e5f6 20018     # prints main.kr, formatted
```

The compile stage gives a new folder to the job's user. As this is root, it first makes
sure that it is the folder of a job:

- It is directly inside `TMPDIR`, or `/tmp` if that is not set. `fs.make_temp_dir` uses
  the same place.
- No part of the path is a symbolic link.
- It belongs to root, has mode 700, and has only `main.kr`, which is not a link.

If any of this is not true, nothing changes and nothing runs. The format stage makes sure
of the same things, but the folder stays with root. The sandbox opens `main.kr` itself, and
the formatter gets it as its input.

The exit codes 123 (too much output), 124 (too much time) and 125 (the sandbox itself does
not work) only come from the sandbox. If the program ends with one of them, the sandbox
ends with 1.

| | Compile stage | Run stage | Format stage |
| :--- | :--- | :--- | :--- |
| Runs | `kraken` and `clang` | the compiled program | `kraken fmt` |
| Can read | `/usr` (compiler, C headers, libraries) and its own folder | the program itself, `libc` and `libm` | `/usr` and the code |
| Can write | its own folder | nothing | nothing |
| Network | no | no | no |
| Can start processes | up to 32 | no, but up to 63 threads | up to 32 |
| Memory | 1 GB for each process | 384 MB | 1 GB for each process |
| Time | 10 s, or 8 s of CPU | 5 s, or 3 s of CPU | 5 s, or 3 s of CPU |
| Output | 64 KB | 256 KB | 1 MB |

On a Mac, a small program takes about 0.1 s to compile and 0.01 s to run.

Programs with `std/sqlite` or `std/tls` also need SQLite or AWS-LC, and building those
takes minutes. So `Dockerfile` builds them once and puts them into
`/usr/local/lib/kraken`, where `kraken` looks for finished libraries. libdeflate for
`std/compress` is there too. They only fit the same `kraken` and the same `clang`. An
image with another version of one of them has to build them again. Otherwise such
programs reach the time limit. `test.sh` has a program for each.

## Why it is not built on namespaces

Pier runs an app as one Docker container with Docker's normal limits. In there,
new namespaces and nested cgroups are refused, even for root. So tools such as
`bwrap`, `nsjail` and Docker itself cannot work. The sandbox uses what does work:
a separate user for each job, Landlock for files, seccomp for system calls, and
resource limits. If one of them is missing, the sandbox does not run the job.

## What the server has to do

- Start as root, because only root can switch to the job's user.
- Give each running job its own user number from 20000 to 29999. Start from a random
  one. Linux counts processes for each number on the whole machine, so a preview and
  production should not use the same numbers.
- Keep the numbers 30000 to 39999 unused. The sandbox uses the job's number plus
  10000 to clean up.
- Make the folder with `fs.make_temp_dir`, write only `main.kr` into it, and delete it
  afterwards. `main.kr` stays with root, so others have to be able to read it, which is
  normal. The folder keeps them out.
- If `TMPDIR` is set, use a folder of root that others cannot change, or one with the
  sticky bit, like `/tmp`.
- Watch the free disk space. A compile job can write files of up to 32 MB each,
  and nothing limits how many. Stop taking jobs when space is low.
- Let the sandbox end by itself, which it does soon after its time limit. If the
  server kills it, processes that the job started can stay. They are only killed
  when a later job with the same user number ends.
- Refuse large code. 1 MB of simple functions took almost 10 s to compile. 64 KB
  is plenty for a playground.
- Limit how many jobs run at once. The memory limits are for each process, and
  Pier gives an app 1 GB in total by default. If memory runs out, Linux stops jobs
  before the server. The tests check this.

## Results on the real Pier server

On 27 December 2026, all 104 tests passed there, with the task system of `d9cdaff0`. The
numbers below are from 24 December 2026, when `scripts/pier-probe.sh --deploy` ran the first
42 tests there.

- The server has an x86-64 processor and Linux 6.8.
- Landlock is on, at version 4. That version cannot limit signals, so only the
  separate users stop a job from freezing the clean-up. The tests cover that.
- No attack got out. 41 of 42 tests passed. The other one expected a very large
  program to run out of memory, but it reached the time limit first. The test now
  accepts both.

| Program | Compile | Run |
| :--- | ---: | ---: |
| 1 function | 0.23 to 0.52 s | about 0.01 s |
| 200 functions, 25 KB | 0.7 s | about 0.02 s |
| 1,000 functions, 126 KB | 1.5 s | about 0.01 s |

The probe ran at the lowest priority next to the other apps, so these times are on
the slow side.

## Risks that remain

All jobs share the server's Linux kernel, so a bug
in Linux itself could let a job out. A separate virtual machine for each job would
be stronger, but Pier does not offer that.

The run stage may start threads, because tasks need them. With threads, a program can
try races inside Linux that a single thread cannot. So seccomp only lets three calls
through in one form:

- `clone` with the flags of `pthread_create`. It can't be used for a new process or namespace.
- `futex` for waiting and waking up, without the kinds that had holes in Linux before.
- `execve` once, for the start of the program. Otherwise a thread could start the program
  again and outlive a sandbox that was killed, or use memory that no limit counts.

The sandbox itself reads the exact CPU time that the program and its threads have used, at least
every 50 ms, and more often close to the limit. Linux's own limit (`RLIMIT_CPU`) is the second
line, because it only estimates that time. For `clang` in the compile stage, there is only the
limit of Linux, and the 10 s.

All threads of a job share its limits for memory and CPU time, and a job has the lowest
priority, so many threads don't take the processor from the server. On the real server, a
program could have between 839 and 1,642 waiting tasks at once before its memory was full.

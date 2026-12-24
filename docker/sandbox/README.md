# Playground sandbox

This tests whether Pier can safely run code that strangers write. It is only the
sandbox and its tests. The playground server comes later and will be written in
Kraken.

**Nothing here has been deployed. Deploying needs Jeremiah's approval first.**

```
scripts/sandbox-test.sh
```

This builds the sandbox and attacks it in local Docker, with the same container
settings that Pier gives an app.

## How it works

The server puts the code in a folder of its own and runs two stages:

```
sandbox compile /jobs/17 20017    # /jobs/17/main.kr -> /jobs/17/main
sandbox run     /jobs/17 20017
```

| | Compile stage | Run stage |
| :--- | :--- | :--- |
| Runs | `kraken` and `clang` | the compiled program |
| Can read | `/usr` (compiler, C headers, libraries) and its own folder | the program itself, `libc` and `libm` |
| Can write | its own folder | nothing |
| Network | no | no |
| Can start processes | up to 32 | no |
| Memory | 1 GB for each process | 256 MB |
| Time | 10 s, or 8 s of CPU | 5 s, or 3 s of CPU |
| Output | 64 KB | 256 KB |

A small program takes about 0.1 s to compile and 0.01 s to run.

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
- Make the folder with mode 700, owned by that user, and delete it afterwards.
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

## What we do not know yet

These need one test on the real Pier server:

1. Whether its Linux has Landlock turned on. It needs version 5.13 or newer.
   Limits on network ports and signals need newer versions, but seccomp and the
   separate users already cover those. The tests also attack a build that only
   uses what the oldest of these versions has.
2. Whether its processor is x86-64. The sandbox has only been tested on arm64. It
   builds for x86-64, but the emulator on a Mac lacks a Linux feature it needs, so
   there it refuses to run any job.
3. How fast it compiles there with 1 GB of memory.

Two risks remain in any case. All jobs share the server's Linux kernel, so a bug
in Linux itself could let a job out. A separate virtual machine for each job would
be stronger, but Pier does not offer that. And if Kraken gets `spawn`, the run
stage has to allow threads, which needs a small change in `sandbox.c`.

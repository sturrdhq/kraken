# What the server lets strangers do, and what stops them

Everybody can use the website without an account. There are no cookies and no passwords, and the server needs no secret to work.

## What a stranger can send

| Request | What happens | What stops misuse |
| :--- | :--- | :--- |
| `GET` for pages, `css`, `js`, `img`, `fonts`, `examples` | A file from `site/` or a page from `docs/` | Only these folders. No name that starts with a dot. The real path has to stay inside the folder, also after links (`read_safe_file` in `app.kr`) |
| `GET /install.sh`, `/download/...` | One of nine fixed files, from memory | A list of names that is read at the start (`downloads.kr`). An address never becomes a path |
| `GET /search?q=` | A search in the text of the docs | At most 200 characters. The words are quoted for FTS5 and bound as a value, never part of the SQL |
| `POST /api/share`, `GET /api/share/:id` | Keeps a program for 1 minute to 24 hours | 64 KB and 5,000 lines each, 2,000 at the same time (about 130 MB), then `503`. The names have 128 random bits |
| `POST /api/fmt` | `kraken fmt` in the sandbox | See below |
| `POST /api/run` | **Compiles and runs the program of a stranger** in the sandbox | See below |

`POST` needs `application/json`, so another website can't send one from a visitor's browser. Every answer of the website has a strict `Content-Security-Policy`, `nosniff` and `X-Frame-Options: DENY`. A shared program is only shown as text.

A request can have 1 MB, 32 KB of headers, and 15 seconds to arrive. A connection ends after 100 requests. At most 128 MB can wait for slow visitors.

## Running a program

1. **No C.** A program with the word `extern` anywhere, also in a comment, is refused before the compiler starts (`has_extern` in `runner.kr`). So a program can only do what Kraken and its library allow.
2. **Two at a time.** Others wait up to 10 seconds, and then get `503`.
3. **The sandbox** (`docker/sandbox/sandbox.c`) assumes that step 1 has failed and the program does what it wants:
   - Each job has a Linux user of its own, and everything of that user is killed at the end.
   - **Files:** Landlock. The program can read itself, `libc` and `libm`, and write nothing. The compiler can read `/usr`, and write only in the folder of the job.
   - **System calls:** seccomp has a list of what is allowed. There is no network, no new process, and `execve` works once.
   - **Threads:** up to 63, only in the form that `pthread_create` uses. Tasks need them.
   - **Limits:** 5 seconds, 3 seconds of processor time, 384 MB and 256 KB of output for the program. 10 seconds and 1 GB for the compiler.
4. **If a part of the sandbox can't be set up, nothing runs.** The visitor gets a `500`, and the reason is only in the log.

`docker/sandbox/test.sh` attacks all of this, and `scripts/deploy-site.sh --probe` does it on the real server.

## What is still open

- **One visitor can take both places.** There is no limit for each visitor, so somebody who sends programs all the time makes the others wait or get `503`. The pages still work. All 2,000 places for shared programs can be taken in the same way.
- **All jobs share the kernel of the server.** A hole in Linux itself could let a job out into the container, which runs as root, next to other apps on the same machine. A virtual machine for each job would be stronger, but Pier has none.
- **Threads make it larger.** With them, a program can try races in the kernel that a single thread can't.
- **The disk during a compile job.** A compiler that was taken over could write many files of 32 MB in 10 seconds. The folder is deleted afterwards. The server doesn't look at the free space.
- **`KRAKEN_SANDBOX` has to be set.** Without it, programs run without a sandbox, which is for a developer's own computer. The image sets it.
- **The checksums of the downloads come from the same server as the downloads.** They find a broken download, but not a server that somebody has taken over. There is no signature.
- **The log has the address of the connection and the path of each request**, so also the names of shared programs.

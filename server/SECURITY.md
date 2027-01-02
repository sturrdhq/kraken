# What the server lets strangers do, and what stops them

Everybody can use the website without an account. There are no cookies and no passwords, and the server needs no secret to work.

## What a stranger can send

| Request | What happens | What stops misuse |
| :--- | :--- | :--- |
| `GET` for pages, `css`, `js`, `img`, `fonts`, `examples` | A file from `site/` or a page from `docs/` | Only these folders. No name that starts with a dot. The real path has to stay inside the folder, also after links (`read_safe_file` in `app.kr`) |
| `GET /install.sh`, `/download/...` | One of nine fixed files, from memory | A list of names that is read at the start (`downloads.kr`). An address never becomes a path |
| `GET /search?q=` | A search in the text of the docs | At most 200 characters, and each word counts once. The words are quoted for FTS5 and bound as a value, never part of the SQL |
| `POST /api/share`, `GET /api/share/:id` | Keeps a program for 1 minute to 24 hours | 64 KB and 5,000 lines each. 20 at the same time for each visitor, then `429`. 2,000 for all together, about 200 MB on the disk, then `503`. The names have 128 random bits |
| `GET /packages`, `/api/packages?q=` | Shows and searches packages | At most 200 characters, quoted for FTS5 and bound as a value |
| `POST /packages/add`, `/api/packages` | **Loads a stranger's repository** and makes pages from it | See [Reading a package](#reading-a-package) |
| `POST /api/fmt` | `kraken fmt` in the sandbox | See below |
| `POST /api/run` | **Compiles and runs the program of a stranger** in the sandbox | See below |

`POST` needs `application/json`, so another website can't send one from a visitor's browser. Only `/packages/add` takes a form, because it has to work without JavaScript. Another website could send that one, but all it can do is add a public address, which anybody can do anyway. Every answer of the website has a strict `Content-Security-Policy`, `nosniff` and `X-Frame-Options: DENY`. A shared program is only shown as text.

A request can have 448 KB, 32 KB of headers, and 15 seconds to arrive. The JSON is read straight into three fields, so everything else in it takes no memory. A connection ends after 100 requests. At most 128 MB can wait for slow visitors.

## The website has no rights of root

The container starts one small C program as root, `docker/sandbox/launcher.c`. It starts the website as the user `site`, who has no rights: this user can't change the files of the website, the compiler or the sandbox, and can only write to the database and to `/tmp`.

Only root can give each job a user of its own. So the launcher does the jobs of the playground, and the website asks it through a local socket. There are three requests: "compile and run this text", "format this text" and "describe this package". A request has no path, no user, no number of a job and no option.

- Only root and `site` can open the socket, and the launcher asks Linux who the other side is.
- A job gets one of the two places when its whole request is there. A request has 2 seconds to arrive, and 8 can be open at once.
- Each request is read by a process of its own. The first process of the launcher never touches what the website sends, so the website can't stop it. It ends everything that takes too long.
- `site` is another user number at each start. The launcher gives it the folder of the database, but only if that belonged to root or to an earlier `site`. If anybody else owns the folder, the website doesn't start. So a disk that is mounted there later needs root as its owner, and two containers can't use it at the same time.
- The database of the package index is in another folder, which Pier names in `DATABASE_PATH`. Two versions of the website use it at once during a deployment, and each has another user number. Pier makes it for a user of its own and open to everybody. Before anything else runs, the launcher closes it: its owner stays, so Pier can still save the database, and only a fixed group (10000) can enter besides. Only the website is in this group, and never a job. The files in it are open to everybody who can enter. This happens at each start. If Pier opens the folder again in between, the sandbox still keeps every job out. If a file of the database is a link, has a second name, or belongs to a job, or if the folder belongs to a job or to an earlier `site`, the website starts without the index, and the log says why.
- `site` can have at most 320 processes and threads. So the website can't use up what the launcher needs to end a job.
- The folder of a job is in `/run/jobs`, where only root can make something. A helper with the user of the job empties it, and root only deletes the empty folder. So a link or a very deep folder of a job never leads root anywhere.
- The user of a job is used again only when all its processes have ended and its folder is gone.
- The launcher keeps 5 of the rights of root: to give a folder away, to open it, to end processes, and to change the user and the group.
- If the website ends, so do the launcher and all jobs. Pier then starts the container again.

**What somebody who takes over the website could still do:** read and change shared programs and the package index, show other pages to visitors until the next start, use the network of the container, and start programs in the sandbox.

`docker/sandbox/launcher-test.sh` attacks all of this from the place of the website.

### After somebody has taken over the website

The bad version still runs while the repaired one starts, and both can write in the folder of the package index. So the bad one can break the database in a way that ends the new website at once, and Pier would keep the bad one. What is in the database is also from the attacker. So:

1. `pier env set KRAKEN_INDEX=off --project kraken`, then deploy the repaired version. It starts without the index and never opens that folder. Its pages about packages say that there is no index right now.
2. Wait until the old version has ended.
3. Give the project a new, empty database, and don't copy anything from the old one. The index can read all packages again from their addresses.
4. `pier env rm KRAKEN_INDEX --project kraken`, then deploy again.

The shared programs are in another folder, which only one version has. They are gone with each new version.

## Running a program

1. **No C.** A program with the word `extern` anywhere, also in a comment, is refused before the compiler starts (`has_extern` in `runner.kr`). So a program can only do what Kraken and its library allow. That is only as good as the borrow checker: with a mistake in it, a program could do anything also without this word. So don't rely on this step. The sandbox has to hold alone.
   - A visitor sends the text of one file, and the server only writes `main.kr`. So there is no `kraken.toml`, and with it no `[c]` with C files and no `[dependencies]` from the internet. The compiler never runs anything of the program while it builds it.
2. **Two at a time.** Others wait up to 10 seconds, and then get `503`. One visitor can have 2 programs that run or wait, and all together 20.
3. **The sandbox** (`docker/sandbox/sandbox.c`) assumes that step 1 has failed and the program does what it wants:
   - Each job has a Linux user of its own, and everything of that user is killed at the end.
   - **Files:** Landlock. The program can read itself, `libc` and `libm`, and write nothing. The compiler can read `/usr`, and write only in the folder of the job.
   - The launcher deletes this folder afterwards, see above.
   - **System calls:** seccomp has a list of what is allowed. There is no network, no new process, and `execve` works once. So `http.get`, `std/net`, `std/tls` and `std/exec` only give an error.
   - **Threads:** up to 63, only in the form that `pthread_create` uses. Tasks need them.
   - **Limits:** 5 seconds, 3 seconds of processor time, 384 MB and 256 KB of output for the program. 10 seconds and 1 GB for the compiler.
4. **If a part of the sandbox can't be set up, nothing runs.** The visitor gets a `500`, and the reason is only in the log. It is the same if the launcher doesn't answer.

`docker/sandbox/test.sh` attacks all of this, and `scripts/deploy-site.sh --probe` does it on the real server.

## Reading a package

Somebody sends the address of a repository. Everything in that repository is the data of a stranger.

1. **Which server is asked.** Only `github.com`, `gitlab.com` and `codeberg.org`, only with https, and never another one after a redirect (`git.kr`). The address is taken apart and put together again, so it can't lead to a computer inside our network.
2. **How much is loaded.** 4 MB for the list of tags, 20 MB and 60 seconds for one version, 24 MB with its libraries, and no file above 1 MB. At most 30 libraries.
3. **How often.** One visitor can send 10 addresses in an hour. At most 200 wait, and one is read at a time. A repository is asked at most once a minute, so nobody can use this website to flood another one. There are at most 5,000 packages with 100 versions each, and the database stops at 1 GB.
4. **The website never opens the files.** It gets one packed file from the git server and hands it to the launcher as it is. Only the sandbox opens it, with a user of its own, without network, and with the same rules for files and system calls as the compiler in the playground. It has 10 seconds, 8 seconds of processor time, and 1 GB for each process. The answer can have 1 MB.
5. **Nothing of a package runs,** and there is no checkout, so git runs no hooks and follows no links.
6. **What gets into a page.** All text goes through `escape_html` or `std/markdown`, which knows no HTML. Pictures become links, so nobody sees who reads a page. Links only go to `https`, `http` and places in the same page, with `nofollow`. Tests put text that attacks into the README, comments, names, versions, error messages and addresses, and look for everything that a browser would do with them (`stdlib/test_package_pages.kr`, `package_pages.kr`). Signs that turn a text around, so that code looks like other code, are shown as `[U+202E]` and the like. Signs that do something in a terminal are left out, because `kraken search` prints names and descriptions there.
7. **How large a page gets.** A README or a comment ends after 250 KB, and each part of a page soon after 2 MB, such as the table of a module or its items. A sentence on the page says so. The parts add up, so a whole page could have up to about 8 MB. The website doesn't send a page over 1 MB: a short one says that it is too large, with a link to the code. It remembers up to 1,000 of them, so they aren't made again for each visitor. Only one page of a package is made at a time. Whoever waits longer than 10 seconds for that gets the answer 503.
8. **A version stays as it was.** If its tag leads to other code later, the page keeps the first content and says so.

**Nobody checks what a package does.** The pages say so, and show what each one can reach. The owner of the server can hide an address, see [README.md](README.md#hiding-a-package).

## What is still open

- **Many addresses together can still take all places**: 10 for the programs, and 100 for the shared ones. The pages still work then. An office or a school behind one address counts as one visitor.
- **Who a visitor is** comes from `X-Forwarded-For` (`KRAKEN_VISITOR_HEADER`). The proxy of Pier replaces what a visitor sends in it; this was tried on 27 December 2026. Another app on the same machine could get around the proxy if it reaches the container directly.
- **With IPv6, one visitor usually has a whole network of addresses**, and each one would count as a visitor of its own. The website has no IPv6 address today. If it gets one, the first 64 bits have to count as the visitor.
- **Searches wait for each other.** Hundreds at once make the search slow, but not the pages.
- **All jobs share the kernel of the server.** A hole in Linux itself could let a job out into the container, and maybe to other apps on the same machine. A virtual machine for each job would be stronger, but Pier has none.
- **A program can ask whether a file exists**, also outside of its folder, with `fs.exists`. Landlock only stops it from opening files, listing folders and changing anything.
- **Threads make it larger.** With them, a program can try races in the kernel that a single thread can't.
- **The disk during a compile job.** A compiler that was taken over could write many files of 32 MB in 10 seconds. The folder is deleted afterwards. The server doesn't look at the free space.
- **`KRAKEN_SANDBOX` has to be set.** Without it, programs run without a sandbox, which is for a developer's own computer. The image sets it to `ask-launcher`.
- **The checksums of the downloads come from the same server as the downloads.** They find a broken download, but not a server that somebody has taken over. There is no signature.
- **The log has the path of each request**, so also the names of shared programs. It has the address of the proxy, and not of the visitor. The database only has a hash of it, which can't be turned back. If the compiler crashes with a program, the log has the place in the compiler, and nothing of the program.

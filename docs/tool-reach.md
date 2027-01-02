# kraken reach

Shows what a program and its [libraries](libraries.md) can use outside of the program: files, the network, other programs, C code and environment variables.

## Example

The program `shop` uses two libraries. Run this in its folder:

```sh
kraken reach
```

```text
main            files
  files: std/fs, in src/main.kr:7:50
colors 1.4.0    nothing outside of the program
settings 1.0.0  files
  files: std/fs, in src/settings.kr:3:44
```

Each module of the program has a list, and each library. The lines below it say where in the code that is. For a library, the place starts at its own folder.

In the folder of a library, `kraken reach` shows the list that programs will see. For one file, write `kraken reach hello.kr`.

## What is on the list

| On the list | After `--allow` | What it stands for |
| :--- | :--- | :--- |
| files | `files` | [`read_file`](ref-built-in-functions.md), [`std/fs`](std-fs.md), [`std/sqlite`](std-sqlite.md), [`os.chdir`](std-os.md#chdir) and [`http.save`](std-http.md#save) |
| the network | `net` | [`std/net`](std-net.md), [`std/tls`](std-tls.md), and in [`std/http`](std-http.md) a server, a call, `Response.stream` and `Response.take_over` |
| other programs | `programs` | [`std/exec`](std-exec.md) |
| C code | `c` | [`extern "C"`](ref-c.md), and `[c]` in `kraken.toml` |
| environment variables | `env` | [`os.env`](std-os.md#env) and [`os.env_all`](std-os.md#env_all) |

- **Code counts when it is there**, also if nobody calls it. So the list can show more than what really happens, and code can't hide by never running in a test.
- **It follows the code** through other modules and libraries.
- **C code of another module** counts too. If `sdl.kr` declares [`pub` functions of C](ref-c.md#use-it-in-other-files) and `draw.kr` uses one, both have C code. The line for `draw` then names the other module: `C code: sdl, in src/draw.kr:3:26`.
- **Tests** have a line of their own: `files, only in tests`. The tests of a library don't run in your program.
- **Not on the list** is what every program can do: print, read its input and its arguments, ask for the time, and end.

The compiler makes the list, and nothing of it is in the finished program. If the program has an error, there is no list.

## What it can't do

- **The list only helps before the first run of a program.** Nothing holds a library back while the program runs. So read the list first, and then run the program.
- **What a program gives to a library isn't on the list of the library**, if the library only calls it. That can be a closure that reads a file, or an open database behind a [trait](ref-traits.md). It is on the list of your own module. If the library names the type itself, such as `sqlite.Db`, its list has files too.
- **It doesn't say which** files, or which servers.
- **C code can do everything**, so the list only says that there is some. That is why `kraken add` [asks first](libraries.md#c-code-in-a-library).

## When a library wants something new

[`kraken.lock`](tool-project.md#krakenlock) has the list of each [library from git](libraries.md#from-git). When you add a library, `kraken add` shows what it can reach. If a later version wants more, nothing changes until you say yes:

```sh
kraken update colors
```

```text
error: example.com/ada/colors 1.5.0 wants something new: the network (std/net, in src/colors.kr:6:23)
help: nothing was changed. To accept it: `kraken update colors --allow net`
```

Look at this place in the repository of the library. If you can't see why it needs that, keep the old version and ask the author. If it is right, accept it:

```sh
kraken update colors --allow net
```

- **More than one** goes with a comma: `--allow files,net`.
- **[`kraken add`](tool-cli.md#kraken-add) and [`kraken remove`](tool-cli.md#kraken-remove)** ask in the same way, because they can change versions too.
- **Every build** compares the code of every library that the program imports with `kraken.lock`. If it can reach more than the file says, the build stops: `` `kraken.lock` doesn't say that `colors` 1.5.0 can reach the network ``. Then `kraken add` asks again.
- **Keep `kraken.lock`.** Without it, every library counts as new, and nothing asks.
- **A library in a folder**, with `path`, isn't in `kraken.lock`. So nothing asks there, but `kraken reach` shows it.

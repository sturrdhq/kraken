# A to Z

Every keyword, operator, type, function and method, with a link to where it is explained.

## Symbols

| Name | What it is |
| :--- | :--- |
| [`!`](ref-operators.md#logic) | && is true if both sides are, \|\| if at least one is, and ! turns a bool around. |
| [`!=`](ref-operators.md#comparison) | == != < <= > >= give a bool. |
| [`"""`](ref-text.md#over-several-lines) | Put """ before and after a text that has several lines. |
| [`%`](ref-operators.md#arithmetic) | + - * / % work on two numbers of the same type and give that type. |
| [`%=`](ref-operators.md#assignment) | = gives a variable, field or item a new value. |
| [`&`](ref-borrowing.md#t) | A pointer to read. |
| [`&&`](ref-operators.md#logic) | && is true if both sides are, \|\| if at least one is, and ! turns a bool around. |
| [`&mut`](ref-borrowing.md#mut-t) | A pointer to change. |
| [`*`](ref-operators.md#arithmetic) | + - * / % work on two numbers of the same type and give that type. |
| [`*=`](ref-operators.md#assignment) | = gives a variable, field or item a new value. |
| [`+`](ref-operators.md#arithmetic) | + - * / % work on two numbers of the same type and give that type. |
| [`+=`](ref-operators.md#assignment) | = gives a variable, field or item a new value. |
| [`-`](ref-operators.md#arithmetic) | + - * / % work on two numbers of the same type and give that type. |
| [`-=`](ref-operators.md#assignment) | = gives a variable, field or item a new value. |
| [`..`](ref-operators.md#range) | a..b is every whole number from a up to b, without b. |
| [`/`](ref-operators.md#arithmetic) | + - * / % work on two numbers of the same type and give that type. |
| [`/*`](ref-syntax.md#comments) |  |
| [`//`](ref-syntax.md#comments) |  |
| [`/=`](ref-operators.md#assignment) | = gives a variable, field or item a new value. |
| [`<`](ref-operators.md#comparison) | == != < <= > >= give a bool. |
| [`<<`](ref-operators.md#bits) | & \| ^ << >> and ~ work on integers. |
| [`<=`](ref-operators.md#comparison) | == != < <= > >= give a bool. |
| [`==`](ref-operators.md#comparison) | == != < <= > >= give a bool. |
| [`>`](ref-operators.md#comparison) | == != < <= > >= give a bool. |
| [`>=`](ref-operators.md#comparison) | == != < <= > >= give a bool. |
| [`>>`](ref-operators.md#bits) | & \| ^ << >> and ~ work on integers. |
| [`?`](ref-optionals.md) | `T?` and `none`. |
| [`?:`](ref-operators.md#one-of-two-values) | condition ? a : b gives a if the condition is true and b if not. |
| [`^`](ref-operators.md#bits) | & \| ^ << >> and ~ work on integers. |
| [`_`](ref-variables.md#let) | let name = value makes a variable. |
| [`\|`](ref-operators.md#bits) | & \| ^ << >> and ~ work on integers. |
| [`\|\|`](ref-operators.md#logic) | && is true if both sides are, \|\| if at least one is, and ! turns a bool around. |
| [`~`](ref-operators.md#bits) | & \| ^ << >> and ~ work on integers. |

## A

| Name | What it is |
| :--- | :--- |
| [`.abs`](ref-all-methods.md#abs) |  |
| [`acos`](std-math.md#acos) | `std/math` · Computes the arccosine of `x` (result in radians). |
| [`.all`](ref-lists.md#all) | Whether f says yes to every item. |
| [`Answer`](std-http.md#answer) | `std/http` · What a server has sent back, all of it. |
| [`Answer.json`](std-http.md#answerjson) | `std/http` · Reads the body as JSON. |
| [`Answer.text`](std-http.md#answertext) | `std/http` · Returns the body as text. |
| [`.any`](ref-lists.md#any) | Whether f says yes to at least one item. |
| [`.append`](ref-lists.md#append) | Moves all items of another list to the end of this one. |
| [`append_bytes`](std-fs.md#append_bytes) | `std/fs` · Appends raw `data` bytes to the file at `path`, creating it if it does not exist. |
| [`append_file`](std-fs.md#append_file) | `std/fs` · Appends `text` to the file at `path`, creating it if it does not exist. |
| [`argon2id`](std-crypto.md#argon2id) | `std/crypto` · Derives `out_len` bytes using RFC 9106 Argon2id (version 0x13). |
| [`args`](std-os.md#args) | `std/os` · Returns the command-line arguments passed to this program, starting with the program name. |
| [`as`](ref-conversions.md#as) |  |
| [`asin`](std-math.md#asin) | `std/math` · Computes the arcsine of `x` (result in radians). |
| [`assert`](ref-built-in-functions.md#assert) | A panic if the condition is false. |
| [`atan`](std-math.md#atan) | `std/math` · Computes the arctangent of `x` (result in radians). |
| [`atan2`](std-math.md#atan2) | `std/math` · Computes the four-quadrant arctangent of `y` and `x` (result in radians). |
| [`atan2_f32`](std-math.md#atan2_f32) | `std/math` · Computes the 32-bit four-quadrant arctangent of `y` and `x` (in radians). |
| [`auto`](ref-closing.md) | `auto fn close`. |

## B

| Name | What it is |
| :--- | :--- |
| [`basename`](std-path.md#basename) | `std/path` · Returns the last part of a path: `c.txt` for `a/b/c.txt`, and `b` for `a/b/`. |
| [`BigInt`](std-json.md#bigint) | `std/json` · A whole number that doesn't fit in an `int`. |
| [`BigInt.digits`](std-json.md#bigintdigits) | `std/json` · Returns the number as text, with a `-` if it is below 0. |
| [`binary_search`](std-collections.md#binary_search) | `std/collections` · Finds a value in a sorted list. |
| [`Body`](std-http.md#body) | `std/http` · The content of a response. |
| [`Body.bytes`](std-http.md#bodybytes) | `std/http` · The bytes, without copying them. |
| [`Body.is_empty`](std-http.md#bodyis_empty) | `std/http` · Whether there is nothing in it. |
| [`Body.len`](std-http.md#bodylen) | `std/http` · How many bytes there are. |
| [`bool`](ref-bool-and-char.md#bool) | The two values are true and false. |
| [`bool`](std-random.md#bool) | `std/random` · `true` or `false`, each in half of the cases. |
| [`break`](ref-loops.md#break-and-continue) | break ends the loop. |
| [`BTreeIter`](std-collections.md#btreeiter) | `std/collections` · What `BTreeMap.iter` and `BTreeMap.range_iter` return. |
| [`BTreeIter.next`](std-collections.md#btreeiternext) | `std/collections` · The next entry, or `none` at the end. |
| [`BTreeMap`](std-collections.md#btreemap) | `std/collections` · A map that keeps its keys in order, from small to large. |
| [`BTreeMap.clear`](std-collections.md#btreemapclear) | `std/collections` · Removes everything. |
| [`BTreeMap.contains`](std-collections.md#btreemapcontains) | `std/collections` · Whether there is an entry with this key. |
| [`BTreeMap.entries`](std-collections.md#btreemapentries) | `std/collections` · A list with what `iter` gives. |
| [`BTreeMap.get`](std-collections.md#btreemapget) | `std/collections` · The value for a key, or `none`. |
| [`BTreeMap.get_mut`](std-collections.md#btreemapget_mut) | `std/collections` · The same as `get`, to change the value in place. |
| [`BTreeMap.insert`](std-collections.md#btreemapinsert) | `std/collections` · Sets the value of a key, and returns the value it had before. |
| [`BTreeMap.is_empty`](std-collections.md#btreemapis_empty) | `std/collections` · Whether there is nothing in it. |
| [`BTreeMap.iter`](std-collections.md#btreemapiter) | `std/collections` · Goes over all keys and values in order: `for e in map.iter() { print(e.key, e.value) }`. |
| [`BTreeMap.len`](std-collections.md#btreemaplen) | `std/collections` · How many entries there are. |
| [`BTreeMap.max`](std-collections.md#btreemapmax) | `std/collections` · The largest key and its value. |
| [`BTreeMap.min`](std-collections.md#btreemapmin) | `std/collections` · The smallest key and its value. |
| [`BTreeMap.new`](std-collections.md#btreemapnew) | `std/collections` · Makes an empty map. |
| [`BTreeMap.range`](std-collections.md#btreemaprange) | `std/collections` · A list with what `range_iter` gives. |
| [`BTreeMap.range_iter`](std-collections.md#btreemaprange_iter) | `std/collections` · Goes over the keys from `low` up to `high`, without `high` itself, and their values. |
| [`BTreeMap.remove`](std-collections.md#btreemapremove) | `std/collections` · Takes a key out, and returns its value. |
| [`.byte`](ref-text.md#byte) | The byte at a position, or none after the end. |
| [`.bytes`](ref-text.md#bytes) | All bytes, without copying them. |

## C

| Name | What it is |
| :--- | :--- |
| [`Call`](std-http.md#call) | `std/http` · A call to a server. |
| [`Call.any_status`](std-http.md#callany_status) | `std/http` · Returns every answer, also one such as 404 or 500, or a redirect that isn't followed. |
| [`Call.basic`](std-http.md#callbasic) | `std/http` · Sends a name and a password. |
| [`Call.bearer`](std-http.md#callbearer) | `std/http` · Sends a token, as most services want their keys: `Authorization: Bearer <token>`. |
| [`Call.body`](std-http.md#callbody) | `std/http` · Sends these bytes. |
| [`Call.delete`](std-http.md#calldelete) | `std/http` · Deletes what is at this address. |
| [`Call.form`](std-http.md#callform) | `std/http` · Adds a field of a form, as a browser sends it. |
| [`Call.get`](std-http.md#callget) | `std/http` · Asks for what is at this address. |
| [`Call.head`](std-http.md#callhead) | `std/http` · Asks only for the status and the headers, without the body. |
| [`Call.header`](std-http.md#callheader) | `std/http` · Sets a header. |
| [`Call.json`](std-http.md#calljson) | `std/http` · Sends a value as JSON. |
| [`Call.max_bytes`](std-http.md#callmax_bytes) | `std/http` · How large the body of the answer can be, also after it is unpacked. |
| [`Call.new`](std-http.md#callnew) | `std/http` · A call with any method. |
| [`Call.open`](std-http.md#callopen) | `std/http` · Sends the call, and returns when the answer begins. |
| [`Call.part`](std-http.md#callpart) | `std/http` · Adds one part to the path: `.part("a/b")` adds `/a%2Fb`. |
| [`Call.patch`](std-http.md#callpatch) | `std/http` · Changes a part of what is at this address. |
| [`Call.post`](std-http.md#callpost) | `std/http` · Sends something to this address, such as a form or a question. |
| [`Call.put`](std-http.md#callput) | `std/http` · Puts something at this address, and replaces what is there. |
| [`Call.query`](std-http.md#callquery) | `std/http` · Adds a name and a value after the `?` of the address. |
| [`Call.read_json`](std-http.md#callread_json) | `std/http` · Sends the call, and reads the answer as JSON. |
| [`Call.redirects`](std-http.md#callredirects) | `std/http` · Follows at most so many redirects. |
| [`Call.send`](std-http.md#callsend) | `std/http` · Sends the call, and waits for the whole answer. |
| [`Call.take_body`](std-http.md#calltake_body) | `std/http` · Returns the list with the bytes that `body` took, or an empty one without a body. |
| [`Call.timeout_ms`](std-http.md#calltimeout_ms) | `std/http` · How long all of it can take, with redirects. |
| [`Call.trust`](std-http.md#calltrust) | `std/http` · Trusts these certificates, and not those of the system. |
| [`CallError`](std-http.md#callerror) | `std/http` · Why a call didn't work. |
| [`CallError.is_status`](std-http.md#callerroris_status) | `std/http` · Whether the server has answered with this status, such as 404. |
| [`catch_panic`](std-sync.md#catch_panic) | `std/sync` · Runs a function and returns its result, or `none` if it had a panic, such as for an index that is too large. |
| [`cbrt`](std-math.md#cbrt) | `std/math` · Computes the cube root of `x`. |
| [`.ceil`](ref-floats.md#ceil) | The next whole number above, as a float. |
| [`chacha20_poly1305_open`](std-crypto.md#chacha20_poly1305_open) | `std/crypto` · Verifies and decrypts an RFC 8439 ChaCha20-Poly1305 ciphertext-and-tag buffer. |
| [`chacha20_poly1305_seal`](std-crypto.md#chacha20_poly1305_seal) | `std/crypto` · Encrypts and authenticates `plaintext` with RFC 8439 ChaCha20-Poly1305 AEAD. |
| [`Channel`](std-sync.md#channel-1) | `std/sync` · A queue between tasks with two ends: what one task sends into `sender`, another one takes out of `receiver`, in the same order. |
| [`channel`](std-sync.md#channel) | `std/sync` · Creates a channel with room for `room` values that nobody has taken yet (`room >= 1`). |
| [`Channel.new`](std-sync.md#channelnew) | `std/sync` · Creates a channel with room for `room` values that nobody has taken yet (`room >= 1`). |
| [`char`](ref-bool-and-char.md#char) | One Unicode character, in single quotes: 'a', 'é', '🦀'. |
| [`char.from`](ref-bool-and-char.md#charfrom) | The character with a certain number, or none if there is no such character. |
| [`chdir`](std-os.md#chdir) | `std/os` · Changes the current working directory for the entire process. |
| [`.checked_add`](ref-integers.md#checked_add) | The result, or none if it doesn't fit. |
| [`.checked_mul`](ref-integers.md#checked_add) | The result, or none if it doesn't fit. |
| [`.checked_sub`](ref-integers.md#checked_add) | The result, or none if it doesn't fit. |
| [`chmod`](std-fs.md#chmod) | `std/fs` · Sets Unix permission bits on `path` (up to `0o7777`, such as `0o755`), following symbolic links. |
| [`.clamp`](ref-all-methods.md#clamp) |  |
| [`clamp`](std-math.md#clamp) | `std/math` · Clamps `x` to the range `[lo, hi]`. |
| [`clean`](std-path.md#clean) | `std/path` · Returns the shortest path to the same place: without `.`, without `//` or a `/` at the end, and without `..` where that is possible. |
| [`.clear`](ref-lists.md#clear) | Removes all items. |
| [`close`](ref-closing.md) | `auto fn close`. |
| [`Codable`](std-json.md#codable) | `std/json` · How a type becomes JSON, where the names or some of the fields are different from the struct. |
| [`Codable.fields`](std-json.md#codablefields) | `std/json` · What is different, by the name of the field. |
| [`Connection`](std-http.md#connection) | `std/http` · A connection that has left HTTP, such as for WebSockets. |
| [`Connection.close_now`](std-http.md#connectionclose_now) | `std/http` · Gives back this handle now. |
| [`Connection.new`](std-http.md#connectionnew) | `std/http` · `input` is what somebody has already read from `stream`, but not used. |
| [`Connection.park`](std-http.md#connectionpark) | `std/http` · Does the same as `park_with` without a `state`. |
| [`Connection.park_with`](std-http.md#connectionpark_with) | `std/http` · Lets the connection wait without a task until there is something to read. |
| [`Connection.park_writing_with`](std-http.md#connectionpark_writing_with) | `std/http` · Lets the connection wait without a task until there is room to write. |
| [`Connection.peer_ip`](std-http.md#connectionpeer_ip) | `std/http` · The address of the other side, such as `127.0.0.1`. |
| [`Connection.peer_port`](std-http.md#connectionpeer_port) | `std/http` · The port of the other side. |
| [`Connection.read`](std-http.md#connectionread) | `std/http` · Adds the next bytes to the end of `buf`, at most `max`, and returns how many. |
| [`Connection.share`](std-http.md#connectionshare) | `std/http` · Returns another handle for the same connection that can do the same as this one, also read. |
| [`Connection.shutdown`](std-http.md#connectionshutdown) | `std/http` · Ends the connection at once for all handles and in both directions, such as for somebody who is too slow. |
| [`Connection.shutdown_write`](std-http.md#connectionshutdown_write) | `std/http` · Says that no more will be written. |
| [`Connection.wait`](std-http.md#connectionwait) | `std/http` · Waits up to `timeout_ms` (negative for no limit) until there is something to read, and returns why it ended. |
| [`Connection.write_all`](std-http.md#connectionwrite_all) | `std/http` · Writes all of `data` within `timeout_ms` (negative for no limit). |
| [`Connection.write_parts`](std-http.md#connectionwrite_parts) | `std/http` · Writes `first` and then `rest`. |
| [`Connection.write_some`](std-http.md#connectionwrite_some) | `std/http` · Writes as much of both as there is room for, and never waits. |
| [`Connection.write_str`](std-http.md#connectionwrite_str) | `std/http` · Writes all of `text` within `timeout_ms`. |
| [`Connection.writer`](std-http.md#connectionwriter) | `std/http` · Returns a handle for the same connection that can only write, for all tasks that send something while this one reads. |
| [`ConnectionWriter`](std-http.md#connectionwriter-1) | `std/http` · A handle of a `Connection` that can only write, from `Connection.writer`. |
| [`ConnectionWriter.close_now`](std-http.md#connectionwriterclose_now) | `std/http` · Gives back this handle now. |
| [`ConnectionWriter.park_writing_with`](std-http.md#connectionwriterpark_writing_with) | `std/http` · Lets this handle wait without a task until there is room to write. |
| [`ConnectionWriter.peer_ip`](std-http.md#connectionwriterpeer_ip) | `std/http` · See `Connection.peer_ip`. |
| [`ConnectionWriter.peer_port`](std-http.md#connectionwriterpeer_port) | `std/http` · The port of the other side. |
| [`ConnectionWriter.share`](std-http.md#connectionwritershare) | `std/http` · Returns one more handle that can only write. |
| [`ConnectionWriter.shutdown`](std-http.md#connectionwritershutdown) | `std/http` · Ends the connection at once for all handles, also for the one that reads. |
| [`ConnectionWriter.shutdown_write`](std-http.md#connectionwritershutdown_write) | `std/http` · Says that no more will be written, by none of the handles. |
| [`ConnectionWriter.write_all`](std-http.md#connectionwriterwrite_all) | `std/http` · Writes all of `data` within `timeout_ms` (negative for no limit). |
| [`ConnectionWriter.write_parts`](std-http.md#connectionwriterwrite_parts) | `std/http` · Writes `first` and then `rest`. |
| [`ConnectionWriter.write_some`](std-http.md#connectionwriterwrite_some) | `std/http` · Writes as much of both as there is room for, and never waits. |
| [`ConnectionWriter.write_str`](std-http.md#connectionwriterwrite_str) | `std/http` · Writes all of `text` within `timeout_ms`. |
| [`const`](ref-variables.md#const) | A constant is a value that the compiler works out while it builds the program. |
| [`constant_time_eq`](std-crypto.md#constant_time_eq) | `std/crypto` · Compares two byte slices in constant time with respect to their contents. |
| [`constant_time_eq`](std-hash.md#constant_time_eq) | `std/hash` · Returns whether the bytes are the same. |
| [`.contains`](ref-all-methods.md#contains) |  |
| [`continue`](ref-loops.md#break-and-continue) | break ends the loop. |
| [`Cookie`](std-http.md#cookie) | `std/http` · A cookie for the browser to keep, see `Response.set_cookie`. |
| [`Cookie.new`](std-http.md#cookienew) | `std/http` · Makes a cookie that is safe for a login: `path` is `/`, `http_only` and `secure` are `true`, and `same_site` is `Lax`. |
| [`Cookie.to_text`](std-http.md#cookieto_text) | `std/http` · Returns the value for the header `Set-Cookie`. |
| [`.copy`](ref-all-methods.md#copy) |  |
| [`copy_file`](std-fs.md#copy_file) | `std/fs` · Copies the regular file at `from` to `to`, replacing `to` if it exists. |
| [`cos`](std-math.md#cos) | `std/math` · Computes the cosine of `x` (in radians). |
| [`cos_f32`](std-math.md#cos_f32) | `std/math` · Computes the 32-bit cosine of `x` (in radians). |
| [`cosh`](std-math.md#cosh) | `std/math` · Computes the hyperbolic cosine of `x`. |
| [`.count`](ref-lists.md#count) | How many items f says yes to. |
| [`.count_ones`](ref-integers.md#count_ones) | How many bits of the number are 1. |
| [`cpu_count`](std-os.md#cpu_count) | `std/os` · Returns the number of CPU cores available to this process (at least 1), respecting Linux CPU affinity and cgroup CPU limits (rounded down). |
| [`create`](std-fs.md#create) | `std/fs` · Creates the file at `path` for writing, and keeps it open. |
| [`cwd`](std-os.md#cwd) | `std/os` · Returns the current working directory as an absolute path. |

## D

| Name | What it is |
| :--- | :--- |
| [`Datagram`](std-net.md#datagram) | `std/net` · A received UDP datagram and the address of its sender. |
| [`Date`](std-toml.md#date) | `std/toml` · A day. |
| [`DateTime`](std-toml.md#datetime) | `std/toml` · A date, a time, or both. |
| [`DateTime.date`](std-toml.md#datetimedate) | `std/toml` · The date, or `none` if there is only a time. |
| [`DateTime.offset`](std-toml.md#datetimeoffset) | `std/toml` · Returns how many minutes the time is ahead of UTC, such as 120 for `+02:00`. |
| [`DateTime.parse`](std-toml.md#datetimeparse) | `std/toml` · Reads a date, a time or both, or returns `none` if this isn't one that exists, such as 30 February. |
| [`DateTime.time`](std-toml.md#datetimetime) | `std/toml` · The time, or `none` if there is only a date. |
| [`DateTime.to_text`](std-toml.md#datetimeto_text) | `std/toml` · The value as it is written in TOML. |
| [`Db`](std-sqlite.md#db) | `std/sqlite` · An open SQLite database connection. |
| [`Db.begin`](std-sqlite.md#dbbegin) | `std/sqlite` · Begins a deferred transaction (`BEGIN`). |
| [`Db.begin_write`](std-sqlite.md#dbbegin_write) | `std/sqlite` · Begins an immediate write transaction (`BEGIN IMMEDIATE`). |
| [`Db.changes`](std-sqlite.md#dbchanges) | `std/sqlite` · Returns the number of rows modified by the most recent INSERT, UPDATE, or DELETE. |
| [`Db.close`](std-sqlite.md#dbclose) | `std/sqlite` · Closes the database handle (also runs automatically at end of scope). |
| [`Db.commit`](std-sqlite.md#dbcommit) | `std/sqlite` · Commits the current transaction. |
| [`Db.exec`](std-sqlite.md#dbexec) | `std/sqlite` · Executes one or more SQL statements without returning rows. |
| [`Db.in_transaction`](std-sqlite.md#dbin_transaction) | `std/sqlite` · Returns `true` if this connection is currently inside a transaction. |
| [`Db.last_id`](std-sqlite.md#dblast_id) | `std/sqlite` · Returns the rowid of the most recently inserted row, or `0`. |
| [`Db.open`](std-sqlite.md#dbopen) | `std/sqlite` · Opens or creates a SQLite database at `path` (or `":memory:"`) with WAL mode and a 5s busy timeout. |
| [`Db.open_readonly`](std-sqlite.md#dbopen_readonly) | `std/sqlite` · Opens an existing SQLite database at `path` in read-only mode. |
| [`Db.prepare`](std-sqlite.md#dbprepare) | `std/sqlite` · Prepares a single SQL statement for parameter binding and row iteration. |
| [`Db.rollback`](std-sqlite.md#dbrollback) | `std/sqlite` · Rolls back the current transaction (no-op if no transaction is active). |
| [`Debug`](ref-traits.md#debug) | The trait Debug says how a type is shown. |
| [`Decodable`](std-json.md#decodable) | `std/json` · The other half: a type that is read with its own `decode`, and that is never written. |
| [`decode_base64`](std-encoding.md#decode_base64) | `std/encoding` · Returns the bytes that a text from `encode_base64` stands for. |
| [`decode_base64_url`](std-encoding.md#decode_base64_url) | `std/encoding` · Returns the bytes that a text from `encode_base64_url` stands for. |
| [`decode_hex`](std-encoding.md#decode_hex) | `std/encoding` · Returns the bytes that these hexadecimal digits stand for. |
| [`DEFAULT_LEVEL`](std-compress.md#default_level) | `std/compress` · Default compression level (6), balancing speed and compressed size. |
| [`deflate`](std-compress.md#deflate) | `std/compress` · Compresses `data` into raw deflate format (RFC 1951, no header or checksum, as inside ZIP files) at the default level (`DEFAULT_LEVEL`, 6). |
| [`deflate_level`](std-compress.md#deflate_level) | `std/compress` · Compresses `data` into raw deflate format (RFC 1951, no header or checksum, as inside ZIP files) at `level` (from `1` fastest to `12` smallest). |
| [`Delimiter`](std-csv.md#delimiter) | `std/csv` · What is between two values in a row. |
| [`Deque`](std-collections.md#deque) | `std/collections` · A queue with two ends: values can be added and taken at the front and at the back. |
| [`Deque.back`](std-collections.md#dequeback) | `std/collections` · The last value, without taking it out. |
| [`Deque.back_mut`](std-collections.md#dequeback_mut) | `std/collections` · The same as `back`, to change the value in place. |
| [`Deque.clear`](std-collections.md#dequeclear) | `std/collections` · Removes everything. |
| [`Deque.front`](std-collections.md#dequefront) | `std/collections` · The first value, without taking it out. |
| [`Deque.front_mut`](std-collections.md#dequefront_mut) | `std/collections` · The same as `front`, to change the value in place. |
| [`Deque.get`](std-collections.md#dequeget) | `std/collections` · The value at a position, counted from the front. |
| [`Deque.get_mut`](std-collections.md#dequeget_mut) | `std/collections` · The same as `get`, to change the value in place. |
| [`Deque.is_empty`](std-collections.md#dequeis_empty) | `std/collections` · Whether there is nothing in it. |
| [`Deque.iter`](std-collections.md#dequeiter) | `std/collections` · Goes over the values from front to back: `for x in queue.iter() { ... }`. |
| [`Deque.len`](std-collections.md#dequelen) | `std/collections` · How many values there are. |
| [`Deque.new`](std-collections.md#dequenew) | `std/collections` · Makes an empty queue. |
| [`Deque.pop_back`](std-collections.md#dequepop_back) | `std/collections` · Takes the last value out. |
| [`Deque.pop_front`](std-collections.md#dequepop_front) | `std/collections` · Takes the first value out. |
| [`Deque.push_back`](std-collections.md#dequepush_back) | `std/collections` · Adds a value at the back. |
| [`Deque.push_front`](std-collections.md#dequepush_front) | `std/collections` · Adds a value at the front. |
| [`DequeIter`](std-collections.md#dequeiter-1) | `std/collections` · What `Deque.iter` returns. |
| [`DequeIter.next`](std-collections.md#dequeiternext) | `std/collections` · The next value, or `none` at the end. |
| [`dirname`](std-path.md#dirname) | `std/path` · Returns the path without its last part: `a/b` for `a/b/c.txt`, and `a` for `a/b/`. |
| [`Docs`](std-docs.md#docs) | `std/docs` · The pages of a manual, in the order and the groups of a `SUMMARY.md` |
| [`Docs.find`](std-docs.md#docsfind) | `std/docs` · Returns the page with this address, such as `tour.html`. |
| [`Docs.list`](std-docs.md#docslist) | `std/docs` · All pages, in the order of the summary. |
| [`Docs.read`](std-docs.md#docsread) | `std/docs` · Reads a `SUMMARY.md`. |
| [`Docs.render`](std-docs.md#docsrender) | `std/docs` · Makes the whole page. |
| [`DocsPage`](std-docs.md#docspage) | `std/docs` · One page of the manual. |

## E

| Name | What it is |
| :--- | :--- |
| [`E`](std-math.md#e) | `std/math` · Euler's number (e). |
| [`ed25519_public_key`](std-crypto.md#ed25519_public_key) | `std/crypto` · Derives the 32-byte RFC 8032 Ed25519 public key corresponding to a 32-byte secret `seed`. |
| [`ed25519_sign`](std-crypto.md#ed25519_sign) | `std/crypto` · Signs `msg` with the 32-byte secret `seed` according to RFC 8032 pure Ed25519, returning a 64-byte signature `(R \|\| S)`. |
| [`ed25519_verify`](std-crypto.md#ed25519_verify) | `std/crypto` · Verifies an RFC 8032 pure Ed25519 `signature` over `msg` against `public_key`. |
| [`else`](ref-if.md) | `if`, `else` and `if let`. |
| [`Encodable`](std-json.md#encodable) | `std/json` · One half of `Codable`: a type that is written with its own `encode`, and that is never read. |
| [`encode_base64`](std-encoding.md#encode_base64) | `std/encoding` · Returns the bytes as base64 text, with `=` at the end if it is needed. |
| [`encode_base64_url`](std-encoding.md#encode_base64_url) | `std/encoding` · Returns the bytes as base64 text for addresses and names of files. |
| [`encode_hex`](std-encoding.md#encode_hex) | `std/encoding` · Returns two hexadecimal digits for each byte, with small letters. |
| [`.ends_with`](ref-all-methods.md#ends_with) |  |
| [`Entry`](std-collections.md#entry) | `std/collections` · A key of a `BTreeMap` and its value. |
| [`Entry`](std-toml.md#entry) | `std/toml` · A name and its value in a table. |
| [`enum`](ref-enums.md) | `enum`. |
| [`env`](std-os.md#env) | `std/os` · Returns the value of an environment variable, or `none` if it is not set. |
| [`env_all`](std-os.md#env_all) | `std/os` · Returns all environment variables sorted by name. |
| [`EnvVar`](std-os.md#envvar) | `std/os` · A single environment variable name and value. |
| [`eprint`](std-os.md#eprint) | `std/os` · Writes `text` followed by a newline to standard error. |
| [`equals`](ref-methods.md#equals) | == compares every field. |
| [`errors`](std-os.md#errors) | `std/os` · Returns a writer for standard error that collects what it gets, see `output`. |
| [`escape`](std-regex.md#escape) | `std/regex` · Returns a pattern that finds exactly this text, so characters such as `.` have no meaning in it. |
| [`escape_html`](std-markdown.md#escape_html) | `std/markdown` · Writes text so that HTML shows it as it is. |
| [`Event`](std-http.md#event) | `std/http` · One message of a stream of events, the format `text/event-stream`. |
| [`Event.new`](std-http.md#eventnew) | `std/http` · Makes an event with this text, the name `message` and no id. |
| [`Event.to_text`](std-http.md#eventto_text) | `std/http` · Returns what a server has to send for this event. |
| [`exists`](std-fs.md#exists) | `std/fs` · Returns `true` if `path` exists (following symbolic links). |
| [`exit`](std-os.md#exit) | `std/os` · Flushes output and exits the process with `code` (0..255; out-of-range values exit with 255). |
| [`exp`](std-math.md#exp) | `std/math` · Computes `e^x`. |
| [`exp2`](std-math.md#exp2) | `std/math` · Computes `2^x`. |
| [`exp_f32`](std-math.md#exp_f32) | `std/math` · Computes 32-bit `e^x`. |
| [`.extend`](ref-lists.md#extend) | Adds a copy of each item. |
| [`extension`](std-path.md#extension) | `std/path` · Returns what is after the last dot in the last part: `gz` for `a.tar.gz`. |
| [`extern`](ref-c.md) | `extern "C"`. |

## F

| Name | What it is |
| :--- | :--- |
| [`f"`](ref-formatted-text.md) | `f"..."`. |
| [`f"""`](ref-text.md#over-several-lines) | Put """ before and after a text that has several lines. |
| [`f32`](ref-floats.md#types) | float is another name for f64. |
| [`f64`](ref-floats.md#types) | float is another name for f64. |
| [`fail`](ref-errors.md#fail) | fail value ends the function with an error, as return ends it with a result. |
| [`fails`](ref-errors.md#syntax) |  |
| [`false`](ref-bool-and-char.md#bool) | The two values are true and false. |
| [`Field`](std-json.md#field) | `std/json` · What is different about a field in JSON. |
| [`File`](std-fs.md#file) | `std/fs` · An open file, from `open` (for reading), `create` (for writing) or `open_append` (for both). |
| [`File.close`](std-fs.md#fileclose) | `std/fs` · Closes the file (also runs automatically at end of scope). |
| [`File.read`](std-fs.md#fileread) | `std/fs` · Adds the next bytes of the file to the end of `buf`, at most `max`, and returns how many. |
| [`File.sync`](std-fs.md#filesync) | `std/fs` · Waits until everything that was written to the file is on the disk. |
| [`File.truncate`](std-fs.md#filetruncate) | `std/fs` · Cuts off the end, so that the file has `size` bytes. |
| [`File.write_all`](std-fs.md#filewrite_all) | `std/fs` · Writes all bytes of `data` to the end of the file. |
| [`File.write_str`](std-fs.md#filewrite_str) | `std/fs` · Writes all bytes of `text` to the end of the file. |
| [`FileInfo`](std-fs.md#fileinfo) | `std/fs` · Metadata about a file, directory, or symbolic link. |
| [`FileKind`](std-fs.md#filekind) | `std/fs` · The kind of entry at a filesystem path. |
| [`fill`](std-template.md#fill) | `std/template` · Puts the values into the places of a template. |
| [`.filter`](ref-lists.md#filter) | A list with the items that f says yes to. |
| [`.find`](ref-all-methods.md#find) |  |
| [`.first`](ref-lists.md#first) | A pointer to the first item, or none if the list is empty. |
| [`float`](ref-floats.md#types) | float is another name for f64. |
| [`float`](std-random.md#float) | `std/random` · A number from 0 up to 1. |
| [`.floor`](ref-floats.md#floor) | The next whole number below, as a float. |
| [`flush`](std-os.md#flush) | `std/os` · Flushes buffered standard output immediately. |
| [`fmod`](std-math.md#fmod) | `std/math` · Computes the floating-point remainder of `x / y`. |
| [`fn`](ref-functions.md) | `fn`, parameters, results and `main`. |
| [`for`](ref-loops.md#for) |  |
| [`Form`](std-http.md#form) | `std/http` · The values and files of a form, in the order they were sent. |
| [`Form.all`](std-http.md#formall) | `std/http` · Returns every part with this name. |
| [`Form.get`](std-http.md#formget) | `std/http` · Returns the first part with this name. |
| [`FormLimits`](std-http.md#formlimits) | `std/http` · How large a form can be. |
| [`FormLimits.standard`](std-http.md#formlimitsstandard) | `std/http` · 1000 parts with 8 KiB of headers each, and 1 MiB for one part and for all of them. |
| [`fract`](std-math.md#fract) | `std/math` · Returns the fractional part of `x` (`x - trunc(x)`). |
| [`from`](ref-from.md) | `from`. |
| [`fts5_quote`](std-sqlite.md#fts5_quote) | `std/sqlite` · Quotes user-typed search words safely for an SQLite FTS5 `MATCH` parameter. |

## G

| Name | What it is |
| :--- | :--- |
| [`.get`](ref-all-methods.md#get) |  |
| [`get`](std-http.md#get) | `std/http` · Loads an address, such as `http.get("https://example.com")`. |
| [`.get_or_insert`](ref-maps.md#get_or_insert) | A &mut to the value of this key. |
| [`gunzip`](std-compress.md#gunzip) | `std/compress` · Decompresses gzip data (RFC 1952), returning at most `max_bytes` bytes. |
| [`gzip`](std-compress.md#gzip) | `std/compress` · Compresses `data` into gzip format (RFC 1952) at the default level (`DEFAULT_LEVEL`, 6). |
| [`gzip_level`](std-compress.md#gzip_level) | `std/compress` · Compresses `data` into gzip format (RFC 1952) at `level` (from `1` fastest to `12` smallest). |

## H

| Name | What it is |
| :--- | :--- |
| [`Handle`](std-collections.md#handle) | `std/collections` · Points to a value in a `Pool`. |
| [`harmless`](std-docs.md#harmless) | `std/docs` · A text of a stranger that is safe to print. |
| [`Header`](std-http.md#header) | `std/http` · One header of a request or a response. |
| [`Headers`](std-http.md#headers) | `std/http` · The headers of a request or a response. |
| [`Headers.add`](std-http.md#headersadd) | `std/http` · Adds a header, also if there is one with this name already. |
| [`Headers.all`](std-http.md#headersall) | `std/http` · Returns every value with this name. |
| [`Headers.get`](std-http.md#headersget) | `std/http` · Returns the first value with this name. |
| [`Headers.list`](std-http.md#headerslist) | `std/http` · All headers, in order. |
| [`Headers.new`](std-http.md#headersnew) | `std/http` · Makes a list without headers. |
| [`Headers.remove`](std-http.md#headersremove) | `std/http` · Removes every header with this name. |
| [`Headers.set`](std-http.md#headersset) | `std/http` · Adds a header, and removes all others with this name. |
| [`Heading`](std-markdown.md#heading) | `std/markdown` · A heading on the page. |
| [`hkdf_sha256`](std-crypto.md#hkdf_sha256) | `std/crypto` · Runs RFC 5869 HKDF-SHA256 (extract followed by expand) to derive `len` bytes of key material. |
| [`hkdf_sha256_expand`](std-crypto.md#hkdf_sha256_expand) | `std/crypto` · Performs the RFC 5869 HKDF-Expand step using HMAC-SHA256 to derive `len` bytes of keying material from `prk` and context `info`. |
| [`hkdf_sha256_extract`](std-crypto.md#hkdf_sha256_extract) | `std/crypto` · Performs the RFC 5869 HKDF-Extract step using HMAC-SHA256, returning a 32-byte pseudorandom key. |
| [`hmac_sha256`](std-crypto.md#hmac_sha256) | `std/crypto` · Computes the RFC 2104 / RFC 4231 HMAC-SHA256 authentication tag for `data` under `key`. |
| [`hmac_sha256`](std-hash.md#hmac_sha256) | `std/hash` · Returns the HMAC-SHA256 of the data: a signature that only somebody with the key can make or check. |
| [`hmac_sha256_verify`](std-crypto.md#hmac_sha256_verify) | `std/crypto` · Verifies an HMAC-SHA256 `tag` against `key` and `data` in constant time. |
| [`hmac_sha512`](std-crypto.md#hmac_sha512) | `std/crypto` · Computes the RFC 2104 / RFC 4231 HMAC-SHA512 authentication tag for `data` under `key`. |
| [`hmac_sha512_verify`](std-crypto.md#hmac_sha512_verify) | `std/crypto` · Verifies an HMAC-SHA512 `tag` against `key` and `data` in constant time. |
| [`hostname`](std-os.md#hostname) | `std/os` · Returns the host name of this machine. |
| [`http_date`](std-clock.md#http_date) | `std/clock` · Formats `unix_ms` as an HTTP GMT date header (`Thu, 01 Jan 1970 00:00:00 GMT`). |
| [`hypot`](std-math.md#hypot) | `std/math` · Computes `sqrt(x*x + y*y)` without undue overflow or underflow. |
| [`hypot_f32`](std-math.md#hypot_f32) | `std/math` · Computes 32-bit `sqrt(x*x + y*y)`. |

## I

| Name | What it is |
| :--- | :--- |
| [`i128`](ref-integers.md#types) |  |
| [`i16`](ref-integers.md#types) |  |
| [`i32`](ref-integers.md#types) |  |
| [`i64`](ref-integers.md#types) |  |
| [`i8`](ref-integers.md#types) |  |
| [`if`](ref-if.md) | `if`, `else` and `if let`. |
| [`impl`](ref-traits.md) | the same functions for different types. |
| [`import`](ref-modules.md#imports) | Imports stand at the top of a file and count for that file only. |
| [`in`](ref-loops.md#for) |  |
| [`Incoming`](std-http.md#incoming) | `std/http` · An answer that is still coming, from `Call.open` |
| [`Incoming.next_event`](std-http.md#incomingnext_event) | `std/http` · Returns the next event of a stream with the type `text/event-stream`, or `none` at the end of the answer. |
| [`Incoming.next_line`](std-http.md#incomingnext_line) | `std/http` · Returns the next line without its end, or `none` at the end of the answer. |
| [`Incoming.read`](std-http.md#incomingread) | `std/http` · Adds the next bytes of the answer to the end of `into`, at most `most`, and returns how many. |
| [`.index_of`](ref-all-methods.md#index_of) |  |
| [`inflate`](std-compress.md#inflate) | `std/compress` · Decompresses raw deflate data (RFC 1951, no header or checksum), returning at most `max_bytes` bytes. |
| [`.insert`](ref-lists.md#insert) | Puts an item at a position and moves the ones after it up. |
| [`int`](ref-integers.md#types) |  |
| [`int`](std-random.md#int) | `std/random` · A whole number from `low` to `high`. |
| [`is_absolute`](std-path.md#is_absolute) | `std/path` · Whether the path starts with `/`. |
| [`.is_digit`](ref-bool-and-char.md#is_digit) | Whether it is one of 0 to 9. |
| [`is_dir`](std-fs.md#is_dir) | `std/fs` · Returns `true` if `path` exists and is a directory. |
| [`.is_empty`](ref-all-methods.md#is_empty) |  |
| [`is_file`](std-fs.md#is_file) | `std/fs` · Returns `true` if `path` exists and is a regular file. |
| [`.is_finite`](ref-floats.md#is_finite) | Whether it is a normal number, so neither infinity nor nan. |
| [`.is_inf`](ref-floats.md#is_inf) | Whether it is infinity, with either sign. |
| [`.is_letter`](ref-bool-and-char.md#is_letter) | Whether it is a letter: of any language for a char, and only a to z and A to Z for a u8. |
| [`.is_nan`](ref-floats.md#is_nan) | Whether it is nan. |
| [`.is_none`](ref-optionals.md#is_none) | Whether it is none. |
| [`.is_some`](ref-optionals.md#is_some) | Whether there is a value. |
| [`is_sorted`](std-collections.md#is_sorted) | `std/collections` · True if no value is smaller than the one before it. |
| [`.is_space`](ref-bool-and-char.md#is_space) | Whether it is white space, such as a space, a tab or a new line. |
| [`isize`](ref-integers.md#types) |  |
| [`iso_text`](std-clock.md#iso_text) | `std/clock` · Formats `unix_ms` as an RFC 3339 UTC timestamp (`YYYY-MM-DDTHH:MM:SS.sssZ`). |
| [`Items`](std-json.md#items) | `std/json` · The items of a list in JSON, for a `decode` that puts them into its type one after the other. |
| [`Items.next`](std-json.md#itemsnext) | `std/json` · The next item, or `none` at the end. |

## J

| Name | What it is |
| :--- | :--- |
| [`.join`](ref-lists.md#join) | All items in one text, with separator between them. |
| [`join`](std-path.md#join) | `std/path` · Puts `path` after `folder`, with one `/` between them. |
| [`join_inside`](std-path.md#join_inside) | `std/path` · Puts `path` after `folder`, or returns `none` if that could be a place outside `folder`. |
| [`Json`](std-json.md#json) | `std/json` · A JSON value. |
| [`Json.add`](std-json.md#jsonadd) | `std/json` · Puts a name and its value at the end of an object, without a look at the names that are there. |
| [`Json.as_array`](std-json.md#jsonas_array) | `std/json` · The items of an `Array`, or `none`. |
| [`Json.as_bool`](std-json.md#jsonas_bool) | `std/json` · The value of a `Bool`, or `none`. |
| [`Json.as_int`](std-json.md#jsonas_int) | `std/json` · Returns an `Int`, or a `Num` that is whole and small enough to be exact, up to 9007199254740991. |
| [`Json.as_num`](std-json.md#jsonas_num) | `std/json` · Returns any number as a float. |
| [`Json.as_object`](std-json.md#jsonas_object) | `std/json` · The members of an `Object`, or `none`. |
| [`Json.as_str`](std-json.md#jsonas_str) | `std/json` · The text of a `Str`, or `none`. |
| [`Json.at`](std-json.md#jsonat) | `std/json` · Returns a value of an array, or `none` if this isn't an array or it is shorter. |
| [`Json.at_mut`](std-json.md#jsonat_mut) | `std/json` · Returns a value of an array to change it, or `none` if this isn't an array or it is shorter. |
| [`Json.from_digits`](std-json.md#jsonfrom_digits) | `std/json` · Reads a whole number of any size, as it can be in JSON. |
| [`Json.get`](std-json.md#jsonget) | `std/json` · Returns the value with this name, or `none` if this isn't an object or it has no such name. |
| [`Json.get_mut`](std-json.md#jsonget_mut) | `std/json` · Returns the value with this name to change it, or `none` if this isn't an object or it has no such name. |
| [`Json.is_null`](std-json.md#jsonis_null) | `std/json` · Whether this is `null`. |
| [`Json.items`](std-json.md#jsonitems) | `std/json` · The values of an array. |
| [`Json.kind`](std-json.md#jsonkind) | `std/json` · Says what this is, and gives what is in it, without a copy. |
| [`Json.len`](std-json.md#jsonlen) | `std/json` · How many values are in an array or an object. |
| [`Json.members`](std-json.md#jsonmembers) | `std/json` · The names and values of an object. |
| [`Json.push`](std-json.md#jsonpush) | `std/json` · Puts a value at the end of an array: `data.push(5)`. |
| [`Json.remove`](std-json.md#jsonremove) | `std/json` · Takes a name out of an object and returns its value, or `none` if this isn't an object or it has no such name. |
| [`Json.set`](std-json.md#jsonset) | `std/json` · Gives a name of an object this value: `data.set("port", 8080)`. |
| [`Json.to_pretty`](std-json.md#jsonto_pretty) | `std/json` · Writes the value over several lines, with two spaces for each level. |
| [`Json.to_text`](std-json.md#jsonto_text) | `std/json` · Writes the value on one line, without spaces. |

## K

| Name | What it is |
| :--- | :--- |
| [`KeyValue`](std-json.md#keyvalue) | `std/json` · One of the `Members` of an object. |
| [`Kind`](std-json.md#kind) | `std/json` · What a `Json` is, and what is in it. |

## L

| Name | What it is |
| :--- | :--- |
| [`.last`](ref-lists.md#last) | A pointer to the last item, or none if the list is empty. |
| [`.leading_zeros`](ref-integers.md#leading_zeros) | How many zeros the number begins with in binary, from its highest bit. |
| [`.len`](ref-all-methods.md#len) |  |
| [`lerp`](std-math.md#lerp) | `std/math` · Linearly interpolates between `a` and `b` by factor `t`. |
| [`let`](ref-variables.md#let) | let name = value makes a variable. |
| [`Limits`](std-http.md#limits) | `std/http` · How large a request can be. |
| [`Limits.standard`](std-http.md#limitsstandard) | `std/http` · 8 KiB for the first line, 100 headers with 32 KiB, and a body of 1 MiB. |
| [`.lines`](ref-all-methods.md#lines) |  |
| [`list_dir`](std-fs.md#list_dir) | `std/fs` · Returns the sorted entry names in the directory at `path` (excluding `.` and `..`). |
| [`ListOf`](std-json.md#listof) | `std/json` · What `encode` gives for a type that is a list in JSON: everything that a loop over `values` gives. |
| [`ln`](std-math.md#ln) | `std/math` · Computes the natural logarithm of `x`. |
| [`LN_10`](std-math.md#ln_10) | `std/math` · Natural logarithm of 10. |
| [`LN_2`](std-math.md#ln_2) | `std/math` · Natural logarithm of 2. |
| [`ln_f32`](std-math.md#ln_f32) | `std/math` · Computes 32-bit natural logarithm of `x`. |
| [`log10`](std-math.md#log10) | `std/math` · Computes the base-10 logarithm of `x`. |
| [`log2`](std-math.md#log2) | `std/math` · Computes the base-2 logarithm of `x`. |

## M

| Name | What it is |
| :--- | :--- |
| [`main`](ref-functions.md#main) | The program starts in fn main(). |
| [`make_temp_dir`](std-fs.md#make_temp_dir) | `std/fs` · Creates a new temporary directory and returns its path. |
| [`.map`](ref-lists.md#map) | A list with what f gives for each item. |
| [`Match`](std-http.md#match) | `std/http` · What a router found for a request. |
| [`Match`](std-regex.md#match) | `std/regex` · A place in a text where a pattern matches. |
| [`Match.group`](std-regex.md#matchgroup) | `std/regex` · Returns what a group matched. |
| [`Match.named`](std-regex.md#matchnamed) | `std/regex` · Returns what the group with this name matched, or `none` as `group` does. |
| [`Match.text`](std-regex.md#matchtext) | `std/regex` · The text that matched. |
| [`Matches`](std-regex.md#matches) | `std/regex` · What `Regex.matches` returns. |
| [`Matches.next`](std-regex.md#matchesnext) | `std/regex` · The next match, or `none` at the end. |
| [`.max`](ref-all-methods.md#max) |  |
| [`MAX_LEVEL`](std-compress.md#max_level) | `std/compress` · Smallest output compression level (12). |
| [`Member`](std-json.md#member) | `std/json` · A name and its value in an object. |
| [`Member.new`](std-json.md#membernew) | `std/json` · Makes a member from a name and a value. |
| [`Members`](std-json.md#members) | `std/json` · The members of an object in JSON, for a `decode` that puts them into its type one after the other. |
| [`Members.next`](std-json.md#membersnext) | `std/json` · The next member, or `none` at the end. |
| [`Members.refuse_twice`](std-json.md#membersrefuse_twice) | `std/json` · Refuses the text, because the last name was there before. |
| [`metadata`](std-fs.md#metadata) | `std/fs` · Returns metadata for `path`, following symbolic links. |
| [`Method`](std-http.md#method) | `std/http` · What a request asks for. |
| [`Method.parse`](std-http.md#methodparse) | `std/http` · Reads a method as it is in a request, in capital letters. |
| [`Method.to_text`](std-http.md#methodto_text) | `std/http` · The name in capital letters, such as `GET`. |
| [`mime_type`](std-http.md#mime_type) | `std/http` · Returns what kind of file this is, for the `Content-Type` header. |
| [`.min`](ref-all-methods.md#min) |  |
| [`MIN_LEVEL`](std-compress.md#min_level) | `std/compress` · Fastest compression level (1). |
| [`mkdir`](std-fs.md#mkdir) | `std/fs` · Creates a single new directory at `path`. |
| [`mkdir_all`](std-fs.md#mkdir_all) | `std/fs` · Creates the directory at `path` and any missing parent directories. |
| [`monotonic_ns`](std-clock.md#monotonic_ns) | `std/clock` · Returns a monotonic timestamp in nanoseconds for measuring elapsed time. |
| [`mut`](ref-variables.md#let-mut) | let mut makes a variable that can change. |
| [`Mutex`](std-sync.md#mutex-1) | `std/sync` · A task-aware mutex protecting an owned value of type `T`. |
| [`mutex`](std-sync.md#mutex) | `std/sync` · Creates a new mutex guarding `val` (inferring `T` from `val`). |
| [`Mutex.close`](std-sync.md#mutexclose) | `std/sync` · Releases this handle (also runs automatically at end of scope). |
| [`Mutex.new`](std-sync.md#mutexnew) | `std/sync` · Creates a new mutex guarding `val`. |
| [`Mutex.set`](std-sync.md#mutexset) | `std/sync` · Replaces the guarded value with `val` and drops the previous value after unlocking. |
| [`Mutex.share`](std-sync.md#mutexshare) | `std/sync` · Creates another handle referring to the same underlying mutex. |
| [`Mutex.swap`](std-sync.md#mutexswap) | `std/sync` · Replaces the guarded value with `val` and returns the previous value. |
| [`Mutex.update`](std-sync.md#mutexupdate) | `std/sync` · Locks the mutex, runs `f` with mutable access to the guarded value, and unlocks: `users.update(\|all\| all.push(user))`. |
| [`Mutex.update_with`](std-sync.md#mutexupdate_with) | `std/sync` · Locks the mutex, runs `f` with mutable access to the guarded value and `arg`, and unlocks. |
| [`Mutex.with_lock`](std-sync.md#mutexwith_lock) | `std/sync` · Locks the mutex, runs `f` with mutable access to the guarded value, unlocks, and returns its result: `users.with_lock(\|all\| all.len())`. |
| [`Mutex.with_lock_with`](std-sync.md#mutexwith_lock_with) | `std/sync` · Locks the mutex, runs `f` with mutable access to the guarded value and `arg`, unlocks, and returns its result. |

## N

| Name | What it is |
| :--- | :--- |
| [`next`](ref-iterators.md) | types that work in a loop. |
| [`.next_key`](ref-maps.md#next_key) | The keys one by one, for an iterator over a map of your own. |
| [`none`](ref-optionals.md) | `T?` and `none`. |
| [`Nothing`](std-collections.md#nothing) | `std/collections` · A value that has nothing in it. |
| [`NotReceived`](std-sync.md#notreceived) | `std/sync` · Why `try_recv` or `recv_timeout` got no value. |
| [`NotSent`](std-sync.md#notsent) | `std/sync` · Why `try_send` or `send_timeout` could not send a value. |
| [`NotSent.value`](std-sync.md#notsentvalue) | `std/sync` · The value that was not sent. |
| [`now_ms`](std-clock.md#now_ms) | `std/clock` · Returns the current wall-clock time as milliseconds since the Unix epoch (1970-01-01T00:00:00Z). |

## O

| Name | What it is |
| :--- | :--- |
| [`ObjectOf`](std-json.md#objectof) | `std/json` · The same for a type that is an object in JSON. |
| [`open`](std-fs.md#open) | `std/fs` · Opens the file at `path` to read it in pieces. |
| [`open_append`](std-fs.md#open_append) | `std/fs` · Opens the file at `path` for reading and for adding to its end, and creates it if it does not exist. |
| [`Output`](std-exec.md#output) | `std/exec` · The captured result of running a child process. |
| [`output`](std-os.md#output) | `std/os` · Returns a writer for standard output that collects what it gets, which is much faster than many calls of `print`. |

## P

| Name | What it is |
| :--- | :--- |
| [`Package`](std-docs.md#package) | `std/docs` · A library as `kraken docs --json` describes it, and the pages about it. |
| [`Package.module`](std-docs.md#packagemodule) | `std/docs` · The page of one module, with everything in it. |
| [`Package.names`](std-docs.md#packagenames) | `std/docs` · The names of everything that it offers, with spaces between them, for a search. |
| [`Package.overview`](std-docs.md#packageoverview) | `std/docs` · The first page: what the library is, how to add it, what it can reach, and its README. |
| [`Package.read`](std-docs.md#packageread) | `std/docs` · Reads the JSON. |
| [`Package.sidebar`](std-docs.md#packagesidebar) | `std/docs` · The links to its pages, as HTML. |
| [`Package.summary`](std-docs.md#packagesummary) | `std/docs` · The description, or what stands first in the README if there is none. |
| [`package_pages`](std-docs.md#package_pages) | `std/docs` · Makes all pages about a library from the JSON of `kraken docs --json`. |
| [`PackageLinks`](std-docs.md#packagelinks) | `std/docs` · Where the links on the pages of a library lead. |
| [`PackagePage`](std-docs.md#packagepage) | `std/docs` · A page about a library in parts, for a template. |
| [`Page`](std-markdown.md#page) | `std/markdown` · A page made from Markdown. |
| [`PagePlace`](std-docs.md#pageplace) | `std/docs` · A heading on a page about a library. |
| [`Param`](std-http.md#param) | `std/http` · A name with a value, from an address, the path of a route or a cookie. |
| [`Params`](std-http.md#params) | `std/http` · Values with names, from a query, a form or a path. |
| [`Params.all`](std-http.md#paramsall) | `std/http` · Returns every value with this name, such as `1` and `2` for `a` in `a=1&a=2`. |
| [`Params.get`](std-http.md#paramsget) | `std/http` · Returns the first value with this name. |
| [`parse`](std-csv.md#parse) | `std/csv` · Reads the rows of a CSV file with commas between the values. |
| [`parse`](std-json.md#parse) | `std/json` · Reads JSON into the type that the result goes to, such as a struct, a list or a `Json`. |
| [`parse`](std-toml.md#parse) | `std/toml` · Reads a TOML file. |
| [`parse`](std-uuid.md#parse) | `std/uuid` · Reads the usual form: 32 hexadecimal digits, with a hyphen after 8, 12, 16 and 20 of them. |
| [`.parse_float`](ref-text.md#parse_float) | The number in the text, or none. |
| [`parse_form`](std-http.md#parse_form) | `std/http` · Reads a form that was sent as `multipart/form-data`, which is the way to send files. |
| [`parse_http_date`](std-clock.md#parse_http_date) | `std/clock` · Reads the date of an HTTP header such as `If-Modified-Since` and returns its milliseconds since 1970, or `none` if there is no such date. |
| [`.parse_int`](ref-text.md#parse_int) | The whole number in the text, or none. |
| [`parse_iso`](std-clock.md#parse_iso) | `std/clock` · Reads a date like the ones from `iso_text` and returns its milliseconds since 1970, or `none` if there is no such date, such as 30 February. |
| [`parse_query`](std-http.md#parse_query) | `std/http` · Reads the part of an address after the `?`, or a form that a browser sent as `application/x-www-form-urlencoded`. |
| [`parse_with`](std-csv.md#parse_with) | `std/csv` · Does the same as `parse` for a file with something else between the values. |
| [`ParseError`](std-csv.md#parseerror) | `std/csv` · What is wrong with a text that isn't CSV, and where. |
| [`ParseError`](std-json.md#parseerror) | `std/json` · What is wrong with a text, and where. |
| [`ParseError`](std-regex.md#parseerror) | `std/regex` · What is wrong with a pattern, and where. |
| [`ParseError`](std-toml.md#parseerror) | `std/toml` · What is wrong with a text that isn't TOML, and where. |
| [`ParseError.to_text`](std-csv.md#parseerrorto_text) | `std/csv` · The error as one line of text, with its place. |
| [`ParseError.to_text`](std-json.md#parseerrorto_text) | `std/json` · The error as one line of text, with its place. |
| [`ParseError.to_text`](std-regex.md#parseerrorto_text) | `std/regex` · The error as one line of text, with its place. |
| [`ParseError.to_text`](std-toml.md#parseerrorto_text) | `std/toml` · The error as one line of text, with its place. |
| [`Part`](std-http.md#part) | `std/http` · One value or file in a form that was sent as `multipart/form-data`. |
| [`Part.text`](std-http.md#parttext) | `std/http` · Returns the content as text, or `none` if it isn't valid UTF-8. |
| [`Parts`](std-regex.md#parts) | `std/regex` · What `Regex.parts` returns. |
| [`Parts.next`](std-regex.md#partsnext) | `std/regex` · The next part, or `none` at the end. |
| [`pbkdf2_hmac_sha256`](std-crypto.md#pbkdf2_hmac_sha256) | `std/crypto` · Derives `out_len` bytes using RFC 2898 / RFC 8018 PBKDF2-HMAC-SHA256. |
| [`percent_decode`](std-http.md#percent_decode) | `std/http` · Replaces each `%` and the two digits after it by the byte that they stand for: `a%20b` becomes `a b`. |
| [`percent_encode`](std-http.md#percent_encode) | `std/http` · Makes a text safe for one part of a path, or for a name or value after the `?`: `a b/c` becomes `a%20b%2Fc`. |
| [`PI`](std-math.md#pi) | `std/math` · Archimedes' constant (pi). |
| [`pick`](std-random.md#pick) | `std/random` · One of the items, or `none` if there are none. |
| [`pid`](std-os.md#pid) | `std/os` · Returns the operating system process ID of this program. |
| [`Pool`](std-collections.md#pool) | `std/collections` · Keeps values in one list and gives out a `Handle` for each. |
| [`Pool.clear`](std-collections.md#poolclear) | `std/collections` · Removes every value. |
| [`Pool.contains`](std-collections.md#poolcontains) | `std/collections` · Whether the value of this handle is still there. |
| [`Pool.get`](std-collections.md#poolget) | `std/collections` · The value of a handle, or `none` if it was removed. |
| [`Pool.get_mut`](std-collections.md#poolget_mut) | `std/collections` · The same as `get`, to change the value in place. |
| [`Pool.insert`](std-collections.md#poolinsert) | `std/collections` · Puts a value in the pool and returns the handle for it. |
| [`Pool.is_empty`](std-collections.md#poolis_empty) | `std/collections` · Whether there is nothing in it. |
| [`Pool.iter`](std-collections.md#pooliter) | `std/collections` · Goes over the values and their handles, in no special order: `for e in pool.iter() { print(e.value) }`. |
| [`Pool.len`](std-collections.md#poollen) | `std/collections` · How many values there are. |
| [`Pool.new`](std-collections.md#poolnew) | `std/collections` · Makes an empty pool. |
| [`Pool.remove`](std-collections.md#poolremove) | `std/collections` · Takes a value out. |
| [`PoolEntry`](std-collections.md#poolentry) | `std/collections` · A value in a `Pool` and its handle. |
| [`PoolIter`](std-collections.md#pooliter-1) | `std/collections` · What `Pool.iter` returns. |
| [`PoolIter.next`](std-collections.md#pooliternext) | `std/collections` · The next value with its handle, or `none` at the end. |
| [`.pop`](ref-lists.md#pop) | Takes out the last item. |
| [`pow`](std-math.md#pow) | `std/math` · Computes `base^exp`. |
| [`pow_f32`](std-math.md#pow_f32) | `std/math` · Computes 32-bit `base^exp`. |
| [`pretty`](std-json.md#pretty) | `std/json` · Writes the same as `stringify`, but over several lines, with two spaces for each level. |
| [`print`](ref-built-in-functions.md#print) | Writes all values on one line, with a space between them. |
| [`pub`](ref-modules.md#pub) | Everything is private to its module, unless it has a pub. |
| [`.push`](ref-all-methods.md#push) |  |
| [`.push_str`](ref-text.md#push_str) | Adds text at the end. |

## R

| Name | What it is |
| :--- | :--- |
| [`Random`](std-random.md#random) | `std/random` · Makes random numbers. |
| [`Random.bool`](std-random.md#randombool) | `std/random` · `true` or `false`, each in half of the cases. |
| [`Random.float`](std-random.md#randomfloat) | `std/random` · A number from 0 up to 1. |
| [`Random.int`](std-random.md#randomint) | `std/random` · A whole number from `low` to `high`. |
| [`Random.new`](std-random.md#randomnew) | `std/random` · Starts somewhere else in each run, as the functions of the module do. |
| [`Random.pick`](std-random.md#randompick) | `std/random` · One of the items, or `none` if there are none. |
| [`Random.shuffle`](std-random.md#randomshuffle) | `std/random` · Puts the items of a list in a random order. |
| [`Random.shuffled`](std-random.md#randomshuffled) | `std/random` · Gives a list back in a random order: `let cards = dice.shuffled([1, 2, 3])`. |
| [`Random.with_seed`](std-random.md#randomwith_seed) | `std/random` · Two with the same seed give the same numbers, on every computer. |
| [`random_bytes`](std-os.md#random_bytes) | `std/os` · Returns `len` cryptographically secure random bytes from the operating system. |
| [`read`](std-c.md#read) | `std/c` · Copies the value that `p` points to, such as a struct of C or a number. |
| [`read_bytes`](std-c.md#read_bytes) | `std/c` · Copies `len` bytes that start at `p`. |
| [`read_bytes`](std-fs.md#read_bytes) | `std/fs` · Reads an entire file as raw bytes, with the same limits as `read_file`. |
| [`read_file`](ref-built-in-functions.md#read_file) | The text in a file. |
| [`read_file`](std-fs.md#read_file) | `std/fs` · Reads an entire UTF-8 text file. |
| [`read_line`](std-os.md#read_line) | `std/os` · Reads one line from standard input (without its trailing newline), up to 16 MiB. |
| [`read_line_max`](std-os.md#read_line_max) | `std/os` · Reads one line from standard input (without its trailing newline), up to `max` bytes. |
| [`read_link`](std-fs.md#read_link) | `std/fs` · Returns the target path stored in the symbolic link at `path`. |
| [`read_stdin`](std-os.md#read_stdin) | `std/os` · Reads all remaining standard input as UTF-8 text, up to 16 MiB. |
| [`read_stdin_bytes`](std-os.md#read_stdin_bytes) | `std/os` · Reads all remaining standard input as raw bytes, up to 16 MiB. |
| [`read_stdin_bytes_max`](std-os.md#read_stdin_bytes_max) | `std/os` · Reads all remaining standard input as raw bytes, up to `max` bytes. |
| [`read_stdin_max`](std-os.md#read_stdin_max) | `std/os` · Reads all remaining standard input as UTF-8 text, up to `max` bytes. |
| [`read_text`](std-c.md#read_text) | `std/c` · Copies a text that C made. |
| [`.read_u16_be`](ref-bytes.md#read_u32_le) | Reads the number that starts at this position. |
| [`read_u16_be`](ref-bytes.md#read_u32_le) | Reads the number that starts at this position. |
| [`.read_u16_le`](ref-bytes.md#read_u32_le) | Reads the number that starts at this position. |
| [`read_u16_le`](ref-bytes.md#read_u32_le) | Reads the number that starts at this position. |
| [`.read_u32_be`](ref-bytes.md#read_u32_le) | Reads the number that starts at this position. |
| [`read_u32_be`](ref-bytes.md#read_u32_le) | Reads the number that starts at this position. |
| [`.read_u32_le`](ref-bytes.md#read_u32_le) | Reads the number that starts at this position. |
| [`.read_u64_be`](ref-bytes.md#read_u32_le) | Reads the number that starts at this position. |
| [`read_u64_be`](ref-bytes.md#read_u32_le) | Reads the number that starts at this position. |
| [`.read_u64_le`](ref-bytes.md#read_u32_le) | Reads the number that starts at this position. |
| [`read_u64_le`](ref-bytes.md#read_u32_le) | Reads the number that starts at this position. |
| [`real_path`](std-fs.md#real_path) | `std/fs` · Returns the canonical absolute path of `path`, resolving symbolic links. |
| [`Receiver`](std-sync.md#receiver) | `std/sync` · The end of a channel that values come out of. |
| [`Receiver.close`](std-sync.md#receiverclose) | `std/sync` · Closes this receiver. |
| [`Receiver.has_ended`](std-sync.md#receiverhas_ended) | `std/sync` · Whether all senders are gone and nothing is left. |
| [`Receiver.recv`](std-sync.md#receiverrecv) | `std/sync` · Takes the next value, waiting if there is none. |
| [`Receiver.recv_timeout`](std-sync.md#receiverrecv_timeout) | `std/sync` · Takes the next value, waiting up to `timeout_ms` (negative for no limit). |
| [`Receiver.share`](std-sync.md#receivershare) | `std/sync` · Returns another receiver for the same channel, for another task. |
| [`Receiver.try_recv`](std-sync.md#receivertry_recv) | `std/sync` · Takes the next value if there is one now. |
| [`Regex`](std-regex.md#regex) | `std/regex` · A pattern to find something in a text, such as `\d+` for a number. |
| [`Regex.find`](std-regex.md#regexfind) | `std/regex` · Finds the first match. |
| [`Regex.find_all`](std-regex.md#regexfind_all) | `std/regex` · A list with what `matches` gives. |
| [`Regex.is_match`](std-regex.md#regexis_match) | `std/regex` · Whether the pattern is anywhere in the text. |
| [`Regex.matches`](std-regex.md#regexmatches) | `std/regex` · Goes over all matches, without a list of them. |
| [`Regex.new`](std-regex.md#regexnew) | `std/regex` · Reads a pattern. |
| [`Regex.parts`](std-regex.md#regexparts) | `std/regex` · Goes over the parts between the matches, without a list of them. |
| [`Regex.replace_all`](std-regex.md#regexreplace_all) | `std/regex` · Puts a text in the place of each match. |
| [`Regex.replace_with`](std-regex.md#regexreplace_with) | `std/regex` · Puts what the function returns in the place of each match. |
| [`Regex.split`](std-regex.md#regexsplit) | `std/regex` · A list with what `parts` gives. |
| [`.remove`](ref-all-methods.md#remove) |  |
| [`remove`](std-fs.md#remove) | `std/fs` · Deletes the file or empty directory at `path`. |
| [`remove_all`](std-fs.md#remove_all) | `std/fs` · Deletes a file, symbolic link, or directory and all of its contents. |
| [`.remove_range`](ref-lists.md#remove_range) | Removes the items from start to just before end, and moves the ones after them down. |
| [`rename`](std-fs.md#rename) | `std/fs` · Moves or renames `from` to `to`. |
| [`render`](std-markdown.md#render) | `std/markdown` · Makes HTML from Markdown, as CommonMark describes it: headings, paragraphs, bold and italic text, code, links, images, lists, quotes and lines. |
| [`.replace`](ref-text.md#replace) | New text with every from replaced by to. |
| [`replace`](ref-built-in-functions.md#replace) | Puts a new value in a place and gives back the old one. |
| [`Request`](std-http.md#request) | `std/http` · A request that has arrived completely and follows the rules of HTTP/1.1. |
| [`Request.cookie`](std-http.md#requestcookie) | `std/http` · Returns the value of the first cookie with this name. |
| [`Request.cookies`](std-http.md#requestcookies) | `std/http` · Returns all cookies in the order they were sent. |
| [`Request.form`](std-http.md#requestform) | `std/http` · Reads a form with files in it, which a browser sends as `multipart/form-data`. |
| [`Request.json`](std-http.md#requestjson) | `std/http` · Reads the body as JSON, into the type that the result goes to. |
| [`Request.new`](std-http.md#requestnew) | `std/http` · Makes a request for a test. |
| [`Request.param`](std-http.md#requestparam) | `std/http` · Returns the part of the path that has this name in the route, such as `id` for `/users/:id`. |
| [`Request.query`](std-http.md#requestquery) | `std/http` · Returns the names and values after the `?`, or `none` if they can't be read. |
| [`Request.text`](std-http.md#requesttext) | `std/http` · Returns the body as text, or `none` if it isn't valid UTF-8. |
| [`RequestError`](std-http.md#requesterror) | `std/http` · Why a request or a form was refused. |
| [`RequestError.answer`](std-http.md#requesterroranswer) | `std/http` · Returns a response with the status, for the connection. |
| [`RequestError.to_text`](std-http.md#requesterrorto_text) | `std/http` · The status and the message as one line. |
| [`RequestReader`](std-http.md#requestreader) | `std/http` · Reads the requests of one connection. |
| [`RequestReader.go_ahead`](std-http.md#requestreadergo_ahead) | `std/http` · Some programs wait before they send a large body, until the server says that it wants it. |
| [`RequestReader.has_started`](std-http.md#requestreaderhas_started) | `std/http` · Whether a part of a request has arrived. |
| [`RequestReader.new`](std-http.md#requestreadernew) | `std/http` · Starts to read a new connection. |
| [`RequestReader.read`](std-http.md#requestreaderread) | `std/http` · Returns the next request, or `none` if it hasn't arrived completely. |
| [`.reserve`](ref-all-methods.md#reserve) |  |
| [`Response`](std-http.md#response) | `std/http` · What a server sends back. |
| [`Response.error`](std-http.md#responseerror) | `std/http` · A short text with the number and name of the status, such as `404 Not Found`. |
| [`Response.file`](std-http.md#responsefile) | `std/http` · Sends what is in a file. |
| [`Response.html`](std-http.md#responsehtml) | `std/http` · The caller has to use `escape_html` for all text in it that isn't its own. |
| [`Response.json`](std-http.md#responsejson) | `std/http` · Sends a value as JSON. |
| [`Response.json_text`](std-http.md#responsejson_text) | `std/http` · Sends a text that is JSON already, such as one from `json.stringify` or from a file. |
| [`Response.keeps_open`](std-http.md#responsekeeps_open) | `std/http` · Whether the connection can be used again after this response to `request`. |
| [`Response.new`](std-http.md#responsenew) | `std/http` · A response without content. |
| [`Response.redirect`](std-http.md#responseredirect) | `std/http` · Sends the browser to another address. |
| [`Response.set_cookie`](std-http.md#responseset_cookie) | `std/http` · Gives a cookie to the browser. |
| [`Response.shared_file`](std-http.md#responseshared_file) | `std/http` · Like `file`, but all responses use the same bytes, and `file` needs a copy for each. |
| [`Response.stream`](std-http.md#responsestream) | `std/http` · Sends an answer bit by bit, such as news for a browser that come when they happen. |
| [`Response.take_over`](std-http.md#responsetake_over) | `std/http` · Leaves HTTP, such as for a WebSocket: the server says that both sides speak `protocol` from now on, and then `run` gets the connection. |
| [`Response.text`](std-http.md#responsetext) | `std/http` · A response with plain text. |
| [`Response.to_bytes`](std-http.md#responseto_bytes) | `std/http` · Returns the bytes to send as the answer to `request`. |
| [`Response.wrong_method`](std-http.md#responsewrong_method) | `std/http` · The error for a path that exists, but only for these methods. |
| [`.retain`](ref-lists.md#retain) | Keeps the items that f says yes to, and removes the others. |
| [`return`](ref-functions.md#return) | return value ends the function with a result, and return ends one without. |
| [`.reverse`](ref-lists.md#reverse) | Turns the order around. |
| [`.round`](ref-floats.md#round) | The nearest whole number, as a float. |
| [`Router`](std-http.md#router) | `std/http` · Finds the handler for a request. |
| [`Router.add`](std-http.md#routeradd) | `std/http` · Adds a route. |
| [`Router.find`](std-http.md#routerfind) | `std/http` · Finds the route for a request. |
| [`Router.new`](std-http.md#routernew) | `std/http` · Makes a router without routes. |
| [`run`](std-exec.md#run) | `std/exec` · Runs `program` with `args` (no shell). |
| [`run_with_input`](std-exec.md#run_with_input) | `std/exec` · Runs `program` with `args`, feeding `input` to its stdin and using `dir` as working directory (empty string keeps the current directory). |

## S

| Name | What it is |
| :--- | :--- |
| [`SameSite`](std-http.md#samesite) | `std/http` · Which requests that start on another website get a cookie. |
| [`.saturating_add`](ref-integers.md#saturating_add) | The result, or the largest or smallest value of the type if it doesn't fit. |
| [`.saturating_mul`](ref-integers.md#saturating_add) | The result, or the largest or smallest value of the type if it doesn't fit. |
| [`.saturating_sub`](ref-integers.md#saturating_add) | The result, or the largest or smallest value of the type if it doesn't fit. |
| [`save`](std-http.md#save) | `std/http` · Loads an answer into a file, without holding all of it in memory, such as `http.save(&Call.get(address), "model.bin")`. |
| [`Self`](ref-traits.md#self) | Self is the type that an impl is for. |
| [`self`](ref-methods.md#self) | The first parameter says how the method uses the value. |
| [`Sender`](std-sync.md#sender) | `std/sync` · The end of a channel that values go into. |
| [`Sender.close`](std-sync.md#senderclose) | `std/sync` · Closes this sender. |
| [`Sender.send`](std-sync.md#sendersend) | `std/sync` · Sends `val`, waiting while there is no room. |
| [`Sender.send_timeout`](std-sync.md#sendersend_timeout) | `std/sync` · Sends `val`, waiting up to `timeout_ms` for room (negative for no limit). |
| [`Sender.share`](std-sync.md#sendershare) | `std/sync` · Returns another sender for the same channel, for another task. |
| [`Sender.try_send`](std-sync.md#sendertry_send) | `std/sync` · Sends `val` if there is room now. |
| [`Sending`](std-net.md#sending) | `std/net` · What a connection still has to send, from `TcpStream.sending`. |
| [`Sending.unconfirmed`](std-net.md#sendingunconfirmed) | `std/net` · How many bytes the other side hasn't confirmed yet, or `none` if the system can't tell. |
| [`serve`](std-http.md#serve) | `std/http` · Answers all requests with one function, until the program is asked to stop. |
| [`serve_with`](std-http.md#serve_with) | `std/http` · Does the same as `serve` with another configuration. |
| [`Server`](std-http.md#server) | `std/http` · A server with a function for each kind of page. |
| [`Server.delete`](std-http.md#serverdelete) | `std/http` · Adds a handler for `DELETE` requests to this path. |
| [`Server.get`](std-http.md#serverget) | `std/http` · Adds a handler for `GET` requests to this path. |
| [`Server.handle`](std-http.md#serverhandle) | `std/http` · Answers one request without a connection, which is useful for tests. |
| [`Server.listen`](std-http.md#serverlisten) | `std/http` · Answers requests until the program is asked to stop. |
| [`Server.listen_on`](std-http.md#serverlisten_on) | `std/http` · Does the same as `listen` with a listener that is already there. |
| [`Server.new`](std-http.md#servernew) | `std/http` · A server with the standard configuration. |
| [`Server.not_found`](std-http.md#servernot_found) | `std/http` · Sets what answers if there is no such page. |
| [`Server.patch`](std-http.md#serverpatch) | `std/http` · Adds a handler for `PATCH` requests to this path. |
| [`Server.post`](std-http.md#serverpost) | `std/http` · Adds a handler for `POST` requests to this path. |
| [`Server.put`](std-http.md#serverput) | `std/http` · Adds a handler for `PUT` requests to this path. |
| [`Server.route`](std-http.md#serverroute) | `std/http` · Adds a function for a method and a path. |
| [`Server.with_config`](std-http.md#serverwith_config) | `std/http` · A server with your own configuration. |
| [`ServerConfig`](std-http.md#serverconfig) | `std/http` · How a server treats its visitors. |
| [`ServerConfig.standard`](std-http.md#serverconfigstandard) | `std/http` · 60 seconds to read and to write, 1 GiB of waiting bytes, 5 seconds to shut down, any number of requests per connection, and both signals and dates turned on. |
| [`ServerWith`](std-http.md#serverwith) | `std/http` · A `Server` with functions that share something, such as settings or a database. |
| [`ServerWith.delete`](std-http.md#serverwithdelete) | `std/http` · Adds a handler for `DELETE` requests to this path. |
| [`ServerWith.get`](std-http.md#serverwithget) | `std/http` · Adds a handler for `GET` requests to this path. |
| [`ServerWith.handle`](std-http.md#serverwithhandle) | `std/http` · See `Server.handle`. |
| [`ServerWith.listen`](std-http.md#serverwithlisten) | `std/http` · See `Server.listen`. |
| [`ServerWith.listen_on`](std-http.md#serverwithlisten_on) | `std/http` · See `Server.listen_on`. |
| [`ServerWith.new`](std-http.md#serverwithnew) | `std/http` · A server with the standard configuration, and a value that all handlers share. |
| [`ServerWith.not_found`](std-http.md#serverwithnot_found) | `std/http` · See `Server.not_found`. |
| [`ServerWith.patch`](std-http.md#serverwithpatch) | `std/http` · Adds a handler for `PATCH` requests to this path. |
| [`ServerWith.post`](std-http.md#serverwithpost) | `std/http` · Adds a handler for `POST` requests to this path. |
| [`ServerWith.put`](std-http.md#serverwithput) | `std/http` · Adds a handler for `PUT` requests to this path. |
| [`ServerWith.route`](std-http.md#serverwithroute) | `std/http` · See `Server.route`. |
| [`ServerWith.with_config`](std-http.md#serverwithwith_config) | `std/http` · The same with your own configuration. |
| [`Set`](std-collections.md#set) | `std/collections` · A set: a group of values with no value in it twice. |
| [`Set.clear`](std-collections.md#setclear) | `std/collections` · Removes everything. |
| [`Set.contains`](std-collections.md#setcontains) | `std/collections` · Whether this value is in the set. |
| [`Set.difference`](std-collections.md#setdifference) | `std/collections` · The values that are in this set and not in the other one. |
| [`Set.insert`](std-collections.md#setinsert) | `std/collections` · Adds a value. |
| [`Set.intersection`](std-collections.md#setintersection) | `std/collections` · The values that are in both sets, as this set has them. |
| [`Set.is_empty`](std-collections.md#setis_empty) | `std/collections` · Whether there is nothing in it. |
| [`Set.is_subset`](std-collections.md#setis_subset) | `std/collections` · True if every value of this set is also in the other one. |
| [`Set.iter`](std-collections.md#setiter) | `std/collections` · Goes over all values: `for x in set.iter() { ... }`. |
| [`Set.len`](std-collections.md#setlen) | `std/collections` · How many values there are. |
| [`Set.new`](std-collections.md#setnew) | `std/collections` · Makes an empty set. |
| [`Set.of`](std-collections.md#setof) | `std/collections` · Makes a set with a copy of each value in a list. |
| [`Set.remove`](std-collections.md#setremove) | `std/collections` · Removes a value. |
| [`Set.same_as`](std-collections.md#setsame_as) | `std/collections` · The same as `==`. |
| [`Set.union`](std-collections.md#setunion) | `std/collections` · The values that are in either set. |
| [`set_task_limit`](std-sync.md#set_task_limit) | `std/sync` · Sets how many tasks can be open at the same time, at least 1. |
| [`Sha256`](std-hash.md#sha256-1) | `std/hash` · Works out the SHA-256 hash of bytes that come in pieces, such as a long file. |
| [`sha256`](std-hash.md#sha256) | `std/hash` · Returns the SHA-256 hash of the bytes. |
| [`Sha256.finish`](std-hash.md#sha256finish) | `std/hash` · Returns the hash of all bytes until now. |
| [`Sha256.new`](std-hash.md#sha256new) | `std/hash` · Starts a new hash. |
| [`Sha256.update`](std-hash.md#sha256update) | `std/hash` · Adds these bytes after the ones that came before. |
| [`sha256_hex`](std-hash.md#sha256_hex) | `std/hash` · Returns the SHA-256 hash as 64 hexadecimal digits with small letters, as other programs show it. |
| [`Sha512`](std-crypto.md#sha512-1) | `std/crypto` · Incremental FIPS 180-4 SHA-512 hasher. |
| [`sha512`](std-crypto.md#sha512) | `std/crypto` · Computes the FIPS 180-4 SHA-512 digest of `data`. |
| [`Sha512.finish`](std-crypto.md#sha512finish) | `std/crypto` · Returns the 64-byte SHA-512 digest of all bytes absorbed so far without mutating `self`. |
| [`Sha512.new`](std-crypto.md#sha512new) | `std/crypto` · Creates a new SHA-512 hasher initialized with the FIPS 180-4 initial hash values. |
| [`Sha512.update`](std-crypto.md#sha512update) | `std/crypto` · Absorbs `data` into the running SHA-512 hash. |
| [`sha512_hex`](std-crypto.md#sha512_hex) | `std/crypto` · Computes the FIPS 180-4 SHA-512 digest of `data` formatted as 128 lowercase hexadecimal digits. |
| [`Shared`](std-sync.md#shared-1) | `std/sync` · An atomically reference-counted immutable value shared across tasks without copying. |
| [`shared`](std-sync.md#shared) | `std/sync` · Creates a new shared immutable value (inferring `T` from `val`). |
| [`Shared.close`](std-sync.md#sharedclose) | `std/sync` · Releases this handle, dropping the value when the last owner closes (also runs automatically at end of scope). |
| [`Shared.get`](std-sync.md#sharedget) | `std/sync` · Borrows the shared value without copying. |
| [`Shared.new`](std-sync.md#sharednew) | `std/sync` · Moves `val` into a new shared allocation. |
| [`Shared.share`](std-sync.md#sharedshare) | `std/sync` · Creates another handle referring to the same underlying shared value. |
| [`shuffle`](std-random.md#shuffle) | `std/random` · Puts the items of a list in a random order. |
| [`shuffled`](std-random.md#shuffled) | `std/random` · Gives a list back in a random order: `let cards = random.shuffled([1, 2, 3])`. |
| [`signum`](std-math.md#signum) | `std/math` · Returns `-1.0` if `x < 0.0`, `1.0` if `x > 0.0`, or `x` (`0.0`, `-0.0`, or `NaN`). |
| [`sin`](std-math.md#sin) | `std/math` · Computes the sine of `x` (in radians). |
| [`sin_f32`](std-math.md#sin_f32) | `std/math` · Computes the 32-bit sine of `x` (in radians). |
| [`sinh`](std-math.md#sinh) | `std/math` · Computes the hyperbolic sine of `x`. |
| [`sleep_ms`](std-clock.md#sleep_ms) | `std/clock` · Pauses the current thread for at least `ms` milliseconds. |
| [`sleep_ms`](std-sync.md#sleep_ms) | `std/sync` · Sleeps the current task for at least `ms` milliseconds without blocking a worker OS thread. |
| [`.slice`](ref-all-methods.md#slice) |  |
| [`sort`](std-collections.md#sort) | `std/collections` · Sorts a list in place, from small to large. |
| [`.sort_by`](ref-lists.md#sort_by) | Sorts the list itself. |
| [`sort_by`](std-collections.md#sort_by) | `std/collections` · Sorts a list in place in an order of your own. |
| [`spawn`](std-sync.md#spawn) | `std/sync` · Runs `f` in a new lightweight M:N task on the worker pool. |
| [`spawn1`](std-sync.md#spawn1) | `std/sync` · Runs `f(arg)` in a new lightweight M:N task, moving `arg` into the task. |
| [`spawn2`](std-sync.md#spawn2) | `std/sync` · Runs `f(a, b)` in a new lightweight M:N task, moving `a` and `b` into the task. |
| [`spawn3`](std-sync.md#spawn3) | `std/sync` · Runs `f(a, b, c)` in a new lightweight M:N task, moving `a`, `b`, and `c` into the task. |
| [`spawn_os`](std-sync.md#spawn_os) | `std/sync` · Runs `f` on its own dedicated OS thread. |
| [`spawn_os1`](std-sync.md#spawn_os1) | `std/sync` · Runs `f(arg)` on its own dedicated OS thread, moving `arg` into the thread. |
| [`spawn_os2`](std-sync.md#spawn_os2) | `std/sync` · Runs `f(a, b)` on its own dedicated OS thread, moving `a` and `b` into the thread. |
| [`spawn_os3`](std-sync.md#spawn_os3) | `std/sync` · Runs `f(a, b, c)` on its own dedicated OS thread, moving `a`, `b`, and `c` into the thread. |
| [`.split`](ref-all-methods.md#split) |  |
| [`.sqrt`](ref-floats.md#sqrt) | The square root. |
| [`SQRT_2`](std-math.md#sqrt_2) | `std/math` · Square root of 2. |
| [`.starts_with`](ref-all-methods.md#starts_with) |  |
| [`Status`](std-http.md#status) | `std/http` · How a request went. |
| [`Status.code`](std-http.md#statuscode) | `std/http` · Returns the number, such as 404. |
| [`Status.reason`](std-http.md#statusreason) | `std/http` · Returns the name from the HTTP standard, such as `Not Found`. |
| [`stem`](std-path.md#stem) | `std/path` · Returns the last part without its extension: `a.tar` for `docs/a.tar.gz`. |
| [`Stmt`](std-sqlite.md#stmt) | `std/sqlite` · A prepared SQLite statement. |
| [`Stmt.bind_bytes`](std-sqlite.md#stmtbind_bytes) | `std/sqlite` · Binds raw bytes to 1-based parameter `index`. |
| [`Stmt.bind_float`](std-sqlite.md#stmtbind_float) | `std/sqlite` · Binds a float to 1-based parameter `index` (NaN is rejected). |
| [`Stmt.bind_int`](std-sqlite.md#stmtbind_int) | `std/sqlite` · Binds an integer to 1-based parameter `index`. |
| [`Stmt.bind_null`](std-sqlite.md#stmtbind_null) | `std/sqlite` · Binds SQL NULL to 1-based parameter `index`. |
| [`Stmt.bind_text`](std-sqlite.md#stmtbind_text) | `std/sqlite` · Binds UTF-8 text to 1-based parameter `index`. |
| [`Stmt.clear_bindings`](std-sqlite.md#stmtclear_bindings) | `std/sqlite` · Resets all bound parameters back to NULL. |
| [`Stmt.close`](std-sqlite.md#stmtclose) | `std/sqlite` · Finalizes the statement (also runs automatically at end of scope). |
| [`Stmt.column_bytes`](std-sqlite.md#stmtcolumn_bytes) | `std/sqlite` · Reads 0-based column `col` as raw bytes. |
| [`Stmt.column_count`](std-sqlite.md#stmtcolumn_count) | `std/sqlite` · Returns the number of columns in the result set. |
| [`Stmt.column_float`](std-sqlite.md#stmtcolumn_float) | `std/sqlite` · Reads 0-based column `col` as a float. |
| [`Stmt.column_int`](std-sqlite.md#stmtcolumn_int) | `std/sqlite` · Reads 0-based column `col` as an integer. |
| [`Stmt.column_is_null`](std-sqlite.md#stmtcolumn_is_null) | `std/sqlite` · Returns `true` if 0-based column `col` in the current row is NULL. |
| [`Stmt.column_text`](std-sqlite.md#stmtcolumn_text) | `std/sqlite` · Reads 0-based column `col` as UTF-8 text. |
| [`Stmt.reset`](std-sqlite.md#stmtreset) | `std/sqlite` · Resets the statement to the beginning and clears all bound parameters. |
| [`Stmt.step`](std-sqlite.md#stmtstep) | `std/sqlite` · Advances the statement by one step. |
| [`stop`](std-net.md#stop) | `std/net` · Signals all waiting `TcpListener.accept`, `UnixListener.accept`, `wait`, `UdpSocket.recv_from_or_stop`, and parked connections in this process to stop. |
| [`stop_on_signals`](std-net.md#stop_on_signals) | `std/net` · Installs SIGTERM/SIGINT handlers that wake `TcpListener.accept`, `UnixListener.accept`, `wait`, `UdpSocket.recv_from_or_stop`, and parked connections with a stop event. |
| [`stopping`](std-net.md#stopping) | `std/net` · Returns `true` if a graceful stop has been requested. |
| [`stopping_ms`](std-net.md#stopping_ms) | `std/net` · How many milliseconds ago a graceful stop was requested, or `none` as long as `stopping()` is `false`. |
| [`str`](ref-text.md#str-and-str) | A function that only reads text should take a &str, because &name and "hi" both fit. |
| [`str.from_utf8`](ref-text.md#strfrom_utf8) | Text from bytes, if they are valid UTF-8. |
| [`stringify`](std-json.md#stringify) | `std/json` · Writes a value as JSON: a struct, a list, a map, text, a number, or a `Json`. |
| [`.strip_prefix`](ref-text.md#strip_prefix) | The rest after text, or none if it doesn't begin with text. |
| [`.strip_suffix`](ref-text.md#strip_suffix) | The part before text, or none if it doesn't end with text. |
| [`struct`](ref-structs.md) | `struct`. |
| [`.sum`](ref-lists.md#sum) | All items added up, for a list of numbers. |
| [`.swap`](ref-lists.md#swap) | Swaps two items. |
| [`symlink`](std-fs.md#symlink) | `std/fs` · Creates a symbolic link at `path` pointing to `target` (`target` does not need to exist). |
| [`symlink_metadata`](std-fs.md#symlink_metadata) | `std/fs` · Returns metadata for `path` without following a final symbolic link. |

## T

| Name | What it is |
| :--- | :--- |
| [`Table`](std-csv.md#table) | `std/csv` · A CSV file where the first row has the names of the columns. |
| [`Table`](std-toml.md#table) | `std/toml` · Values with names, in the order they were read or added. |
| [`Table.add`](std-csv.md#tableadd) | `std/csv` · Adds a row at the end. |
| [`Table.column`](std-csv.md#tablecolumn) | `std/csv` · Returns the place of the column with this name, which is the same in each row. |
| [`Table.columns`](std-csv.md#tablecolumns) | `std/csv` · The names of the columns, from the first row. |
| [`Table.get`](std-csv.md#tableget) | `std/csv` · Returns a value, or `none` if there is no such row or column. |
| [`Table.get`](std-toml.md#tableget) | `std/toml` · Returns the value with this name. |
| [`Table.list`](std-toml.md#tablelist) | `std/toml` · All entries, in order. |
| [`Table.new`](std-csv.md#tablenew) | `std/csv` · Makes a table without rows. |
| [`Table.new`](std-toml.md#tablenew) | `std/toml` · Makes an empty table. |
| [`Table.parse`](std-csv.md#tableparse) | `std/csv` · Reads a file with commas between the values. |
| [`Table.parse_with`](std-csv.md#tableparse_with) | `std/csv` · Does the same as `Table.parse` for a file with something else between the values. |
| [`Table.rows`](std-csv.md#tablerows) | `std/csv` · Returns the rows without the names of the columns. |
| [`Table.set`](std-toml.md#tableset) | `std/toml` · Adds a value at the end, or puts it in the place of the one that has this name. |
| [`Table.to_text`](std-csv.md#tableto_text) | `std/csv` · Writes a file with commas between the values. |
| [`Table.to_text`](std-toml.md#tableto_text) | `std/toml` · Writes a TOML file. |
| [`Table.to_text_with`](std-csv.md#tableto_text_with) | `std/csv` · Writes a file with something else between the values. |
| [`.take`](ref-optionals.md#take) | Moves the value out and leaves none behind. |
| [`tan`](std-math.md#tan) | `std/math` · Computes the tangent of `x` (in radians). |
| [`tan_f32`](std-math.md#tan_f32) | `std/math` · Computes the 32-bit tangent of `x` (in radians). |
| [`tanh`](std-math.md#tanh) | `std/math` · Computes the hyperbolic tangent of `x`. |
| [`Task`](std-sync.md#task) | `std/sync` · A started task that gives a `T`. |
| [`Task.close`](std-sync.md#taskclose) | `std/sync` · Stops caring about the result. |
| [`Task.wait`](std-sync.md#taskwait) | `std/sync` · Waits until the task has ended, and returns its result. |
| [`TAU`](std-math.md#tau) | `std/math` · Full circle constant (2 * pi). |
| [`TcpListener`](std-net.md#tcplistener) | `std/net` · A listening TCP socket. |
| [`TcpListener.accept`](std-net.md#tcplisteneraccept) | `std/net` · Waits up to `timeout_ms` (negative for no limit) for the next incoming connection. |
| [`TcpListener.bind`](std-net.md#tcplistenerbind) | `std/net` · Binds a TCP listener to `host` and `port` (empty `host` listens on all interfaces; port `0` picks a free port). |
| [`TcpListener.close`](std-net.md#tcplistenerclose) | `std/net` · Closes the listening socket (also runs automatically at end of scope). |
| [`TcpListener.close_now`](std-net.md#tcplistenerclose_now) | `std/net` · Closes the listening socket immediately (safe to call more than once). |
| [`TcpListener.port`](std-net.md#tcplistenerport) | `std/net` · Returns the local port this listener is bound to (useful after binding port `0`). |
| [`TcpStream`](std-net.md#tcpstream) | `std/net` · A connected TCP stream. |
| [`TcpStream.close`](std-net.md#tcpstreamclose) | `std/net` · Releases this handle (also runs automatically at end of scope). |
| [`TcpStream.close_now`](std-net.md#tcpstreamclose_now) | `std/net` · Releases this handle immediately (safe to call more than once). |
| [`TcpStream.connect`](std-net.md#tcpstreamconnect) | `std/net` · Connects to `host` and `port` within `timeout_ms` (negative for no limit). |
| [`TcpStream.park`](std-net.md#tcpstreampark) | `std/net` · Parks an idle connection without holding a task stack while waiting. |
| [`TcpStream.park_with`](std-net.md#tcpstreampark_with) | `std/net` · Parks an idle connection with one extra owned value `state` (which cannot contain borrows). |
| [`TcpStream.park_writing_with`](std-net.md#tcpstreampark_writing_with) | `std/net` · Parks a connection until there is room to write, without holding a task stack while waiting. |
| [`TcpStream.read`](std-net.md#tcpstreamread) | `std/net` · Reads up to `max` bytes into `buf`, waiting up to `timeout_ms`. |
| [`TcpStream.sending`](std-net.md#tcpstreamsending) | `std/net` · Tells how much of what was sent hasn't arrived yet, also later, while the stream is parked. |
| [`TcpStream.share`](std-net.md#tcpstreamshare) | `std/net` · Returns another handle to the same TCP connection so one task can read while others write. |
| [`TcpStream.shutdown`](std-net.md#tcpstreamshutdown) | `std/net` · Ends the connection at once for all handles and in both directions. |
| [`TcpStream.shutdown_write`](std-net.md#tcpstreamshutdown_write) | `std/net` · Half-closes the write side of the TCP connection (reading still works). |
| [`TcpStream.wait`](std-net.md#tcpstreamwait) | `std/net` · Waits up to `timeout_ms` (negative for no limit) until data is readable, EOF arrives, or graceful shutdown is requested via `stop()` / `stop_on_signals()`. |
| [`TcpStream.write_all`](std-net.md#tcpstreamwrite_all) | `std/net` · Writes all bytes of `data` within `timeout_ms`. |
| [`TcpStream.write_parts`](std-net.md#tcpstreamwrite_parts) | `std/net` · Sends `first` and then `rest`. |
| [`TcpStream.write_some`](std-net.md#tcpstreamwrite_some) | `std/net` · Sends as much of `first` and then of `rest` as there is room for right now, and never waits. |
| [`TcpStream.write_str`](std-net.md#tcpstreamwrite_str) | `std/net` · Writes all bytes of `text` within `timeout_ms`. |
| [`test`](ref-tests.md) | `test` and `assert`. |
| [`.text`](ref-bytes.md#text-1) | The same bytes as text, without copying them, or none if they aren't valid UTF-8. |
| [`text`](std-c.md#text-1) | `std/c` · Returns `s` with the zero byte after it that ends every text in C. |
| [`Time`](std-toml.md#time) | `std/toml` · A time of day. |
| [`TlsCert`](std-tls.md#tlscert) | `std/tls` · A PEM-encoded certificate chain and matching unencrypted private key for a TLS server. |
| [`TlsServer`](std-tls.md#tlsserver) | `std/tls` · Server-side TLS configuration holding one or more certificates and an optional ALPN protocol. |
| [`TlsServer.accept`](std-tls.md#tlsserveraccept) | `std/tls` · Completes a server-side TLS handshake on an accepted `TcpStream` within `timeout_ms` (negative for no limit). |
| [`TlsServer.close`](std-tls.md#tlsserverclose) | `std/tls` · Releases this handle (also runs automatically at end of scope). |
| [`TlsServer.new`](std-tls.md#tlsservernew) | `std/tls` · Creates a TLS server from one or more certificates and an optional ALPN `protocol` (such as `"http/1.1"`, or `""` to skip ALPN). |
| [`TlsServer.set_certs`](std-tls.md#tlsserverset_certs) | `std/tls` · Replaces all certificates atomically (for example, during certificate renewal). |
| [`TlsServer.share`](std-tls.md#tlsservershare) | `std/tls` · Returns another handle to the same TLS server so multiple tasks can accept connections concurrently. |
| [`TlsStream`](std-tls.md#tlsstream) | `std/tls` · An encrypted TLS 1.2 or 1.3 connection over TCP. |
| [`TlsStream.close`](std-tls.md#tlsstreamclose) | `std/tls` · Releases this handle (also runs automatically at end of scope). |
| [`TlsStream.close_now`](std-tls.md#tlsstreamclose_now) | `std/tls` · Releases this handle immediately (safe to call more than once). |
| [`TlsStream.connect`](std-tls.md#tlsstreamconnect) | `std/tls` · Connects to `host` and `port` over TCP and completes a client TLS handshake using `Trust.system()`. |
| [`TlsStream.connect_with`](std-tls.md#tlsstreamconnect_with) | `std/tls` · Connects to `host` and `port` over TCP and completes a client TLS handshake using `trust` and optional ALPN `protocol` (such as `"http/1.1"`, or `""` for none). |
| [`TlsStream.park`](std-tls.md#tlsstreampark) | `std/tls` · Parks an idle TLS connection without holding a task stack while waiting. |
| [`TlsStream.park_with`](std-tls.md#tlsstreampark_with) | `std/tls` · Parks an idle TLS connection with one extra owned value `state` (which cannot contain borrows). |
| [`TlsStream.park_writing_with`](std-tls.md#tlsstreampark_writing_with) | `std/tls` · Parks a connection until there is room to write, without holding a task stack while waiting. |
| [`TlsStream.protocol`](std-tls.md#tlsstreamprotocol) | `std/tls` · Returns the ALPN protocol negotiated during the handshake, or `""` if none was chosen. |
| [`TlsStream.read`](std-tls.md#tlsstreamread) | `std/tls` · Reads up to `max` decrypted bytes into `buf`, waiting up to `timeout_ms` (negative for no limit). |
| [`TlsStream.share`](std-tls.md#tlsstreamshare) | `std/tls` · Returns another handle to the same TLS connection so one task can read while another writes. |
| [`TlsStream.shutdown`](std-tls.md#tlsstreamshutdown) | `std/tls` · Ends the connection at once for all handles and in both directions, without a `close_notify`. |
| [`TlsStream.shutdown_write`](std-tls.md#tlsstreamshutdown_write) | `std/tls` · Sends a TLS `close_notify` alert within `timeout_ms` so the peer knows no more data will be sent. |
| [`TlsStream.upgrade`](std-tls.md#tlsstreamupgrade) | `std/tls` · Upgrades an already-open `TcpStream` to client TLS (for protocols such as PostgreSQL or SMTP STARTTLS). |
| [`TlsStream.wait`](std-tls.md#tlsstreamwait) | `std/tls` · Waits up to `timeout_ms` (negative for no limit) until `read` has something to give, or the other side has ended the connection. |
| [`TlsStream.write_all`](std-tls.md#tlsstreamwrite_all) | `std/tls` · Encrypts and writes all bytes of `data` within `timeout_ms` (negative for no limit). |
| [`TlsStream.write_parts`](std-tls.md#tlsstreamwrite_parts) | `std/tls` · Encrypts and sends `first` and then `rest`. |
| [`TlsStream.write_some`](std-tls.md#tlsstreamwrite_some) | `std/tls` · Encrypts and sends as much of `first` and then of `rest` as there is room for right now, and never waits. |
| [`TlsStream.write_str`](std-tls.md#tlsstreamwrite_str) | `std/tls` · Encrypts and writes all bytes of `text` within `timeout_ms` (negative for no limit). |
| [`to_bytes`](std-http.md#to_bytes) | `std/http` · Returns the bytes of a text. |
| [`to_degrees`](std-math.md#to_degrees) | `std/math` · Converts radians to degrees. |
| [`.to_lower`](ref-text.md#to_lower) | New text with a to z for A to Z. |
| [`to_radians`](std-math.md#to_radians) | `std/math` · Converts degrees to radians. |
| [`to_text`](std-csv.md#to_text) | `std/csv` · Writes rows as a CSV file with commas between the values. |
| [`to_text`](std-http.md#to_text) | `std/http` · Returns the text that these bytes are, or `none` if they aren't valid UTF-8. |
| [`to_text_with`](std-csv.md#to_text_with) | `std/csv` · Does the same as `to_text` with something else between the values. |
| [`.to_upper`](ref-text.md#to_upper) | New text with A to Z for a to z. |
| [`Toml`](std-toml.md#toml) | `std/toml` · A value in a TOML file. |
| [`Toml.as_array`](std-toml.md#tomlas_array) | `std/toml` · The items of an `Array`, or `none`. |
| [`Toml.as_bool`](std-toml.md#tomlas_bool) | `std/toml` · The value of a `Bool`, or `none`. |
| [`Toml.as_date_time`](std-toml.md#tomlas_date_time) | `std/toml` · The value of a `DateTime`, or `none`. |
| [`Toml.as_float`](std-toml.md#tomlas_float) | `std/toml` · Returns a float, or a whole number that a float can hold exactly, up to 9007199254740991. |
| [`Toml.as_int`](std-toml.md#tomlas_int) | `std/toml` · The value of an `Int`, or `none`. |
| [`Toml.as_str`](std-toml.md#tomlas_str) | `std/toml` · The text of a `Str`, or `none`. |
| [`Toml.as_table`](std-toml.md#tomlas_table) | `std/toml` · The table, or `none`. |
| [`Toml.at`](std-toml.md#tomlat) | `std/toml` · Returns a value of an array, or `none` if this isn't an array or it is shorter. |
| [`Toml.get`](std-toml.md#tomlget) | `std/toml` · Returns the value with this name, or `none` if this isn't a table or it has no such name. |
| [`Toml.to_text`](std-toml.md#tomlto_text) | `std/toml` · Writes the value on one line, such as `[1, 2]` or `{ name = "Ada" }`. |
| [`.trailing_zeros`](ref-integers.md#trailing_zeros) | How many zeros the number ends with in binary, which is also the place of its lowest 1. |
| [`trait`](ref-traits.md) | the same functions for different types. |
| [`.trim`](ref-all-methods.md#trim) |  |
| [`true`](ref-bool-and-char.md#bool) | The two values are true and false. |
| [`.trunc`](ref-floats.md#trunc) | The number without the part after the point. |
| [`trunc`](std-math.md#trunc) | `std/math` · Returns the integer part of `x`, truncating toward zero. |
| [`.truncate`](ref-lists.md#truncate) | Keeps the first len items and frees the others. |
| [`Trust`](std-tls.md#trust) | `std/tls` · A set of trusted certificate authorities used by TLS clients to verify servers. |
| [`Trust.close`](std-tls.md#trustclose) | `std/tls` · Releases this handle (also runs automatically at end of scope). |
| [`Trust.from_pem`](std-tls.md#trustfrom_pem) | `std/tls` · Trusts only the PEM-encoded certificates in `pem` and certificates signed by them (including self-signed or leaf certificates directly). |
| [`Trust.is_same`](std-tls.md#trustis_same) | `std/tls` · Whether both are handles of the same list. |
| [`Trust.share`](std-tls.md#trustshare) | `std/tls` · Returns another handle to the same trust store so multiple tasks can share it. |
| [`Trust.system`](std-tls.md#trustsystem) | `std/tls` · Returns the operating system's trusted certificate authorities (the default used by `TlsStream.connect`). |
| [`try`](ref-errors.md#try) | try gives the result, or passes the error on to the caller. |

## U

| Name | What it is |
| :--- | :--- |
| [`u128`](ref-integers.md#types) |  |
| [`u16`](ref-integers.md#types) |  |
| [`u32`](ref-integers.md#types) |  |
| [`u64`](ref-integers.md#types) |  |
| [`u8`](ref-integers.md#types) |  |
| [`UdpSocket`](std-net.md#udpsocket) | `std/net` · A UDP socket for sending and receiving datagrams. |
| [`UdpSocket.bind`](std-net.md#udpsocketbind) | `std/net` · Binds a UDP socket to `host` and `port` (empty `host` listens on all interfaces; port `0` picks a free port). |
| [`UdpSocket.close`](std-net.md#udpsocketclose) | `std/net` · Closes the UDP socket (also runs automatically at end of scope). |
| [`UdpSocket.close_now`](std-net.md#udpsocketclose_now) | `std/net` · Closes the UDP socket immediately (safe to call more than once). |
| [`UdpSocket.port`](std-net.md#udpsocketport) | `std/net` · Returns the local port this socket is bound to (useful after binding port `0`). |
| [`UdpSocket.recv_from`](std-net.md#udpsocketrecv_from) | `std/net` · Receives one UDP datagram of at most `max` bytes, waiting up to `timeout_ms`. |
| [`UdpSocket.recv_from_or_stop`](std-net.md#udpsocketrecv_from_or_stop) | `std/net` · Receives one UDP datagram of at most `max` bytes, waiting up to `timeout_ms` or until graceful shutdown is requested via `stop()` / `stop_on_signals()`. |
| [`UdpSocket.reply`](std-net.md#udpsocketreply) | `std/net` · Sends `data` (at most 65,507 bytes) back to the sender of `to` within `timeout_ms`, preserving the network scope for link-local IPv6 addresses. |
| [`UdpSocket.reply_str`](std-net.md#udpsocketreply_str) | `std/net` · Sends `text` (at most 65,507 bytes) back to the sender of `to` within `timeout_ms`, preserving the network scope for link-local IPv6 addresses. |
| [`UdpSocket.send_str_to`](std-net.md#udpsocketsend_str_to) | `std/net` · Sends `text` (at most 65,507 bytes) as one UDP datagram to `host` and `port` within `timeout_ms`. |
| [`UdpSocket.send_to`](std-net.md#udpsocketsend_to) | `std/net` · Sends `data` (at most 65,507 bytes) as one UDP datagram to `host` and `port` within `timeout_ms`. |
| [`UdpSocket.wait`](std-net.md#udpsocketwait) | `std/net` · Waits up to `timeout_ms` (negative for no limit) until a datagram is readable or graceful shutdown is requested via `stop()` / `stop_on_signals()`. |
| [`UnixListener`](std-net.md#unixlistener) | `std/net` · A listening Unix domain socket for local inter-process connections. |
| [`UnixListener.accept`](std-net.md#unixlisteneraccept) | `std/net` · Waits up to `timeout_ms` (negative for no limit) for the next incoming connection. |
| [`UnixListener.bind`](std-net.md#unixlistenerbind) | `std/net` · Creates a Unix socket at `path` and starts listening. |
| [`UnixListener.close`](std-net.md#unixlistenerclose) | `std/net` · Closes the listening socket (also runs automatically at end of scope). |
| [`UnixListener.close_now`](std-net.md#unixlistenerclose_now) | `std/net` · Closes the listening socket immediately (safe to call more than once). |
| [`UnixStream`](std-net.md#unixstream) | `std/net` · A connected Unix domain stream socket. |
| [`UnixStream.close`](std-net.md#unixstreamclose) | `std/net` · Closes the connection and frees its resources (also runs automatically at end of scope). |
| [`UnixStream.close_now`](std-net.md#unixstreamclose_now) | `std/net` · Drains and closes the connection immediately, waiting up to `timeout_ms`. |
| [`UnixStream.connect`](std-net.md#unixstreamconnect) | `std/net` · Connects to the Unix socket at `path` within `timeout_ms` (negative for no limit). |
| [`UnixStream.park`](std-net.md#unixstreampark) | `std/net` · Parks an idle connection without holding a task stack while waiting. |
| [`UnixStream.park_with`](std-net.md#unixstreampark_with) | `std/net` · Parks an idle connection with one extra owned value `state` (which cannot contain borrows). |
| [`UnixStream.read`](std-net.md#unixstreamread) | `std/net` · Reads up to `max` bytes into `buf`, waiting up to `timeout_ms`. |
| [`UnixStream.shutdown_write`](std-net.md#unixstreamshutdown_write) | `std/net` · Half-closes the write side of the connection (reading still works). |
| [`UnixStream.wait`](std-net.md#unixstreamwait) | `std/net` · Waits up to `timeout_ms` (negative for no limit) until data is readable, EOF arrives, or graceful shutdown is requested via `stop()` / `stop_on_signals()`. |
| [`UnixStream.write_all`](std-net.md#unixstreamwrite_all) | `std/net` · Writes all bytes of `data` within `timeout_ms`. |
| [`UnixStream.write_str`](std-net.md#unixstreamwrite_str) | `std/net` · Writes all bytes of `text` within `timeout_ms`. |
| [`unzlib`](std-compress.md#unzlib) | `std/compress` · Decompresses zlib data (RFC 1950, what HTTP calls `"deflate"`), returning at most `max_bytes` bytes. |
| [`usize`](ref-integers.md#types) |  |
| [`Uuid`](std-uuid.md#uuid) | `std/uuid` · An id with 16 bytes. |
| [`Uuid.bytes`](std-uuid.md#uuidbytes) | `std/uuid` · All 16 bytes, in the order in which the text shows them. |
| [`Uuid.from_bytes`](std-uuid.md#uuidfrom_bytes) | `std/uuid` · The id with these bytes. |
| [`Uuid.from_number`](std-uuid.md#uuidfrom_number) | `std/uuid` · The id with this `number`. |
| [`Uuid.is_before`](std-uuid.md#uuidis_before) | `std/uuid` · Whether this id comes first: `ids.sort_by(\|a, b\| a.is_before(b))`. |
| [`Uuid.number`](std-uuid.md#uuidnumber) | `std/uuid` · The id as one number. |

## V

| Name | What it is |
| :--- | :--- |
| [`v4`](std-uuid.md#v4) | `std/uuid` · A random id. |
| [`v7`](std-uuid.md#v7) | `std/uuid` · An id that begins with the time, so that newer ones come later. |
| [`Values`](std-template.md#values) | `std/template` · What goes into the places of a template, see `fill`. |
| [`Values.html`](std-template.md#valueshtml) | `std/template` · Sets a value that is HTML, such as a page from `markdown.render`. |
| [`Values.new`](std-template.md#valuesnew) | `std/template` · Makes an empty set of values. |
| [`Values.text`](std-template.md#valuestext) | `std/template` · Sets a value that is plain text. |

## W

| Name | What it is |
| :--- | :--- |
| [`wait_all`](std-sync.md#wait_all) | `std/sync` · Waits up to `timeout_ms` (negative for no limit) until all spawned tasks and OS threads finish. |
| [`wait_each`](std-sync.md#wait_each) | `std/sync` · Waits for all these tasks, and returns their results in the same order. |
| [`WakeReason`](std-net.md#wakereason) | `std/net` · Why a parked connection resumed. |
| [`when`](ref-when.md) | matching values. |
| [`while`](ref-loops.md#while) | while true runs until a break or return. |
| [`.wrapping_add`](ref-integers.md#wrapping_add) | The result, which wraps around if it doesn't fit. |
| [`.wrapping_mul`](ref-integers.md#wrapping_add) | The result, which wraps around if it doesn't fit. |
| [`.wrapping_sub`](ref-integers.md#wrapping_add) | The result, which wraps around if it doesn't fit. |
| [`write_bytes`](std-fs.md#write_bytes) | `std/fs` · Creates or replaces the file at `path` with raw `data` bytes. |
| [`write_file`](std-fs.md#write_file) | `std/fs` · Creates or replaces the file at `path` with `text`. |
| [`.write_u16_be`](ref-bytes.md#write_u32_le) | Writes the number over the bytes that are there. |
| [`write_u16_be`](ref-bytes.md#write_u32_le) | Writes the number over the bytes that are there. |
| [`.write_u16_le`](ref-bytes.md#write_u32_le) | Writes the number over the bytes that are there. |
| [`write_u16_le`](ref-bytes.md#write_u32_le) | Writes the number over the bytes that are there. |
| [`.write_u32_be`](ref-bytes.md#write_u32_le) | Writes the number over the bytes that are there. |
| [`write_u32_be`](ref-bytes.md#write_u32_le) | Writes the number over the bytes that are there. |
| [`.write_u32_le`](ref-bytes.md#write_u32_le) | Writes the number over the bytes that are there. |
| [`.write_u64_be`](ref-bytes.md#write_u32_le) | Writes the number over the bytes that are there. |
| [`write_u64_be`](ref-bytes.md#write_u32_le) | Writes the number over the bytes that are there. |
| [`.write_u64_le`](ref-bytes.md#write_u32_le) | Writes the number over the bytes that are there. |
| [`write_u64_le`](ref-bytes.md#write_u32_le) | Writes the number over the bytes that are there. |
| [`Writer`](std-os.md#writer) | `std/os` · Collects text and bytes, and writes them in large pieces: when it is full, at `flush`, at the end of its scope, and when the program ends, also through `exit` or a panic. |
| [`Writer.close`](std-os.md#writerclose) | `std/os` · Writes what is collected (also runs automatically at end of scope). |
| [`Writer.flush`](std-os.md#writerflush) | `std/os` · Writes what is collected now. |
| [`Writer.write_all`](std-os.md#writerwrite_all) | `std/os` · Adds all bytes of `data`, which don't have to be text. |
| [`Writer.write_str`](std-os.md#writerwrite_str) | `std/os` · Adds `text`. |

## X

| Name | What it is |
| :--- | :--- |
| [`x25519`](std-crypto.md#x25519) | `std/crypto` · Computes the RFC 7748 X25519 scalar multiplication `scalar * point` on Curve25519. |
| [`x25519_checked`](std-crypto.md#x25519_checked) | `std/crypto` · Computes RFC 7748 X25519 Diffie-Hellman and fails if the resulting shared secret is all zeros. |
| [`x25519_public_key`](std-crypto.md#x25519_public_key) | `std/crypto` · Derives the 32-byte RFC 7748 X25519 public key from a 32-byte secret key. |

## Y

| Name | What it is |
| :--- | :--- |
| [`yield_now`](std-sync.md#yield_now) | `std/sync` · Cooperatively yields the current task so other ready tasks can run. |

## Z

| Name | What it is |
| :--- | :--- |
| [`zlib`](std-compress.md#zlib) | `std/compress` · Compresses `data` into zlib format (RFC 1950, what HTTP calls `"deflate"`) at the default level (`DEFAULT_LEVEL`, 6). |
| [`zlib_level`](std-compress.md#zlib_level) | `std/compress` · Compresses `data` into zlib format (RFC 1950, what HTTP calls `"deflate"`) at `level` (from `1` fastest to `12` smallest). |

"""The right answers for fuzz_calls.txt, which tests the parts of HTTP calls that need no network: addresses, the
reader for answers, events and lines. `run_tests.py` uses this file."""

import copy
import os
import re
import shutil
import subprocess
import urllib.parse

MOST_BYTES = 65536
MOST_HEADERS = 200
TOKEN = re.compile(rb"[!#$%&'*+.^_`|~0-9A-Za-z-]+")


class Wrong(Exception):
    pass


# Answers -----------------------------------------------------------------------------------------


class Text:
    """What a server has sent, and how far it has been read."""

    def __init__(self, data):
        self.data = data
        self.at = 0
        self.used = 0
        self.headers = 0
        self.stays = True

    def line(self, strict=False):
        """Returns the next line, or None if its end isn't there."""
        end = self.data.find(b"\n", self.at)
        size = (end if end >= 0 else len(self.data)) - self.at
        if size > MOST_BYTES - self.used:
            raise Wrong("broken the lines before the body are too long")
        if end < 0:
            return None
        line = self.data[self.at : end]
        self.at = end + 1
        if line.endswith(b"\r"):
            return line[:-1]
        if strict:
            raise Wrong("broken a line has to end with `\\r\\n`")
        self.stays = False
        return line

    def header_lines(self):
        """Returns the headers up to the empty line, or None if that isn't there."""
        found = []
        while True:
            line = self.line()
            if line is None:
                return None
            if line == b"":
                return found
            self.used += len(line)
            self.headers += 1
            if self.headers > MOST_HEADERS:
                raise Wrong("broken the answer has too many headers")
            if b":" not in line:
                raise Wrong("broken a header has no `:`")
            name, value = line.split(b":", 1)
            value = value.strip(b" \t")
            if not TOKEN.fullmatch(name) or re.search(rb"[\x00-\x08\x0a-\x1f\x7f]", value):
                raise Wrong("broken a header has a wrong character in it")
            try:
                value.decode()
            except UnicodeDecodeError:
                value = value.decode("latin-1").encode()
            found.append((name.lower(), value))


def words(headers, name):
    return [word.strip(b" \t").lower() for n, value in headers if n == name for word in value.split(b",")]


def answer(data, is_head, wants_switch, most):
    """Returns (status, stays, body, rest, headers), or None if it isn't complete, or if only the end of the connection
    makes it complete, then with True behind it."""
    text = Text(data)
    early = 0
    while True:
        line = text.line()
        if line is None:
            return None
        text.used += len(line)
        first = re.fullmatch(rb"HTTP/1\.(\d) (...)( .*)?", line, re.DOTALL)
        if not first:
            raise Wrong("broken the answer doesn't start with a line such as `HTTP/1.1 200 OK`")
        if not re.fullmatch(rb"[0-9]{3}", first[2]):
            raise Wrong("broken the status of the answer isn't a number")
        status = int(first[2])
        if status < 100:
            raise Wrong("broken the status of the answer is wrong")
        is_old = first[1] == b"0"
        headers = text.header_lines()
        if headers is None:
            return None
        if status == 101 and wants_switch:
            return status, False, b"", text.at, headers
        if status == 101:
            raise Wrong("broken the server has changed to another protocol without being asked")
        if status >= 200:
            break
        early += 1
        if early > 10:
            raise Wrong("broken too many early answers")
    connection = words(headers, b"connection")
    text.stays &= b"close" not in connection and (not is_old or b"keep-alive" in connection)
    if is_head or status in (204, 304):
        return status, text.stays, b"", text.at, headers
    lengths = words(headers, b"content-length")
    if len(set(lengths)) > 1:
        raise Wrong("broken the answer has two different lengths")
    # No body is as long as the last number here, and a longer one doesn't fit into 64 bits.
    if lengths and (not re.fullmatch(rb"[0-9]+", lengths[0]) or int(lengths[0]) // 10 > 10**17):
        raise Wrong("broken the `Content-Length` is wrong")
    if any(name == b"transfer-encoding" for name, _ in headers):
        if is_old or words(headers, b"transfer-encoding") != [b"chunked"]:
            raise Wrong("broken the answer has a `Transfer-Encoding` that isn't supported")
        text.stays &= not lengths
        return chunks(text, status, headers, most)
    if lengths:
        size = int(lengths[0])
        if size > most:
            raise Wrong("too large")
        body = data[text.at : text.at + size]
        return (status, text.stays, body, text.at + size, headers) if len(body) == size else None
    if len(data) - text.at > most:
        raise Wrong("too large")
    return status, False, data[text.at :], len(data), headers, True


def chunks(text, status, headers, most):
    body, waste = b"", 0
    while True:
        line = text.line(True)
        if line is None:
            return None
        digits = re.match(rb"[0-9A-Fa-f]*", line)[0]
        if len(digits) > 15:
            raise Wrong("broken the size of a chunk has too many digits")
        if not re.fullmatch(rb"[0-9A-Fa-f]+[ \t]*(;[^\r]*)?", line, re.DOTALL):
            raise Wrong("broken the size of a chunk is wrong")
        size = int(digits, 16)
        waste = max(0, waste + len(line) - len(digits) - size)
        if waste > 16384:
            raise Wrong("broken too much text next to the sizes of chunks")
        if len(body) + size > most:
            raise Wrong("too large")
        if size == 0:
            break
        piece = text.data[text.at : text.at + size]
        text.at += len(piece)
        if len(piece) < size:
            return None
        body += piece
        line = text.line(True)
        if line is None:
            return None
        if line:
            raise Wrong("broken a chunk has to be exactly as long as its size")
    if text.header_lines() is None:
        return None
    return status, text.stays, body, text.at, headers


def yes(value):
    return "true" if value else "false"


def show(found, rest, stays):
    status, _, body, _, headers = found[:5]
    shown = "".join(f" {name.hex()}={value.hex()}" for name, value in headers)
    return f"done {status} {yes(stays)} {body.hex()}, {rest.hex()}{shown}"


def has_head(data):
    """Whether the status and the headers of the real answer are complete."""
    text = Text(data)
    while True:
        line = text.line()
        if line is None:
            return False
        text.used += len(line)
        if text.header_lines() is None:
            return False
        if int(line[9:12]) >= 200:
            return True


def answer_line(pieces, is_head=False, wants_switch=False, most=100000, ends=False, straight=False):
    """Returns a step for the program, and what it has to print."""
    flags = " ".join(str(int(flag)) for flag in (is_head, wants_switch, most, ends, straight))
    step = f"answer {flags} {' '.join(piece.hex() for piece in pieces)}"
    data = b"".join(pieces)
    try:
        found = answer(data, is_head, wants_switch, most)
    except Wrong as wrong:
        return step, [str(wrong)]
    if found and len(found) == 5:
        # Only what comes with the last bytes of the answer has arrived by then.
        size = 0
        for piece in pieces:
            size += len(piece)
            if size >= found[3]:
                break
        rest = data[found[3] : size]
        return step, [show(found, rest, found[1] and not rest)]
    if not ends:
        return step, [f"more {yes(data)} {yes(has_head(data))}"]
    if found:
        return step, [show(found, b"", False)]
    place = "in the middle of it" if data else "before it came"
    return step, [f"broken the connection ended {place} {yes(data)}"]


def cut(rng, data):
    """Cuts it into pieces, as they could arrive."""
    kind = rng.randrange(4)
    if kind == 0 or not data:
        return [data] if data else []
    if kind == 1 and len(data) < 2000:
        return [data[i : i + 1] for i in range(len(data))]
    places = sorted({0, len(data), *(rng.randrange(len(data)) for _ in range(rng.randrange(1, 8)))})
    return [data[a:b] for a, b in zip(places, places[1:])]


def in_chunks(rng, body):
    out = b""
    while body:
        size = rng.randrange(1, len(body) + 1)
        digits = rng.choice(["%x", "%X", "%04x"]) % size
        extra = rng.choice(["", "", "", ";a=b", " ;x", " ", ';q="1;2"'])
        out += f"{digits}{extra}\r\n".encode() + body[:size] + b"\r\n"
        body = body[size:]
    trailers = rng.choice(["", "", "", "x: 1\r\n", "content-length: 5\r\n", "wrong\r\n"])
    return out + f"0\r\n{trailers}\r\n".encode()


HEADERS = [b"Server: x", b"X-A: 1", b"Set-Cookie: a=b, c", b"X-L: \xe4\xff", "X-U: ä€".encode(), b"X-Empty:", b"X-T: \t a\tb \t"]
HEADERS += [b"Connection: close", b"connection: Keep-Alive", b"Connection: x, CLOSE", b"Content-Type: text/plain"]


def random_answer(rng):
    lines = []
    for _ in range(rng.choice([0, 0, 0, 1, 2, 11])):
        lines += [f"HTTP/1.1 {rng.choice([100, 102, 103])} Early".encode(), *rng.sample(HEADERS, 1), b""]
    status = rng.choice([200, 200, 200, 201, 204, 206, 301, 304, 404, 500, 529, 999, 101])
    version = rng.choice(["1.1", "1.1", "1.1", "1.1", "1.0"])
    lines.append(f"HTTP/{version} {status}{rng.choice([' OK', '', ' ', ' Not Found', ' ä'])}".encode())
    lines += rng.sample(HEADERS, rng.randrange(4))
    body = bytes(rng.randrange(256) for _ in range(rng.choice([0, 1, 5, 100, 3000])))
    kind = rng.randrange(8)
    if kind < 3:
        lines.append(f"Content-Length: {len(body)}".encode())
    elif kind == 3:
        length = rng.choice([len(body), len(body) + 1, 99999999, 10**17, 10**18, 10**25, "", "+1", "1 1", "0x1", "-0"])
        lines += [f"content-length: {len(body)}".encode(), f"Content-Length: {length}".encode()][rng.randrange(2) :]
    elif kind < 7:
        body = in_chunks(rng, body)
        lines.append(rng.choice([b"Transfer-Encoding: chunked"] * 5 + [b"transfer-encoding: gzip, chunked", b"Transfer-Encoding: "]))
        if rng.random() < 0.1:
            lines.append(b"Content-Length: 3")
    ending = [b"\r\n"] if rng.random() < 0.8 else [b"\r\n", b"\n"]
    data = b"".join(line + rng.choice(ending) for line in lines) + b"\r\n" + body
    if rng.random() < 0.2:
        data += rng.choice([b"\r\n", b"HTTP/1.1 200 OK\r\n\r\n", b"x"])
    return data


def damaged(rng, data):
    data = bytearray(data)
    for _ in range(rng.choice([0, 0, 0, 1, 1, 2])):
        at = rng.randrange(len(data))
        kind = rng.randrange(4)
        if kind == 0:
            del data[at : at + rng.randrange(1, 6)]
        elif kind == 1:
            data[at] = rng.choice(b"\r\n \t:;0f\x00\xff,Hh\x7f")
        elif kind == 2:
            data[at:at] = rng.choice([b"\r\n", b"\n", b" ", b":", b"0", b"\r"])
        elif data:
            del data[at:]
        if not data:
            break
    return bytes(data)


def random_answers(rng):
    for _ in range(1500):
        data = damaged(rng, random_answer(rng))
        flags = {"is_head": rng.random() < 0.1, "wants_switch": rng.random() < 0.2, "ends": rng.random() < 0.7}
        yield answer_line(cut(rng, data), most=rng.choice([100000, 100000, 100, 5]), straight=rng.random() < 0.5, **flags)


# Addresses ---------------------------------------------------------------------------------------

def shown_start(text):
    """The start of an address for a message, as in address.kr."""
    text = re.sub("[\x00-\x1f\x7f]", " ", text)
    out = ""
    for i, c in enumerate(text):
        if len(out.encode()) >= 60:
            return out + "..."
        out += c
    return out


def encode(text, is_location):
    if re.search("[\x00-\x1f\x7f]", text):
        place = re.search("[\x00-\x1f\x7f]", text).start()
        wrong = re.search("%(?![0-9A-Fa-f]{2})", text)
        if is_location or not wrong or wrong.start() > place:
            raise Wrong("the address has a line end or another control character in it")
    if not is_location and re.search("%(?![0-9A-Fa-f]{2})", text):
        raise Wrong("a `%` in the address needs two digits after it. Write `%25` for the character itself")
    return "".join(urllib.parse.quote(c) if ord(c) > 127 or c in ' "<>\\^`{|}' else c for c in text)


class Address:
    def __init__(self, text, is_location=False):
        match = re.match(r"(https?)://([^/?#]*)([^?#]*)(\?[^#]*)?", text, re.IGNORECASE | re.DOTALL)
        if not match:
            shown = "" if "@" in text else re.split("[?#]", text)[0]
            raise Wrong(f"the address `{shown_start(shown)}` has to start with `https://` or `http://`")
        self.scheme = match[1].lower()
        place = match[2]
        if "@" in place:
            raise Wrong("an address can't have a name or a password before the host. Use `basic(user, password)`")
        if not place:
            raise Wrong("the address has no host")
        found = re.fullmatch(r"([A-Za-z0-9._-]+|\[[0-9A-Fa-f:.]*:[0-9A-Fa-f:.]*\])(?::([0-9]*))?", place)
        if not found or found[2] and int(found[2]) > 65535:
            # With an `@` behind it, this can be the start of a password.
            shown = "" if "@" in text[match.end(2):] else f" `{shown_start(place)}`"
            raise Wrong(f"the host{shown} has a wrong character or a wrong port")
        self.port = int(found[2]) if found[2] else {"http": 80, "https": 443}[self.scheme]
        if self.port == 0:
            raise Wrong("the port 0 can't be called")
        self.host = found[1].strip("[]").lower()
        self.path = encode(match[3], is_location) or "/"
        self.query = encode(match[4] or "", is_location)

    def full(self):
        host = f"[{self.host}]" if ":" in self.host else self.host
        usual = {"http": 80, "https": 443}[self.scheme]
        return f"{self.scheme}://{host}{'' if self.port == usual else f':{self.port}'}{self.path}{self.query}"

    def follow(self, location):
        start = re.split("[/?#]", location)[0]
        if ":" in start:
            return Address(location, True)
        if location.startswith("//"):
            return Address(f"{self.scheme}:{location}", True)
        path, query = re.match(r"([^?#]*)(\?[^#]*)?", location, re.DOTALL).groups()
        new = copy.copy(self)
        if not path and query is None:
            return new
        if path:
            if not path.startswith("/"):
                path = self.path[: self.path.rfind("/") + 1] + path
            parts = []
            for part in path.split("/")[1:]:
                if part == "..":
                    parts = parts[:-1]
                elif part != ".":
                    parts.append(part)
            path = "/" + "/".join(parts)
            if re.search(r"/\.\.?$", location.split("?")[0].split("#")[0]) or re.fullmatch(r"\.\.?", re.split("[?#]", location)[0]):
                path = path.rstrip("/") + "/" if not parts else path + "/"
            new.path = encode(path, True)
        new.query = encode(query or "", True)
        return new


def address_line(text, *steps):
    line = f"address {text.encode().hex()}"
    for step in steps:
        line += " " + " ".join([step[0], *(value.encode().hex() for value in step[1:])])
    try:
        address = Address(text)
        for name, *values in steps:
            if name == "part":
                if not values[0]:
                    raise Wrong("a part of the path is empty")
                if values[0] in (".", ".."):
                    raise Wrong(f"`{values[0]}` can't be a part of the path")
                slash = "" if address.path.endswith("/") else "/"
                address.path += slash + urllib.parse.quote(values[0], safe="-._~")
            elif name == "query":
                query, text = address.query, "=".join(urllib.parse.quote(value, safe="-._~") for value in values)
                address.query = f"{query or '?'}{'' if query[-1:] in ('', '?', '&') else '&'}{text}"
            else:
                address = address.follow(values[0])
        return line, [f"{address.host} {address.port} {address.full()}"]
    except Wrong as wrong:
        return line, [f"wrong {wrong}"]


PLACES = ["example.com", "Example.COM", "a", "[::1]", "[::1]:8080", "a:80", "a:443", "a:", "127.0.0.1:3000", "a_b.c-d"]
PLACES += ["", "ä.de", "u:p@a", "a:0", "a:65536", "a:65535", "[1]", "[::1", "a b", "a\\", "[::1]a", ":80", "a:b", "a%41", "[::]:x"]
PARTS = ["a", "b", ".", "..", "", "a b", "ä", "%41", "%", "%2f", "a:b", "@", "x;y", "\\", "...", ".a", '"<>^`{|}', "+", "\n", "€"]


def random_address(rng):
    path = "".join("/" + rng.choice(PARTS) for _ in range(rng.randrange(4)))
    query = rng.choice(["", "", "?", "?a=1", "?a=1&", "?" + rng.choice(PARTS), "?a?b/c"])
    end = rng.choice(["", "", "", "#a", "#?b", "#%"])
    place = rng.choice(PLACES[: 10 if rng.random() < 0.8 else None])
    scheme = rng.choice(["https", "https", "http", "HTTPS", "ftp"]) if rng.random() < 0.3 else "https"
    return f"{scheme}://{place}{path}{query}{end}"


def random_location(rng):
    kind = rng.randrange(6)
    if kind == 0:
        return random_address(rng)
    if kind == 1:
        return rng.choice(["", "?", "?x", "#y", "//b/c", "///", "//b?x", "mailto:x", "https:", "https:/a", ":", "a:b", "http://b", "?#"])
    parts = "/".join(rng.choice(PARTS) for _ in range(rng.randrange(1, 6)))
    return rng.choice(["", "/"]) + parts + rng.choice(["", "", "?x=/../y", "#a/.."])


def random_addresses(rng):
    for _ in range(1500):
        steps = []
        for _ in range(rng.choice([0, 0, 1, 1, 2, 3])):
            kind = rng.choice(["part", "query", "follow"])
            if kind == "follow":
                steps.append((kind, random_location(rng)))
            else:
                values = [rng.choice([*PARTS, "a/../b", "a&b=c", "?", "#"]) for _ in range(1 if kind == "part" else 2)]
                steps.append((kind, *values))
        yield address_line(random_address(rng), *steps)


# Events, lines and texts -------------------------------------------------------------------------


def always(data):
    """Each byte that can't be a part of UTF-8 becomes a character of its own."""
    out = b""
    while data:
        try:
            return out + data.decode().encode()
        except UnicodeDecodeError as error:
            out += data[: error.start] + "\ufffd".encode()
            data = data[error.start + 1 :]
    return out


def split(data, ends_with_return):
    """Returns the lines with the place where each one ends, and what comes after the last one."""
    pattern = rb"\r\n|\r|\n" if ends_with_return else rb"\r?\n"
    lines, at = [], 0
    for end in re.finditer(pattern, data):
        # A `\r` ends a line of events at once, before anybody knows whether a `\n` comes.
        lines.append((data[at : end.start()], end.start() + 1 if ends_with_return else end.end()))
        at = end.end()
    return lines, data[at:]


def events_line(pieces):
    data = b"".join(pieces)
    lines, rest = split(data, True)
    found = []  # (how many bytes have to be there, event)
    fields, last = {}, b""

    def finish(at):
        nonlocal fields
        if "data" in fields:
            found.append((at, f"{(fields.get('event') or b'message').hex()},{b'\n'.join(fields['data']).hex()},{last.hex()}"))
        fields = {}

    for i, (line, at) in enumerate([*lines, *([(rest, len(data) + 1)] if rest else [])]):
        line = always(line)
        if i == 0 and line.startswith(b"\xef\xbb\xbf"):
            line = line[3:]
        if not line:
            finish(at)
            continue
        name, _, value = line.partition(b":")
        value = value[1:] if value.startswith(b" ") else value
        if name == b"data":
            fields.setdefault("data", []).append(value)
        elif name == b"event":
            fields["event"] = value
        elif name == b"id" and b"\0" not in value:
            last = value
    finish(len(data) + 1)
    want, size = ["events"], 0
    for piece in pieces:
        size += len(piece)
        want += [event for at, event in found if size - len(piece) < at <= size] + ["."]
    want += [event for at, event in found if at > size]
    return " ".join(["events", *(piece.hex() for piece in pieces)]), [" ".join(want)]


def lines_line(pieces):
    want, data, done = ["lines"], b"", 0
    for piece in pieces:
        data += piece
        lines, rest = split(data, False)
        want += [f"{always(line).hex()};" for line, _ in lines[done:]] + [str(len(rest))]
        done = len(lines)
    rest = split(data, False)[1]
    want += [always(rest).hex()] if rest else []
    return " ".join(["lines", *(piece.hex() for piece in pieces)]), [" ".join(want)]


def random_events(rng):
    texts = [b"data: a", b"data:b", b"data:  c", b"data", b"data:", b"event: x", b"event:", b"event", b"id: 7", b"id", b"id: \0"]
    texts += [b": hello", b":", b"retry: 5", b"other: 1", b"Data: 1", "data: ä€".encode(), b"data: \xff\xe4", b"\xef\xbb\xbfdata: m", b""]
    for _ in range(800):
        ends = rng.choice([[b"\n"], [b"\r\n"], [b"\r"], [b"\n", b"\r\n", b"\r"]])
        data = b"".join(rng.choice([*texts, b"", b""]) + rng.choice(ends) for _ in range(rng.randrange(12)))
        data += rng.choice([b"", b"", b"data: end"])
        yield events_line(cut(rng, data))
        yield lines_line(cut(rng, data))


def random_event_texts(rng):
    """What a server sends for an event."""
    def text(most):
        return "".join(rng.choice(["a", "b: ", "\n", "\r", "\r\n", "ä", " ", ":", "data: "]) for _ in range(rng.randrange(most)))

    for _ in range(300):
        name, data, last = rng.choice(["message", "", text(4)]), text(8), text(3)
        want = "".join(f"{field}: {re.sub('[\r\n]', '', value)}\n" for field, value in (("event", "" if name == "message" else name), ("id", last)) if value)
        want += "".join(f"data: {line}\n" for line in re.split("\r\n|\r|\n", data)) + "\n"
        yield " ".join(["event", *(part.encode().hex() for part in (name, data, last))]), [want.encode().hex()]


def random_texts(rng):
    good = ["a", "ä", "€", "😀", "\0"]
    for _ in range(300):
        data = b"".join(
            rng.choice(good).encode() if rng.random() < 0.6 else bytes([rng.choice(b"\xc0\xc2\xe0\xed\xef\xf0\xf4\xf5\xff\x80\x8f\x90\x9f\xa0\xbf")])
            for _ in range(rng.randrange(1, 9))
        )
        yield f"text {data.hex()}", [always(data).hex()]


# Fixed steps -------------------------------------------------------------------------------------


def every_byte_in_an_answer():
    """Each byte in each place of a short answer, in its place and before it."""
    chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nA:b\r\n\r\n2;x\r\nab\r\n0\r\nc:d\r\n\r\n"
    for data in [chunked, b"HTTP/1.0 200\r\nContent-Length: 12\r\n\r\nabcdefghijkl"]:
        for at in range(len(data)):
            for byte in range(256):
                yield answer_line([data[:at] + bytes([byte]) + data[at + 1 :]], ends=True)
                yield answer_line([data[:at] + bytes([byte]) + data[at:]])


def long_answers():
    """Answers around each limit."""
    start = b"HTTP/1.1 200 OK\r\n"
    for extra in (-1, 0, 1, 2):
        name = b"a: "
        room = MOST_BYTES - len(start) + 2 - len(name) + extra
        for end in (b"\r\n", b"\n", b""):
            yield answer_line([start + name + b"x" * room + end + b"Content-Length: 0\r\n\r\n"], ends=True)
            yield answer_line([start, name + b"x" * room, end], ends=True)
        lines = b"a:b\r\n" * (MOST_HEADERS + extra - 1)
        yield answer_line([start + lines + b"Content-Length: 0\r\n\r\n"])
        yield answer_line([b"HTTP/1.1 103 x\r\n\r\n" * (10 + extra) + start + b"Content-Length: 0\r\n\r\n"])
        body = b"x" * (1000 + extra)
        yield answer_line([start + f"Content-Length: {len(body)}\r\n\r\n".encode() + body], most=1000)
        yield answer_line([start + b"\r\n" + body], most=1000, ends=True)
        yield answer_line([start + b"\r\n", body[:500], body[500:]], most=1000, ends=True)
        head = start + b"Transfer-Encoding: chunked\r\n\r\n"
        yield answer_line([head + b"1\r\na\r\n" + f"{len(body) - 1:x}\r\n".encode() + body[1:] + b"\r\n0\r\n\r\n"], most=1000)
        waste = b";" + b"y" * (16384 + extra)
        yield answer_line([head + b"1" + waste + b"\r\na\r\n0\r\n\r\n"])
        yield answer_line([head + (b"1;" + b"y" * 100 + b"\r\na\r\n") * (163 + extra) + b"0\r\n\r\n"])
    for digits in (14, 15, 16, 17):
        yield answer_line([start + b"Transfer-Encoding: chunked\r\n\r\n" + b"0" * digits + b"\r\n\r\n"])
        yield answer_line([start + b"Transfer-Encoding: chunked\r\n\r\n" + b"f" * digits + b"\r\n\r\n"])


def odd_characters():
    """Bytes that are almost UTF-8: each first byte, with others around the limits of what can follow."""
    for first in range(0x7F, 0x100):
        for second in (0x7F, 0x80, 0x8F, 0x90, 0x9F, 0xA0, 0xBF, 0xC0):
            for rest in (b"", b"\x80", b"\x80\x80", b"\x80\x80\x80", b"\xbf\x7f", b"a"):
                data = bytes([first, second]) + rest
                yield f"text {data.hex()}", [always(data).hex()]


def long_lines():
    """One line that arrives in many pieces. If the reader looked at all of it each time, this would take seconds."""
    pieces = [b"x" * 100] * 40000
    sizes = " ".join(str(100 * (i + 1)) for i in range(len(pieces)))
    yield " ".join(["lines", *(piece.hex() for piece in pieces)]), [f"lines {sizes} {b''.join(pieces).hex()}"]


# For run_tests.py --------------------------------------------------------------------------------


def write_calls(folder, seed):
    """Writes `calls.txt`, and returns the lines that the program has to print. The seed can also be one of the functions
    above, which give the same steps each time."""
    import random

    if callable(seed):
        steps = list(seed())
    else:
        rng = random.Random(seed)
        steps = [*random_answers(rng), *random_addresses(rng), *random_events(rng), *random_event_texts(rng), *random_texts(rng)]
    with open(os.path.join(folder, "calls.txt"), "w") as f:
        f.writelines(line + "\n" for line, _ in steps)
    return [line for _, want in steps for line in want]


# What `answer.kr` and `address.kr` need. The other files of `http` use private functions of `std/net`, and nobody else
# gets those, not even a copy of the library with one more file.
FILES = "address answer bytes cookie events form headers method reader request status target url"
# The only thing in these files that needs one of the others.
ERROR_ANSWER = "Response.error(self.status.copy()).write(false, false)"


def copy_files(here, source):
    """Copies the part of `http` that needs nothing private of `std/net` into the folder `http` in `source`."""
    os.makedirs(os.path.join(source, "http"), exist_ok=True)
    for name in FILES.split():
        with open(os.path.join(here, "http", f"{name}.kr")) as f:
            text = f.read()
        if name == "request":
            assert text.count(ERROR_ANSWER) == 1, "request.kr answers in another way now"
            text = text.replace(ERROR_ANSWER, "[]")
        with open(os.path.join(source, "http", f"{name}.kr"), "w") as f:
            f.write(text)


def copy_of_http(here, folder):
    """Copies a part of the library, with the test program in the folder `http`. Returns the place of the program."""
    source = os.path.join(folder, "calls-source")
    copy_files(here, source)
    shutil.copy(os.path.join(here, "fuzz_calls.txt"), os.path.join(source, "http", "fuzz_calls.kr"))
    program = os.path.join(source, "main.kr")
    with open(program, "w") as f:
        f.write('import { try_calls } from "http"\n\nfn main() fails str { try try_calls() }\n')
    return program


def is_tidy(kraken, program):
    folder = os.path.dirname(program)
    done = subprocess.run([kraken, "fmt", "--check", folder], capture_output=True, text=True)
    return None if done.returncode == 0 else done.stdout + done.stderr

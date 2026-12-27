// Colours for Kraken code and compiler errors. Used by the docs and the playground.

const kraken = (() => {
  const words = new Set('struct enum fn let mut in if else when for while break continue return fails fail try true false none as pub import'.split(' '))
  // These are only special at the start of a line. Anywhere else they are ordinary names.
  const starts = /^(?:pub\s+)?(?:(?:trait|impl|const)\s+[A-Za-z_]|(?:test|extern)\s+")/
  const types = new Set('int float str bool char isize usize i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64'.split(' '))


  const safe = t => t.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;')
  const tag = (kind, t) => `<span class="${kind}">${safe(t)}</span>`

  // The pieces of a line, read the way the compiler does (src/lexer.rs). \u{...} has a largest
  // length here, because looking for a } that is not there would be slow in a long line.
  const string = /"[^"\\]*(?:\\.[^"\\]*)*"?/uy
  const char = /'(?:\\u\{[^}]{0,8}\}|\\.|[^'\\])'/uy
  const number = /(?:0[xX][\da-fA-F_]+|0[bB][01_]+|0[oO][0-7_]+|\d[\d_]*(?:\.\d[\d_]*)?(?:[eE][+-]?\d[\d_]*)?)(?:[A-Za-z]\w*)?/uy
  const word = /[A-Za-z_]\w*/uy
  const rest = /\s+|./uy
  const inText = /(?:[^"\\{}]+|\\u\{[^}]{0,8}\}|\\.|\{\{|\}\}?)+/uy   // in f"...", up to a value or the end
  const inLong = /(?:[^"\\]+|\\.|"(?!""))+/uy                               // in """...""", up to its end
  const inLongText = /(?:[^"\\{}]+|\\u\{[^}]{0,8}\}|\\.|"(?!"")|\{\{|\}\}?)+/uy   // in f"""...""", up to a value or its end
  const next = (pattern, line, at) => { pattern.lastIndex = at; return pattern.exec(line)?.[0] }

  const isStart = (t, line, at) => /^(?:trait|impl|const|test|extern)$/.test(t) && /^(?:pub\s+)?$/.test(line.slice(0, at)) && starts.test(line)

  // Reads code from `at` on, up to the end of the line or to the } of a value in f"...".
  // `depth` says in how many f"..." this code is. `open.count` says how many /* are still
  // open, and `open.long` which text over several lines: '"""' or 'f"""'.
  const readCode = (line, at, out, depth, open) => {
    const add = (kind, text) => { out.push({ kind, text, inside: depth > 0 }); at += text.length }
    let braces = 0
    while (at < line.length) {
      if (open.count || line.startsWith('/*', at)) { add('m', readNote(line, at, open)); continue }
      if (line.startsWith('//', at)) { add('m', line.slice(at)); break }
      if (!depth && (line.startsWith('"""', at) || line.startsWith('f"""', at))) {   // the text starts on the next line
        open.long = line[at] === 'f' ? 'f"""' : '"""'
        add('s', line.slice(at))
        break
      }
      if (line.startsWith('f"', at) && depth < 20) { at = readText(line, at, out, depth, open); continue }
      if (depth && line[at] === '{') braces++
      if (depth && line[at] === '}' && braces-- === 0) break
      let t
      if ((t = next(string, line, at) || next(char, line, at))) add('s', t)
      else if ((t = next(number, line, at))) add('n', t)
      else if ((t = next(word, line, at))) add(words.has(t) || isStart(t, line, at) ? 'k' : types.has(t) || /^[A-Z]/.test(t) ? 'y' : '', t)
      else add('', next(rest, line, at))
    }
    return at
  }

  // Reads f"...". The code inside {...} is read as code, and may hold strings of its own.
  const readText = (line, at, out, depth, open) => {
    let from = at
    const text = () => { if (at > from) out.push({ kind: 's', text: line.slice(from, at), inside: depth > 0 }) }
    at += 2
    while (at < line.length) {
      at += next(inText, line, at)?.length ?? 0
      if (line[at] !== '{') {
        if (at < line.length) at++   // the closing quote, or a \ at the end of the line
        break
      }
      text()
      out.push({ kind: '', text: '{', inside: true })
      from = at = readCode(line, at + 1, out, depth + 1, open)
      if (line[at] === '}') { out.push({ kind: '', text: '}', inside: true }); from = ++at }
    }
    text()
    return at
  }

  // Reads a line of a text over several lines, up to its closing """ or the end of the line.
  const readLong = (line, out, open) => {
    const values = open.long === 'f"""'
    let at = 0, from = 0
    const text = () => { if (at > from) out.push({ kind: 's', text: line.slice(from, at), inside: false }) }
    while (at < line.length) {
      at += next(values ? inLongText : inLong, line, at)?.length ?? 0
      if (line.startsWith('"""', at)) { at += 3; open.long = ''; break }
      if (line[at] !== '{') { at = line.length; break }   // a \ at the end of the line
      text()
      out.push({ kind: '', text: '{', inside: true })
      from = at = readCode(line, at + 1, out, 1, open)
      if (line[at] === '}') { out.push({ kind: '', text: '}', inside: true }); from = ++at }
    }
    text()
    return at
  }

  // Reads a block comment, which may hold others, up to its end or the end of the line.
  const readNote = (line, at, open) => {
    const from = at
    do {
      const two = line.slice(at, at + 2)
      if (two === '/*') open.count++
      if (two === '*/') open.count--
      at += two === '/*' || two === '*/' ? 2 : 1
    } while (at < line.length && open.count)
    return line.slice(from, at)
  }

  // For each line of a program its pieces: { kind, text, inside }. `kind` is the colour, and
  // `inside` is true for code in f"{...}".
  const read = program => {
    const open = { count: 0, long: '' }
    return program.split('\n').map(line => {
      const out = []
      readCode(line, open.long ? readLong(line, out, open) : 0, out, 0, open)
      return out
    })
  }

  // Pieces of a line as HTML.
  const paint = pieces => pieces.map(p => p.kind ? tag(p.kind, p.text) : safe(p.text)).join('')

  // What the compiler says, as HTML.
  const error = text => text.split('\n').map(line => {
    let m
    if ((m = line.match(/^(error|warning)(:.*)$/))) return tag('k', m[1]) + safe(m[2])
    if (/^\s*-->/.test(line)) return tag('d', line)
    if ((m = line.match(/^(\s*\|)(.*)$/))) {   // the marks under a line: ^^^^ for the mistake, ---- for other places
      return tag('d', m[1]) + m[2].split(/(\^+|(?<=\s)-+(?=\s|$))/).filter(Boolean)
        .map(p => /^\^+$/.test(p) ? tag('k', p) : /^-+$/.test(p) ? tag('d', p) : safe(p)).join('')
    }
    if ((m = line.match(/^(\s*\d*\s*\|)(.*)$/))) return tag('d', m[1]) + safe(m[2])
    if ((m = line.match(/^(\s*=)( )help(.*)$/))) return tag('d', m[1]) + m[2] + tag('h', 'help') + safe(m[3])
    return safe(line)
  }).join('\n')

  // The line, column and length of the place an error points at, or null.
  const place = text => {
    const m = text.match(/-->\s*\S+?:(\d+):(\d+)/)
    const marks = text.match(/^ *\|[^^\n]*(\^+)/m)
    return m && { line: +m[1], column: +m[2], length: marks ? marks[1].length : 1 }
  }

  return { read, paint, error, place, safe }
})()

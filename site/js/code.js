// Colours for Kraken code and compiler errors. Used by the docs and the playground.

const kraken = (() => {
  const words = new Set('struct enum fn let mut in if else when for while break continue return fails fail try true false none as pub import'.split(' '))
  const types = new Set('int float str bool char isize usize i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64'.split(' '))
  const parts = /\/\/.*|f?"(?:[^"\\]|\\.)*"|[A-Za-z_]\w*|\d[\d_]*(?:\.\d+)?|\s+|./gu

  const safe = t => t.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;')
  const tag = (kind, t) => `<span class="${kind}">${safe(t)}</span>`

  // One line of Kraken as HTML. The code inside f"{...}" is coloured as code.
  const color = line => (line.match(parts) || []).map(t => {
    if (t.startsWith('//')) return tag('m', t)
    if (t.startsWith('f"')) {
      return t.split(/(\{[^{}]*\})/).filter(Boolean)
        .map(p => /^\{.+\}$/.test(p) ? '{' + color(p.slice(1, -1)) + '}' : tag('s', p)).join('')
    }
    if (t.length > 1 && t.endsWith('"')) return tag('s', t)
    if (/^\d/.test(t)) return tag('n', t)
    if (words.has(t)) return tag('k', t)
    if (types.has(t) || /^[A-Z]/.test(t)) return tag('y', t)
    return safe(t)
  }).join('')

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

  return { color, error, place, safe }
})()

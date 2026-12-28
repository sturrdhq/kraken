// Makes the plain HTML from Markdown look like the design, and links the code in it to the reference.
// Without this file the pages stay readable as they are.

// Every page, heading and library function, made by scripts/build-docs.py. js/docs-search.js uses it too.
const docsIndex = fetch('../js/docs-index.json').then(r => r.ok ? r.json() : Promise.reject(r.status))
docsIndex.catch(() => {})   // the pages work without it

{
  const body = document.querySelectorAll('.body')
  const here = location.pathname.split('/').pop()
  const make = (tag, name, text) => Object.assign(document.createElement(tag), name && { className: name }, text && { textContent: text })

  // ---- Links from code to the reference ----

  const blank = piece => !piece.text.trim()
  const isWord = piece => piece && piece.kind !== 's' && piece.kind !== 'm' && /^[A-Za-z_]\w*$/.test(piece.text)
  const capital = /^[A-Z]/

  // Finds what the words of a program mean and puts the place in the docs on each piece, as `to`, with a name for
  // it, as `as`. If a word could mean two things, it gets no link.
  const link = (code, lines, { entries, terms, std }) => {
    const names = {}      // a name from an import: Set -> collections.Set, or os -> os
    const modules = new Set()
    for (const [, list, module, as] of code.matchAll(/^\s*import\s+(?:(\{[^}]*\}|[\w ]+?)\s+from\s+)?"std\/(\w+)"(?:\s+as\s+(\w+))?/gm)) {
      modules.add(module)
      if (!list) { names[as || module] = module; continue }
      for (const item of list.replace(/[{}]/g, '').split(',')) {
        const [name, , other] = item.trim().split(/\s+/)
        if (name) names[other || name] = `${module}.${name}`
      }
    }
    // The type of a variable, if its declaration shows it: `let set = Set.new()` or `out: Sender[int]`.
    const kinds = {}
    const full = type => names[type.split('.')[0]] && [names[type.split('.')[0]], ...type.split('.').slice(1)].join('.')
    const made = { 'sync.mutex': 'sync.Mutex', 'sync.shared': 'sync.Shared', 'sync.channel': 'sync.Channel' }
    for (const [, name, type] of code.matchAll(/(\w+):\s*&?(?:mut )?([\w.]+)/g)) if (full(type)) kinds[name] = full(type)
    for (const [, name, value] of code.matchAll(/let (?:mut )?(\w+) = (?:try )?([\w.]+)[[(]/g)) {
      const parts = value.split('.')
      const kind = made[full(value)] || (parts.length > 1 && full(parts.slice(0, -1).join('.')))
      if (kind && std[kind]) kinds[name] = kind
    }
    // The same for the built-in types, by their page: `let xs = [1, 2]` or `text: &str`.
    const places = link.places ??= new Set(entries.map(e => e[1]))
    const top = text => { let depth = 0; for (const c of text) { if (c === '[') depth++; if (c === ']') depth--; if (depth === 1 && c === ':') return 'maps' } return 'lists' }
    const pageOf = type => {
      type = type.trim().replace(/^&?(mut )?/, '').replace(/ from .*/, '')
      if (/\?$/.test(type)) return 'optionals'
      if (/^\[[^\]]*;[^\]]*\]$/.test(type)) return null
      if (type[0] === '[') return top(type)
      return /^&?str$/.test(type) ? 'text' : /^([iu]\d+|int|[iu]size)$/.test(type) ? 'integers' : /^(float|f32|f64)$/.test(type) ? 'floats' : null
    }
    const built = {}
    const say = (name, page) => { built[name] = name in built && built[name] !== page ? null : page }
    for (const [, name, type] of code.matchAll(/\b(\w+): ((?:&?(?:mut )?)(?:\[[^\n]*?\](?=[,)\s?])\??|[\w&]+\??))/g)) say(name, pageOf(type))
    for (const [, name, value] of code.matchAll(/let (?:mut )?(\w+) = (.+)$/gm)) {
      const v = value.replace(/\s*\/\/.*$/, '')
      if (/^\[.*;[^,]*\]$/.test(v)) say(name, null)
      else if (/^\[.*\]$/.test(v) && !/\]\.\w/.test(v)) say(name, top(v))
      else if (/^(str\([^()]*\)|f?"(?:[^"\\]|\\.)*")$/.test(v)) say(name, 'text')
      else say(name, null)
    }
    const own = new Set([...code.matchAll(/\bfn (\w+)/g)].map(m => m[1]))   // functions of the program itself
    const methods = name => Object.keys(std).filter(k => k.split('.').length === 3 && k.endsWith(`.${name}`) && modules.has(k.split('.')[0]))

    lines.forEach(pieces => {
      const solid = pieces.filter(p => !blank(p))
      const words = solid.map(p => p.text)
      const from = words[0] === 'import' || (words[0] === '}' && words[1] === 'from')
      solid.forEach((p, i) => {
        const t = p.text, before = words[i - 1], after = words[i + 1]
        const to = (place, as) => { if (place) { p.to = place; p.as = as || t } }
        if (p.kind === 's' && /^f?"""$/.test(t)) return to(terms[t], t)
        if (p.kind === 's') return t.startsWith('f"') && to(terms['f"'], 'f"..."')
        if (p.kind === 'm') return
        if (t === '&' && before !== '&' && after !== '&' && pieces[pieces.indexOf(p) + 1] === solid[i + 1]) {
          return after === 'mut' ? to(terms['&mut'], '&mut') : to(terms['&'], '&')
        }
        if (t === '?' && pieces[pieces.indexOf(p) - 1] === solid[i - 1]) return to(terms['?'], 'T?')
        if (t === '.' && (before === '.' || after === '.')) return to(terms['..'], '..')
        if (!isWord(p)) return

        if (before === '.' && words[i - 2] !== '.') {
          const owner = words[i - 2]
          if (owner === 'str' || owner === 'char') return to(terms[`${owner}.${t}`], `${owner}.${t}`)
          const outer = words[i - 3] === '.' && names[words[i - 4]] ? `${names[words[i - 4]]}.${owner}` : null
          const known = std[`${outer}.${t}`] ? `${outer}.${t}` : std[`${names[owner]}.${t}`] ? `${names[owner]}.${t}` : null
          if (known) return to(std[known], known)
          if (after !== '(' && after !== '[') return
          if (kinds[owner]) { const k = `${kinds[owner]}.${t}`; return to(std[k], k) }
          if (own.has(t) || capital.test(owner)) return
          const page = solid[i - 2]?.kind === 's' ? 'text' : built[owner]
          if (page && places.has(`ref-${page}.html#${t}`)) return to(`ref-${page}.html#${t}`, `.${t}`)
          const found = methods(t)
          if (terms[`.${t}`] && !found.length) return to(terms[`.${t}`], `.${t}`)
          if (!terms[`.${t}`] && found.length === 1) return to(std[found[0]], found[0])
          if (owner === 'receiver' || owner === 'sender') { const k = `sync.${owner[0].toUpperCase()}${owner.slice(1)}.${t}`; return to(std[k], k) }
          return
        }
        if (after === ':' && p.kind !== 'k') return                                   // a field or a parameter
        if (from) {
          if (t === 'import' || t === 'from') return to(terms.import, 'import')
          return names[t]?.includes('.') && to(std[names[t]], names[t])
        }
        if (names[t]) return names[t].includes('.') ? to(std[names[t]], names[t]) : after === '.' && to(`std-${names[t]}.html`, `std/${names[t]}`)
        if (t === 'else' && before !== '}') {
          return isWord(solid[i + 1]) && words[i + 2] === '{' && !['return'].includes(after) ? to('ref-errors.html#else', 'else err') : to('ref-optionals.html#else', 'a else b')
        }
        if (before === 'fn') return ['main', 'equals', 'next', 'close'].includes(t) && to(terms[t], t === 'close' ? 'auto fn close' : `fn ${t}`)
        if (['main', 'equals', 'next', 'close'].includes(t)) return
        if (['const', 'extern'].includes(t)) return i < 2 && to(terms[t])
        if (t === 'test') return i === 0 && solid[1]?.kind === 's' && to(terms[t])
        if (t === 'auto') return after === 'fn' && to(terms[t], 'auto fn close')
        if (t === 'from') return i > 0 && to(terms[t])
        if (['print', 'assert', 'replace', 'read_file'].includes(t)) return after === '(' && !own.has(t) && to(terms[t], `${t}`)
        if (p.kind === 'k' || p.kind === 'y' || t === 'str' || t === 'self') to(terms[t])
      })
    })
  }

  // The links under a program: the library first, then what isn't in every program anyway.
  const common = new Set('fn let mut if else return print true false import struct main self int str float bool char usize u8 .. & break continue for in'.split(' ').concat('fn main'))
  const uses = lines => {
    const seen = new Map()
    for (const p of lines.flat()) {
      if (!p.to || common.has(p.as) || (here.startsWith('ref-') && p.to.split('#')[0] === here) || seen.has(p.to)) continue
      seen.set(p.to, p.as)
    }
    const all = [...seen].map(([to, as]) => ({ to, as }))
    const rank = u => u.to.startsWith('std-') ? 0 : u.as.startsWith('.') ? 1 : 2
    return all.filter(u => !(u.as.startsWith('std/') && all.some(o => o !== u && o.to.startsWith(u.to)))).sort((a, b) => rank(a) - rank(b)).slice(0, 8)
  }

  const paint = pieces => pieces.map(p => p.to
    ? `<a class="ref ${p.kind}" href="${p.to}" tabindex="-1">${kraken.safe(p.text)}</a>`
    : kraken.paint([p])).join('')

  // ---- Programs ----

  // "own 11-12, own 19-23 20 21 22, lent 3-5": an owner from line 11 to 12, one from 19 to 23
  // that is lent out on lines 20 to 22, and a borrow from line 3 to 5.
  const arms = text => {
    const at = {}
    for (const arm of (text || '').split(',')) {
      const [kind, span, ...rings] = arm.trim().split(/\s+/)
      if (!span) continue
      const [from, to] = span.split('-').map(Number)
      for (let n = from; n <= to; n++) {
        at[n] = [kind, n === from && 'from', n === to && 'to', rings.includes(String(n)) && 'ring'].filter(Boolean).join(' ')
      }
    }
    return at
  }

  const isNote = piece => piece?.kind === 'm' && piece.text.startsWith('//')

  // Whether a comment follows the code on this line.
  const hasNote = pieces => isNote(pieces.at(-1)) && !pieces.slice(0, -1).every(blank)

  // Long lines may break after a comma, before "else" and before a comment, but not inside a string.
  // A part that is longer than a row on a phone takes the rest with it, which would stand next to it otherwise.
  const row = (pieces, n, arm, bad) => {
    pieces = [...pieces]
    const indent = pieces[0] && blank(pieces[0]) ? pieces.shift().text : ''
    const note = isNote(pieces.at(-1)) ? pieces.pop() : null
    const gap = note && pieces.length && blank(pieces.at(-1)) ? pieces.pop().text : ''
    const parts = pieces.length ? [[]] : []
    pieces.forEach((p, i) => {
      const before = pieces[i - 1]
      const afterComma = i > 1 && blank(before) && pieces[i - 2].text === ','
      const beforeElse = i > 1 && blank(before) && p.text === 'else'
      const isLong = parts.at(-1).reduce((size, q) => size + q.text.length, 0) > 40
      if (!p.inside && !isLong && (afterComma || beforeElse)) parts.push([])
      parts.at(-1).push(p)
    })
    const code = parts.map(p => `<span>${paint(p)}</span>`).join('')
    const last = note ? `<span class="note">${kraken.paint([note])}</span>` : ''
    return `<span class="ln${bad ? ' bad' : ''}" data-n="${n}"><i class="${arm || ''}"></i><span class="tx" style="--in:${indent.length}ch">${indent}${code}${gap}${last}</span></span>`
  }

  // The address of the playground with this program in it, as js/playground.js reads it.
  const playground = async text => {
    const zipped = new Blob([text]).stream().pipeThrough(new CompressionStream('deflate-raw'))
    const bytes = new Uint8Array(await new Response(zipped).arrayBuffer())
    const code = btoa(Array.from(bytes, b => String.fromCharCode(b)).join(''))
    return `../playground.html#code=${code.replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '')}`
  }

  // Some examples are only the inside of `main`. Others, such as those with several files, can't run alone.
  const whole = text => {
    if (/^\s*\/\/ file:/m.test(text)) return null
    // These only work on somebody's own computer: C functions, files, other programs and the network.
    if (/\bextern\b|^import .*"std\/(exec|fs|net|tls)"|\.listen\(|\bhttp\.get\(|\bCall\.\w+\(/m.test(text)) return null
    if (/^fn main\b/m.test(text)) return text
    if (/^(pub |fn |struct |enum |import |const |test |extern )/m.test(text)) return null
    return `fn main() {\n${text.replace(/^(?=.)/gm, '    ')}\n}\n`
  }

  const program = pre => {
    const lines = pre.textContent.replace(/\n$/, '').split('\n')
    const print = /^\s*\/\/>\s?/   // the same as in scripts/check-docs.py
    const code = lines.filter(l => !print.test(l))
    const prints = lines.filter(l => print.test(l)).map(l => l.replace(print, ''))
    while (code.length && !code.at(-1).trim()) code.pop()
    const text = code.join('\n')

    const next = pre.nextElementSibling
    const said = next?.querySelector(':scope > .language-text')?.textContent.trimEnd()
    const isError = said?.startsWith('error')
    const bad = isError && kraken.place(said)?.line
    const at = arms(pre.dataset.arms)

    const box = make('div', 'example')
    pre.replaceWith(box)
    pre.className = 'code'
    pre.tabIndex = 0
    const read = kraken.read(text)
    if (read.some((pieces, i) => code[i].length > 47 && hasNote(pieces))) pre.classList.add('under')
    const draw = () => { pre.innerHTML = `<code>${read.map((pieces, i) => row(pieces, i + 1, at[i + 1], bad === i + 1)).join('')}</code>` }
    draw()

    const bar = make('div', 'bar')
    const copy = make('button', '', 'Copy')
    copy.type = 'button'
    copy.addEventListener('click', async () => {
      const done = await navigator.clipboard.writeText(`${text}\n`).then(() => true, () => false)
      copy.textContent = done ? 'Copied' : 'Not copied'
      setTimeout(() => { copy.textContent = 'Copy' }, 1500)
    })
    bar.append(copy)
    const runs = whole(text)
    if (runs && 'CompressionStream' in window) {
      const run = make('a', '', 'Run')
      run.title = 'Open in the playground'
      run.href = '../playground.html'
      playground(runs).then(address => { run.href = address }, () => {})
      bar.append(run)
    }
    box.append(bar, pre)

    const panel = (name, html) => {
      const out = make('pre', 'said ink')
      out.dataset.name = name
      out.innerHTML = `<code>${html}</code>`
      box.append(out)
    }
    if (isError) { next.remove(); panel('Compiler', kraken.error(said)) }
    if (prints.length) panel('Output', prints.map(kraken.safe).join('\n'))

    docsIndex.then(index => {
      link(text, read, index)
      draw()
      const all = uses(read)
      if (!all.length) return
      const list = make('p', 'uses', 'Reference:')
      for (const { to, as } of all) {
        const a = make('a', '', as)
        a.href = to
        list.append(a)
      }
      box.append(list)
    }, () => {})
  }

  // The signature of a function in the reference.
  const signature = code => {
    const read = kraken.read(code.textContent.replace(/\n$/, ''))
    const draw = () => { code.innerHTML = read.map(paint).join('\n') }
    code.parentElement.classList.add('sig')
    draw()
    docsIndex.then(index => {
      const module = here.match(/^std-(\w+)\.html$/)?.[1]
      for (const p of read.flat()) {
        if (p.kind !== 'y' && p.kind !== 'k') continue
        const place = module && index.std[`${module}.${p.text}`]
        if (place) p.to = place
        else if (p.kind === 'y' && index.terms[p.text]) p.to = index.terms[p.text]
      }
      draw()
    }, () => {})
  }

  const others = { sh: /(^|\s)#.*$/, toml: /(^|\s)#.*$/, lua: /--.*$/, json: /$^/ }
  const other = (code, note) => {
    code.innerHTML = code.textContent.split('\n').map(line => {
      const at = line.search(note)
      const text = at < 0 ? line : line.slice(0, at)
      const html = kraken.safe(text).replace(/"[^"]*"/g, s => `<span class="s">${s}</span>`)
      return html + (at < 0 ? '' : `<span class="m">${kraken.safe(line.slice(at))}</span>`)
    }).join('\n')
  }

  for (const part of body) {
    part.querySelectorAll('pre > .language-kraken').forEach(code => program(code.parentElement))
    part.querySelectorAll('pre > .language-api').forEach(signature)
    for (const [name, note] of Object.entries(others)) {
      part.querySelectorAll(`pre > .language-${name}`).forEach(code => other(code, note))
    }
    part.querySelectorAll('pre > .language-text').forEach(code => {
      if (!code.textContent.startsWith('error')) return
      code.innerHTML = kraken.error(code.textContent)
      code.parentElement.classList.add('said', 'ink')
      code.parentElement.dataset.name = 'Compiler'
    })
    part.querySelectorAll(':not(pre) > code').forEach(code => {
      if (code.textContent.length <= 25) code.classList.add('nb')
    })
    // On phones the cells of a row are under each other. With three or more columns, each one gets its name in front.
    part.querySelectorAll('table').forEach(table => {
      const names = [...table.querySelectorAll('th')].map(th => th.textContent)
      if (names.length < 3) return
      table.querySelectorAll('tbody tr').forEach(tr => [...tr.cells].forEach((td, i) => { td.dataset.label = names[i] }))
    })
    part.querySelectorAll(':is(h2, h3, h4)[id]').forEach(h => {
      const a = make('a', 'anchor', '#')
      a.href = `#${h.id}`
      a.setAttribute('aria-label', `Link to “${h.textContent}”`)
      h.append(a)
    })
  }

  // The page got longer since the browser went to the place in the address. Go there again, unless the visitor
  // has moved on.
  {
    let moved = false
    for (const kind of ['wheel', 'touchmove', 'keydown', 'pointerdown']) addEventListener(kind, () => { moved = true }, { once: true, passive: true })
    const back = () => {
      const place = location.hash.length > 1 && document.getElementById(decodeURIComponent(location.hash.slice(1)))
      if (place && !moved) place.scrollIntoView({ behavior: 'instant' })
    }
    back()
    docsIndex.then(back, () => {})
    document.fonts?.ready.then(back)
    addEventListener('load', back)
  }

  // ---- The lists at both sides ----

  // The list of pages starts at the open one.
  const pages = document.getElementById('docs-pages')
  const open = pages.querySelector('[aria-current]')
  if (open && pages.scrollHeight > pages.clientHeight) pages.scrollTop = open.offsetTop - pages.clientHeight / 2
  const part = here.match(/^(ref|std|tool)-/)?.[0] ?? 'getting-'
  document.querySelector(`.tabs [href^="${part}"]`)?.setAttribute('aria-current', 'true')

  // On this page: the server lists the sections. Their parts come under them.
  const toc = document.querySelector('.toc')
  const entries = [...toc.querySelectorAll('li')]
  const sections = entries.map(li => ({ li, head: document.getElementById(decodeURIComponent(li.querySelector('a').hash.slice(1))), parts: [] }))
  for (const { head, li, parts } of sections) {
    const list = make('ol')
    for (let el = head?.nextElementSibling; el && el.tagName !== 'H2'; el = el.nextElementSibling) {
      if (el.tagName !== 'H3' || !el.id) continue
      const item = make('li')
      const a = make('a', '', el.firstChild === el.lastChild ? el.textContent : el.textContent.replace(/#$/, ''))
      a.href = `#${el.id}`
      item.append(a)
      list.append(item)
      parts.push({ a, head: el })
    }
    if (parts.length) li.append(list)
  }
  toc.classList.toggle('long', sections.reduce((n, s) => n + 1 + s.parts.length, 0) > 26)

  // Mark the section that is being read.
  const line = () => document.querySelector('.top').offsetHeight + 100
  const last = list => list.findLast(s => s.head && s.head.getBoundingClientRect().top < line())
  const mark = () => {
    const atEnd = scrollY > 0 && scrollY + innerHeight >= document.documentElement.scrollHeight - 2
    const on = atEnd ? sections.at(-1) : last(sections) ?? sections[0]
    for (const s of sections) {
      s.li.classList.toggle('on', s === on)
      s.li.firstElementChild.toggleAttribute('aria-current', s === on)
      const inner = s === on ? last(s.parts) : null
      for (const p of s.parts) p.a.classList.toggle('on', p === inner)
    }
    const shown = on.li.querySelector('a.on') ?? on.li.firstElementChild
    const list = on.li.parentElement
    if (list.scrollHeight > list.clientHeight + 4) {
      const at = shown.getBoundingClientRect(), box = list.getBoundingClientRect()
      if (at.top < box.top || at.bottom > box.bottom - 20) list.scrollTop += at.top - box.top - box.height / 3
    }
  }
  if (sections.length) {
    let waiting = false
    addEventListener('scroll', () => {
      if (waiting) return
      waiting = true
      requestAnimationFrame(() => { waiting = false; mark() })
    }, { passive: true })
    mark()
  }
}

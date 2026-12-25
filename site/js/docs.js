// Makes plain code blocks from Markdown look like the design. Without this file they stay readable as they are.

const body = document.querySelectorAll('.body')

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

const blank = piece => !piece.text.trim()
const isNote = piece => piece?.kind === 'm' && piece.text.startsWith('//')

// Whether a comment follows the code on this line.
const hasNote = pieces => isNote(pieces.at(-1)) && !pieces.slice(0, -1).every(blank)

// Long lines may break after a comma, before "else" and before a comment, but not inside a string.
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
    if (!p.inside && (afterComma || beforeElse)) parts.push([])
    parts.at(-1).push(p)
  })
  const code = parts.map(p => `<span>${kraken.paint(p)}</span>`).join('')
  const last = note ? `<span class="note">${kraken.paint([note])}</span>` : ''
  return `<span class="ln${bad ? ' bad' : ''}" data-n="${n}"><i class="${arm || ''}"></i><span class="tx" style="--in:${indent.length}ch">${indent}${code}${gap}${last}</span></span>`
}

const program = pre => {
  const lines = pre.textContent.replace(/\n$/, '').split('\n')
  const print = /^\s*\/\/>\s?/   // the same as in scripts/check-docs.py
  const code = lines.filter(l => !print.test(l))
  const prints = lines.filter(l => print.test(l)).map(l => l.replace(print, ''))
  while (code.length && !code.at(-1).trim()) code.pop()

  const next = pre.nextElementSibling
  const said = next?.querySelector(':scope > .language-text')?.textContent.trimEnd()
  const isError = said?.startsWith('error')
  const bad = isError && kraken.place(said)?.line
  const at = arms(pre.dataset.arms)

  const box = document.createElement('div')
  box.className = 'example'
  pre.replaceWith(box)
  pre.className = 'code'
  pre.tabIndex = 0
  const read = kraken.read(code.join('\n'))
  if (read.some((pieces, i) => code[i].length > 47 && hasNote(pieces))) pre.classList.add('under')
  pre.innerHTML = `<code>${read.map((pieces, i) => row(pieces, i + 1, at[i + 1], bad === i + 1)).join('')}</code>`
  box.append(pre)

  const panel = html => {
    const out = document.createElement('pre')
    out.className = 'said ink'
    out.innerHTML = `<code>${html}</code>`
    box.append(out)
  }
  if (isError) { next.remove(); panel(kraken.error(said)) }
  if (prints.length) panel(prints.map(kraken.safe).join('\n'))
}

const others = { sh: /(^|\s)#.*$/, lua: /--.*$/, json: /$^/ }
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
  for (const [name, note] of Object.entries(others)) {
    part.querySelectorAll(`pre > .language-${name}`).forEach(code => other(code, note))
  }
  part.querySelectorAll('pre > .language-text').forEach(code => {
    if (!code.textContent.startsWith('error')) return
    code.innerHTML = kraken.error(code.textContent)
    code.parentElement.classList.add('said', 'ink')
  })
  part.querySelectorAll(':not(pre) > code').forEach(code => {
    if (code.textContent.length <= 25) code.classList.add('nb')
  })
  // On phones a row becomes a card. Tables with three or more columns get the column names in front.
  part.querySelectorAll('table').forEach(table => {
    const names = [...table.querySelectorAll('th')].map(th => th.textContent)
    if (names.length < 3) return
    table.querySelectorAll('tbody tr').forEach(tr => [...tr.cells].forEach((td, i) => {
      if (i < names.length - 1) td.dataset.label = names[i]
    }))
  })
}

// Mark the section that is being read.
const entries = [...document.querySelectorAll('.toc li')]
const heads = entries.map(li => document.getElementById(decodeURIComponent(li.querySelector('a').hash.slice(1))))
const mark = () => {
  let on = heads.findLastIndex(h => h && h.getBoundingClientRect().top < innerHeight * .35)
  if (on < 0) on = 0
  if (scrollY > 0 && scrollY + innerHeight >= document.documentElement.scrollHeight - 2) on = entries.length - 1
  entries.forEach((li, i) => {
    li.classList.toggle('on', i === on)
    li.firstElementChild.setAttribute('aria-current', i === on)
  })
}
if (entries.length) {
  let waiting = false
  addEventListener('scroll', () => {
    if (waiting) return
    waiting = true
    requestAnimationFrame(() => { waiting = false; mark() })
  }, { passive: true })
  mark()
}

// "/" goes to the search field.
const find = document.querySelector('.find input')
document.addEventListener('keydown', e => {
  if (e.key !== '/' || e.metaKey || e.ctrlKey || e.altKey || e.target.closest?.('input, textarea')) return
  if (!find.offsetParent) document.querySelector('.find-btn').click()
  e.preventDefault()
  find.focus()
})

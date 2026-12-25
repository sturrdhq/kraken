// The playground page. It talks to the server in two places only: POST api/run and POST api/fmt.

const $ = id => document.getElementById(id)
const page = document.body
const code = $('code'), paint = document.querySelector('.paint'), result = $('result')
const isMac = /Mac|iPhone|iPad/.test(navigator.platform)
const small = matchMedia('(max-width: 899px)')
const short = t => t.replace(/\n+$/, '')   // the editor leaves out the line break at the end of the file

const words = {
  idle: 'Ready', running: 'Running...', ok: 'Done', error: 'Compile error', crash: 'Runtime error',
}
const say = {
  nothing: 'Ran cleanly with zero output.',
  slow: 'Stopped: this took too long to finish.',
  cut: 'Output got cut off — that was a lot of text.',
  busy: "Playground's busy right now. Give it a sec and try again.",
  down: "Can't reach the playground server. Check your connection.",
  fix: 'Fix the syntax error first, then hit Format again.',
}

// ---- The editor ----

let mistake = null   // { line, column, length } of the error the compiler pointed at

const draw = () => {
  const at = code.value.slice(0, code.selectionStart).split('\n').length
  paint.innerHTML = kraken.read(code.value).map((pieces, i) => {
    const bad = mistake?.line === i + 1
    const wave = bad ? `<i class="wave" style="--from:${mistake.column - 1};--len:${mistake.length}"></i>` : ''
    return `<span class="row${bad ? ' bad' : i + 1 === at && !mistake ? ' on' : ''}" data-n="${i + 1}">${kraken.paint(pieces)}${wave}</span>`
  }).join('')
}

const type = text => {
  // execCommand keeps undo working; setRangeText is for browsers without it.
  if (!document.execCommand('insertText', false, text)) {
    code.setRangeText(text, code.selectionStart, code.selectionEnd, 'end')
    code.dispatchEvent(new Event('input'))
  }
}

// Replaces the whole program. Undo brings the old one back.
const replace = text => {
  if (small.matches) { code.value = text; edited() }
  else { code.focus(); code.select(); type(text) }
}

// Keeps the program while the tab is open. Some browsers refuse that, for example in a
// private window, and then the page works without it.
const keep = () => {
  try { sessionStorage.setItem('program', JSON.stringify({ code: code.value, file: $('file').textContent })) } catch {}
}
const kept = () => {
  try { return JSON.parse(sessionStorage.getItem('program')) } catch { return null }
}

const load = text => {
  replace(short(text))
  code.setSelectionRange(0, 0)
  code.closest('.scroll').scrollTo(0, 0)
  draw()
}

const edited = () => {
  mistake = null
  $('format').textContent = 'Format'
  keep()
  draw()
}

let leaving = false   // Escape, then Tab, moves on to the next control
code.addEventListener('keydown', e => {
  if ((e.metaKey || e.ctrlKey) && e.key === 'Enter') return
  if (e.key === 'Escape') { leaving = true; return }
  const { selectionStart: from, selectionEnd: to, value } = code
  const start = value.lastIndexOf('\n', from - 1) + 1
  if (e.key === 'Tab' && !leaving) {
    e.preventDefault()
    if (from === to && !e.shiftKey) type(' '.repeat(4 - (from - start) % 4))
    else {
      const old = value.slice(start, to)
      const text = e.shiftKey ? old.replace(/^ {1,4}/gm, '') : old.replace(/^(?=.)/gm, '    ')
      if (text === old) return
      code.setSelectionRange(start, to)
      type(text)
      if (from !== to) code.setSelectionRange(start, start + text.length)
    }
  }
  if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) {
    e.preventDefault()
    const indent = value.slice(start, from).match(/^ */)[0]
    type('\n' + indent + (value[from - 1] === '{' ? '    ' : ''))
  }
  leaving = false
})
code.addEventListener('input', edited)
document.addEventListener('selectionchange', () => { if (document.activeElement === code) draw() })

// ---- The output ----

const show = (state, html) => {
  page.dataset.state = state
  $('status').textContent = words[state]
  if (html !== undefined) { result.innerHTML = html; result.scrollTo(0, 0) }
}
const text = t => t ? `<pre>${kraken.safe(short(t))}</pre>` : ''
const line = t => `<p>${kraken.safe(t)}</p>`

const pane = name => {
  page.dataset.show = name
  for (const t of document.querySelectorAll('.tabs [role="tab"]')) {
    t.setAttribute('aria-selected', t.id === `tab-${name}`)
    t.tabIndex = t.id === `tab-${name}` ? 0 : -1
  }
}
$('tab-code').addEventListener('click', () => pane('code'))
$('tab-output').addEventListener('click', () => pane('output'))
document.querySelector('.tabs').addEventListener('keydown', e => {
  if (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight') return
  pane(page.dataset.show === 'code' ? 'output' : 'code')
  $(`tab-${page.dataset.show}`).focus()
})
pane('code')

const point = error => {
  mistake = kraken.place(error)
  draw()
}

// Returns the answer, or null after telling the visitor what went wrong.
const ask = async address => {
  try {
    const answer = await fetch(address, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ file: $('file').textContent, code: short(code.value) + '\n' }),
    })
    if (answer.status === 429 || answer.status === 503) { show('idle', line(say.busy)); return null }
    if (!answer.ok) throw new Error(answer.status)
    return await answer.json()
  } catch {
    show('idle', line(say.down))
    return null
  }
}

let busy = false
const alone = work => async () => {
  if (busy) return
  busy = true
  try { await work() } finally { busy = false }
}

const run = alone(async () => {
  mistake = null
  draw()
  show('running', '')
  pane('output')
  const sent = code.value
  const r = await ask('api/run')
  if (!r) return
  if (r.result === 'compile_error') {
    const error = r.error || ''
    show('error', `<pre>${kraken.error(error.trimEnd())}</pre>`)
    if (code.value === sent) point(error)
  } else if (r.result === 'runtime_error') show('crash', text(r.output) + text(r.error))
  else if (r.result === 'timeout') show('crash', text(r.output) + line(say.slow))
  else show('ok', text(r.output) + (r.cut ? line(say.cut) : r.output ? '' : line(say.nothing)))
})

const format = alone(async () => {
  const sent = code.value
  const r = await ask('api/fmt')
  if (!r) return pane('output')
  if (code.value !== sent) return
  if (r.error) {
    $('format').textContent = 'Fix syntax'
    show('error', line(say.fix))
    point(r.error)
    return
  }
  if (short(r.code) === sent) return
  const at = code.selectionStart
  replace(short(r.code))
  code.setSelectionRange(at, at)
})

// ---- Share: the link holds the code itself ----

// A short link can hold a huge program, which would freeze the page of whoever opens it.
const most = { bytes: 64 * 1024, lines: 5000 }
const fits = t => new Blob([t]).size <= most.bytes && t.split('\n').length <= most.lines

const pack = async t => {
  const zipped = new Blob([t]).stream().pipeThrough(new CompressionStream('deflate-raw'))
  const bytes = new Uint8Array(await new Response(zipped).arrayBuffer())
  return btoa(Array.from(bytes, b => String.fromCharCode(b)).join('')).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '')
}
// Returns null if the program does not fit. It stops as soon as it knows that.
const unpack = async t => {
  const bytes = Uint8Array.from(atob(t.replace(/-/g, '+').replace(/_/g, '/')), c => c.charCodeAt(0))
  const reader = new Blob([bytes]).stream().pipeThrough(new DecompressionStream('deflate-raw')).getReader()
  const parts = []
  for (let size = 0; ;) {
    const { done, value } = await reader.read()
    if (done) break
    size += value.length
    if (size > most.bytes) { reader.cancel().catch(() => {}); return null }
    parts.push(value)
  }
  const text = await new Blob(parts).text()
  return fits(text) ? text : null
}

// `link` is a promise. Safari only allows copying right after the click, so it gets the promise itself.
const copy = async link => {
  if (window.ClipboardItem && navigator.clipboard?.write) {
    const text = link.then(t => new Blob([t], { type: 'text/plain' }))
    try { return await navigator.clipboard.write([new ClipboardItem({ 'text/plain': text })]) } catch {}
  }
  await navigator.clipboard.writeText(await link)
}

let reset
const tell = (words, more) => {
  const button = $('share')
  const label = (text, long) => {
    button.textContent = text
    for (const name of ['title', 'aria-label']) long ? button.setAttribute(name, long) : button.removeAttribute(name)
  }
  label(words, more)
  clearTimeout(reset)
  reset = setTimeout(() => label('Share'), 2000)
}
const share = async () => {
  if (!fits(code.value)) return tell('Too big', 'Program is too big to fit in a share link.')
  const link = pack(code.value).then(packed => {
    history.replaceState(null, '', '#code=' + packed)
    return location.href
  })
  try { await copy(link); tell('Copied') } catch { tell('Copy URL') }
}
if (!window.CompressionStream) $('share').hidden = true   // a browser from before 2023

// ---- Examples ----

const examples = [...document.querySelectorAll('[data-example]')]

// Shows which example this is. Without a button it is the visitor's own program.
const name = button => {
  for (const b of examples) b.removeAttribute('aria-current')
  button?.setAttribute('aria-current', 'true')
  $('name').textContent = button ? button.querySelector('.name').textContent : ''
  $('file').textContent = button ? button.dataset.file : 'main.kr'
}

const choose = async (button, first) => {
  const answer = await fetch(`examples/${button.dataset.file}`).catch(() => null)
  if (!answer?.ok) return show('idle', line(say.down))
  name(button)
  load(await answer.text())
  if (!first) history.replaceState(null, '', location.pathname)
  show('idle', hint)
  pane('code')
}
for (const button of examples) button.addEventListener('click', () => choose(button))

// ---- Start ----

$('run').addEventListener('click', run)
$('format').addEventListener('click', format)
$('share').addEventListener('click', share)
document.addEventListener('keydown', e => {
  if ((e.metaKey || e.ctrlKey) && e.key === 'Enter') { e.preventDefault(); run() }
})

if (!isMac) {
  document.querySelector('#run kbd').textContent = 'Ctrl ↵'
  result.innerHTML = result.innerHTML.replace('⌘↵', 'Ctrl+↵')
}
// iPhones zoom in when a small text field gets the focus; this stops that and still allows pinching.
if (/iPhone|iPod/.test(navigator.platform)) document.querySelector('[name="viewport"]').content += ', maximum-scale=1'

const hint = result.innerHTML
code.classList.add('live')

const start = async () => {
  const hash = location.hash.slice(1)
  const example = examples.find(b => b.dataset.example === hash)
  const last = kept()
  if (hash.startsWith('code=')) {
    const shared = await unpack(hash.slice(5)).catch(() => null)
    if (shared !== null) { name(); code.value = shared }
  } else if (example) return choose(example, true)
  else if (last) {
    name(examples.find(b => b.dataset.file === last.file))
    code.value = last.code
  }
  code.value = short(code.value)
  code.setSelectionRange(0, 0)
  draw()
}
start()

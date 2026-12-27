// The search field of the docs: it shows results while you type. Enter opens the marked one.
// Without this file, or for a deeper search, the form goes to the search page of the server.

{
  const form = document.getElementById('docs-find')
  const field = form.querySelector('input')
  const list = Object.assign(document.createElement('div'), { className: 'hits', id: 'docs-hits', hidden: true })
  list.setAttribute('role', 'listbox')
  list.setAttribute('aria-label', 'Results')
  form.append(list)
  for (const [name, value] of Object.entries({ role: 'combobox', 'aria-controls': 'docs-hits', 'aria-expanded': 'false', 'aria-autocomplete': 'list' })) field.setAttribute(name, value)

  const plain = text => text.toLowerCase().replace(/[`’']/g, '')
  let entries = null
  const load = () => entries ??= docsIndex.then(({ entries, terms, words: other }) => {
    const at = new Map(entries.map(e => [e[1], e]))
    // A keyword, a symbol or a method comes first when it is typed exactly.
    const extra = new Map()   // words from other languages: "hashmap" finds Maps
    for (const [names, place] of other) for (const name of names.split(', ')) extra.set(place, [...extra.get(place) ?? [], name])
    const words = Object.entries(terms).map(([name, place]) => {
      const e = at.get(place)
      return { title: name, to: place, where: at.get(place.split('#')[0])?.[0] ?? '', text: e?.[3] ?? '', word: true }
    })
    const all = entries.map(([title, to, kind, text]) => {
      const code = /^(fn|struct|enum|const|method)$/.test(kind)
      return { title, to, where: code ? `std/${title.split('.')[0]}` : kind === 'page' ? '' : kind, text, code, page: kind === 'page' }
    })
    return [...words, ...all].map(e => ({ ...e, t: plain(e.title), b: plain(e.text), end: plain(e.title).split('.').at(-1), also: e.word ? [] : extra.get(e.to) ?? [] }))
  })

  const score = (e, q, words, loose) => {
    if (e.t === q) return 120 + (e.word ? 10 : 0) + (e.page ? 5 : 0)
    if (e.word) return e.t === `.${q}` ? 115 : 0
    if (e.also.includes(q)) return 110
    let s = 0
    if (e.end === q) s = 100
    else if (e.t.startsWith(q)) s = 85
    else if (e.end.startsWith(q)) s = 75
    else if (e.t.includes(` ${q}`)) s = 65
    else if (q.length > 2 && e.also.some(w => w.startsWith(q))) s = 55
    else if (q.length > 2 && e.t.includes(q)) s = 50
    else if (q.length > 2) {
      const inTitle = words.filter(w => e.t.includes(w)).length
      const inAll = words.filter(w => e.t.includes(w) || e.b.includes(w)).length
      if (inAll === words.length || (loose && inAll >= 2 && inAll >= words.length * .6)) s = 10 + 25 * inTitle / words.length + 12 * inAll / words.length
      if (s && e.b.includes(q)) s += 8
    }
    if (!s) return 0
    return s + (e.page ? 6 : 0) + (e.to.startsWith('ref-') ? 3 : 0) - Math.min(e.t.length, 60) / 12
  }

  const search = (list, text) => {
    const q = plain(text.trim())
    if (!q) return []
    const all = q.split(/\s+/), small = /^(a|an|the|to|of|in|is|it|how|do|i|for|with|my)$/
    const words = all.some(w => !small.test(w)) ? all.filter(w => !small.test(w)) : all
    const run = loose => list.map(e => [score(e, q, words, loose), e]).filter(([s]) => s > 0).sort((a, b) => b[0] - a[0]).map(([, e]) => e)
    let found = run(false)
    if (!found.length) found = run(true)
    const seen = new Set()
    return found.filter(e => !seen.has(e.to) && seen.add(e.to)).slice(0, 12)
  }

  let marked = 0
  const items = () => [...list.querySelectorAll('a')]
  const pick = i => {
    const all = items()
    if (!all.length) return field.removeAttribute('aria-activedescendant')
    marked = (i + all.length) % all.length
    all.forEach((a, n) => a.setAttribute('aria-selected', n === marked))
    all[marked].scrollIntoView({ block: 'nearest' })
    field.setAttribute('aria-activedescendant', all[marked].id)
  }
  const show = on => { list.hidden = !on; field.setAttribute('aria-expanded', on) }

  const add = (to, title, where, text, code) => {
    const a = Object.assign(document.createElement('a'), { href: to, id: `docs-hit-${list.children.length}`, tabIndex: -1 })
    a.setAttribute('role', 'option')
    a.append(Object.assign(document.createElement('b'), { textContent: title, className: code ? 'name' : '' }))
    a.append(Object.assign(document.createElement('small'), { textContent: where }))
    if (text) a.append(Object.assign(document.createElement('span'), { textContent: text.replaceAll('`', '') }))
    a.addEventListener('pointermove', () => { const i = items().indexOf(a); if (i !== marked) pick(i) })
    list.append(a)
  }

  const update = async () => {
    const text = field.value
    if (!text.trim()) return show(false)
    let all
    try { all = await load() } catch { return show(false) }   // then Enter goes to the search page
    if (text !== field.value) return
    const found = search(all, text)
    list.replaceChildren()
    for (const e of found) add(e.to, e.title, e.where, e.text, e.code || e.word)
    if (!found.length) list.append(Object.assign(document.createElement('p'), { textContent: 'No heading or name fits. Enter searches in the text of all pages.' }))
    else add(`../search?q=${encodeURIComponent(text.trim())}`, 'Search in the text of all pages', '', '')
    show(true)
    pick(0)
  }

  field.addEventListener('input', update)
  field.addEventListener('focus', () => { load().catch(() => {}); if (field.value) update() })
  field.addEventListener('keydown', e => {
    if (e.isComposing) return
    const step = { ArrowDown: 1, ArrowUp: -1 }[e.key]
    if (step && !list.hidden) { e.preventDefault(); pick(marked + step) }
    if (e.key === 'Escape' && !list.hidden) { e.preventDefault(); show(false) }
  })
  form.addEventListener('submit', e => {
    const a = list.hidden ? null : items()[marked]
    if (!a) return
    e.preventDefault()
    show(false)
    field.blur()
    document.querySelector('.find-btn[aria-expanded="true"]')?.click()
    location.href = a.href
  })
  document.addEventListener('click', e => { if (!form.contains(e.target) || e.target.closest('.hits a')) show(false) })

  // "/" and Ctrl K or Cmd K go to the search field.
  document.addEventListener('keydown', e => {
    const slash = e.key === '/' && !e.metaKey && !e.ctrlKey && !e.altKey && !e.target.closest?.('input, textarea')
    const k = e.key.toLowerCase() === 'k' && (e.metaKey || e.ctrlKey) && !e.shiftKey && !e.altKey
    if (!slash && !k) return
    if (!field.offsetParent) document.querySelector('.find-btn').click()
    e.preventDefault()
    field.focus()
    field.select()
  })
}

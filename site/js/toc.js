// The list "On this page". Used by the docs and by the pages of packages. It comes after the file that changes the
// headings, such as docs.js.

{
  const make = (tag, name, text) => Object.assign(document.createElement(tag), name && { className: name }, text && { textContent: text })

  // The server lists the sections. Their parts come under them.
  const toc = document.querySelector('.toc')
  const entries = [...toc.querySelectorAll('li')]
  const sections = entries.map(li => ({ li, head: document.getElementById(decodeURIComponent(li.querySelector('a').hash.slice(1))), parts: [] }))
  for (const { head, li, parts } of sections) {
    const list = make('ol')
    for (let el = head?.nextElementSibling; el && el.tagName !== 'H2'; el = el.nextElementSibling) {
      if (el.tagName !== 'H3' || !el.id) continue
      const item = make('li')
      // Without the links in the heading: `#` in the docs, and `source` in a package.
      const name = [...el.childNodes].filter(n => !n.matches?.('.anchor, .src')).map(n => n.textContent).join('').trim()
      const a = make('a', '', name)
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

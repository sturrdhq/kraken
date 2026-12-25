// Buttons that open something, and tabs. Used by every page.

// <button data-opens aria-expanded="false" aria-controls="id">: opens and closes the element with that id.
const buttons = [...document.querySelectorAll('[data-opens]')]
const target = button => document.getElementById(button.getAttribute('aria-controls'))
const isOpen = button => button.getAttribute('aria-expanded') === 'true'
const open = (button, on) => {
  button.setAttribute('aria-expanded', on)
  target(button).classList.toggle('open', on)
}
for (const button of buttons) {
  button.addEventListener('click', () => {
    const on = !isOpen(button)
    buttons.forEach(b => open(b, b === button && on))
    if (on) (target(button).querySelector('input:checked') || target(button).querySelector('input'))?.focus()
  })
}
document.addEventListener('click', e => {
  for (const b of buttons) {
    if (isOpen(b) && !b.contains(e.target) && (!target(b).contains(e.target) || e.target.closest('a, [data-closes]'))) open(b, false)
  }
})
document.addEventListener('keydown', e => {
  if (e.key !== 'Escape') return
  for (const b of buttons.filter(isOpen)) { open(b, false); b.focus() }
})

// <div data-tabs>: buttons with role="tab" show the panel named in aria-controls.
for (const box of document.querySelectorAll('[data-tabs]')) {
  const tabs = [...box.querySelectorAll('[role="tab"]')]
  const pick = tab => {
    for (const t of tabs) {
      t.setAttribute('aria-selected', t === tab)
      t.tabIndex = t === tab ? 0 : -1
      target(t).toggleAttribute('data-off', t !== tab)
    }
    const run = box.querySelector('.run')
    if (run && tab.dataset.run) run.href = tab.dataset.run
  }
  tabs.forEach((tab, i) => {
    tab.addEventListener('click', () => pick(tab))
    tab.addEventListener('keydown', e => {
      const step = { ArrowRight: 1, ArrowLeft: -1 }[e.key]
      if (!step) return
      const next = tabs[(i + step + tabs.length) % tabs.length]
      pick(next)
      next.focus()
    })
  })
}

// Light or dark. This loads before the page shows, so that it never shows in the wrong colours first.
// A page follows the setting of the computer until somebody picks the other one with .theme-btn.
{
  const root = document.documentElement
  const system = matchMedia('(prefers-color-scheme: dark)')
  const usual = () => system.matches ? 'dark' : 'light'
  let picked = null

  const show = () => { root.dataset.theme = picked || usual() }
  const read = () => {
    try { picked = localStorage.getItem('theme') } catch {}   // the browser can refuse storage
    show()
  }
  read()
  system.addEventListener('change', show)

  document.addEventListener('click', e => {
    if (!e.target.closest('.theme-btn')) return
    const next = root.dataset.theme === 'dark' ? 'light' : 'dark'
    picked = next === usual() ? null : next
    try { picked ? localStorage.setItem('theme', picked) : localStorage.removeItem('theme') } catch {}
    show()
  })

  // Somebody picked in another tab, or came back to this page with the back button.
  addEventListener('storage', e => { if (e.key === 'theme') read() })
  addEventListener('pageshow', e => { if (e.persisted) read() })

  // Paper is white.
  addEventListener('beforeprint', () => { root.dataset.theme = 'light' })
  addEventListener('afterprint', show)
}

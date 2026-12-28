// Writing Kraken code in a text area, and running it on the server. Used by the docs and the playground.

const editor = (() => {
  const short = t => t.replace(/\n+$/, '')   // an editor leaves out the line break at the end of the file

  const say = {
    nothing: 'Ran cleanly with zero output.',
    slow: 'Stopped: this took too long to finish.',
    cut: 'Output got cut off — that was a lot of text.',
    busy: 'The server is busy right now. Give it a sec and try again.',
    big: 'This program is too large to run (limit is 64 KB or 5,000 lines).',
    down: "Can't reach the server. Check your connection.",
  }

  // execCommand keeps undo working; setRangeText is for browsers without it.
  const type = (area, text) => {
    if (document.execCommand('insertText', false, text)) return
    area.setRangeText(text, area.selectionStart, area.selectionEnd, 'end')
    area.dispatchEvent(new Event('input'))
  }

  // Tab moves lines in and out, and Enter keeps the indentation. Escape, then Tab, moves on to the next control.
  const keys = area => {
    let leaving = false
    area.addEventListener('keydown', e => {
      if ((e.metaKey || e.ctrlKey) && e.key === 'Enter') return
      if (e.key === 'Escape') { leaving = true; return }
      const { selectionStart: from, selectionEnd: to, value } = area
      const start = value.lastIndexOf('\n', from - 1) + 1
      if (e.key === 'Tab' && !leaving) {
        e.preventDefault()
        if (from === to && !e.shiftKey) type(area, ' '.repeat(4 - (from - start) % 4))
        else {
          const old = value.slice(start, to)
          const text = e.shiftKey ? old.replace(/^ {1,4}/gm, '') : old.replace(/^(?=.)/gm, '    ')
          if (text === old) return
          area.setSelectionRange(start, to)
          type(area, text)
          if (from !== to) area.setSelectionRange(start, start + text.length)
        }
      }
      if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) {
        e.preventDefault()
        const indent = value.slice(start, from).match(/^ */)[0]
        type(area, '\n' + indent + (value[from - 1] === '{' ? '    ' : ''))
      }
      leaving = false
    })
    // iPhones zoom in when a small text field gets the focus; this stops that and still allows pinching.
    const view = document.querySelector('[name="viewport"]')
    if (/iPhone|iPod/.test(navigator.platform) && !view.content.includes('maximum-scale')) view.content += ', maximum-scale=1'
  }

  // Sends a program to `address`. Returns the answer, or { trouble } with what to tell the visitor.
  const ask = async (address, file, code) => {
    try {
      const answer = await fetch(address, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ file, code: short(code) + '\n' }),
        signal: AbortSignal.timeout?.(45000),   // the server's own limits are 35 seconds, with waiting for others
      })
      if (answer.status === 429 || answer.status === 503) return { trouble: say.busy }
      if (answer.status === 413) return { trouble: say.big }
      const said = answer.ok ? await answer.json() : null
      return said && typeof said === 'object' ? said : { trouble: say.down }
    } catch {
      return { trouble: say.down }
    }
  }

  // Runs a program. Returns { state, output, error, note }, and `state` is idle (it did not run), ok, error (the
  // compiler refused it) or crash.
  const run = async (address, file, code) => {
    const r = await ask(address, file, code)
    if (r.trouble) return { state: 'idle', output: '', error: '', note: r.trouble }
    const output = short(r.output || ''), error = short(r.error || '')
    if (r.result === 'compile_error') return { state: 'error', output: '', error, note: '' }
    if (r.result === 'runtime_error') return { state: 'crash', output, error, note: r.cut ? say.cut : '' }
    if (r.result === 'timeout') return { state: 'crash', output, error: '', note: say.slow }
    return { state: 'ok', output, error: '', note: r.cut ? say.cut : r.output ? '' : say.nothing }
  }

  return { short, type, keys, ask, run }
})()

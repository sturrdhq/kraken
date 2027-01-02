// Colours for the Kraken code in a README. Code of a stranger never runs here, so there is no button for that.

for (const code of document.querySelectorAll('.body pre > .language-kraken')) {
  code.innerHTML = kraken.read(code.textContent).map(kraken.paint).join('\n')
}

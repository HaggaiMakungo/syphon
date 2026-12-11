const ddSvg = k => `<svg viewBox="0 0 24 24" aria-hidden="true"><path d="${{ down: 'm6 9 6 6 6-6', check: 'M20 6 9 17l-5-5' }[k]}"/></svg>`;
// Draws a select as the approved dropdown. The select stays, hidden, and keeps the value.
function dropdown(select) {
  const el = (name, cls) => { const e = document.createElement(name); e.className = cls; if (name === 'button') e.type = 'button'; return e; };
  const box = el('div', 'dd'), trig = el('button', 'trig'), pop = el('div', 'pop');
  trig.setAttribute('aria-haspopup', 'listbox'); trig.setAttribute('aria-label', select.getAttribute('aria-label'));
  pop.setAttribute('role', 'listbox');
  box.append(trig, pop); select.after(box); select.classList.add('native');
  const options = () => [...pop.children];
  const shut = () => { pop.hidden = true; box.classList.remove('open', 'up'); trig.setAttribute('aria-expanded', 'false'); };
  function show() {
    pop.hidden = false; box.classList.add('open'); trig.setAttribute('aria-expanded', 'true');
    // Upwards when the window has no room below.
    box.classList.toggle('up', pop.getBoundingClientRect().bottom > (box.closest('.win') || document.documentElement).getBoundingClientRect().bottom - 8);
    (options()[select.selectedIndex] || options()[0])?.focus();
  }
  function draw() {
    shut(); box.hidden = select.hidden;
    const text = el('span', ''); text.textContent = select.selectedOptions[0]?.text ?? '';
    trig.innerHTML = ddSvg('down'); trig.prepend(text);
    pop.replaceChildren(...[...select.options].map((option, i) => {
      const b = el('button', 'opt'); b.setAttribute('role', 'option'); b.setAttribute('aria-selected', i === select.selectedIndex); b.tabIndex = -1;
      const name = el('span', ''); name.textContent = option.text;
      b.innerHTML = ddSvg('check'); b.append(name);
      b.addEventListener('click', () => { select.selectedIndex = i; select.dispatchEvent(new Event('change', { bubbles: true })); draw(); trig.focus(); });
      return b;
    }));
  }
  trig.addEventListener('click', () => pop.hidden ? show() : shut());
  box.addEventListener('keydown', e => {
    const at = options().indexOf(e.target), last = options().length - 1;
    const to = { ArrowDown: Math.min(last, at + 1), ArrowUp: Math.max(0, at - 1), Home: 0, End: last }[e.key];
    if (to !== undefined) { e.preventDefault(); e.stopPropagation(); return pop.hidden ? show() : options()[to]?.focus(); }
    // Escape closes the list only, not the dialog around it.
    if (e.key === 'Escape' && !pop.hidden) { e.stopPropagation(); shut(); trig.focus(); }
    if (e.key === 'Tab') shut();
  });
  document.addEventListener('pointerdown', e => { if (!box.contains(e.target)) shut(); });
  new MutationObserver(draw).observe(select, { childList: true, attributes: true, attributeFilter: ['hidden'] });
  draw();
}

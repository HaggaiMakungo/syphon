// Keeps each fitting popup sized to its natural content (while overflowing inside its middle
// scroll container when capped to the monitor work area).
window.popupFit = (label, selector = '.scroll') => {
  const { invoke } = window.__TAURI__.core;
  const box = document.querySelector('.box');
  const scroller = box.querySelector(selector);
  let queued = 0, last = 0, fitWaiters = [];

  const measure = () => {
    if (!scroller) return Math.ceil(box.getBoundingClientRect().height);
    // Offsets, not client rects: those shrink while the window's opening animation scales it.
    const items = [...scroller.children].filter(el => !el.hidden && el.offsetHeight > 0);
    const cs = getComputedStyle(scroller), last = items.at(-1);
    const content = last ? last.offsetTop + last.offsetHeight - items[0].offsetTop : 0;
    const inner = Math.min(content + parseFloat(cs.paddingTop) + parseFloat(cs.paddingBottom), parseFloat(cs.maxHeight) || Infinity);
    // Everything around the scroller, whatever height the window has now.
    const around = [...box.children].filter(el => !el.contains(scroller)).reduce((sum, el) => sum + el.offsetHeight, 0);
    const gaps = parseFloat(getComputedStyle(box).rowGap) * (box.children.length - 1) + parseFloat(getComputedStyle(box).paddingTop) * 2;
    const well = scroller.parentElement === box ? 0 : parseFloat(getComputedStyle(scroller.parentElement).paddingTop) * 2;
    return Math.ceil(around + gaps + well + inner);
  };

  const settle = () => { const list = fitWaiters; fitWaiters = []; list.forEach(done => done()); };
  const run = force => {
    const height = measure();
    if (!force && height === last) return settle();
    last = height;
    invoke('popup_fit', { label, height }).catch(() => {}).finally(settle);
  };

  const ask = force => {
    cancelAnimationFrame(queued);
    queued = requestAnimationFrame(() => run(force));
  };
  window.__syphonAfterFit = () => new Promise(done => { fitWaiters.push(done); ask(true); });

  const ro = new ResizeObserver(() => ask(false));
  ro.observe(box);
  if (scroller) {
    ro.observe(scroller);
    [...scroller.children].forEach(el => ro.observe(el));
  }
  new MutationObserver(() => {
    if (scroller) [...scroller.children].forEach(el => ro.observe(el));
    ask(false);
  }).observe(box, { attributes: true, attributeFilter: ['hidden'], childList: true, subtree: true, characterData: true });
  window.__TAURI__.event.listen('popup-open', () => ask(true));
  return () => ask(true);
};

// Runs before each page's own scripts.
(() => {
  // A new tab would leave the recorded window, so links open in place.
  addEventListener('click', e => { const a = e.composedPath().find(n => n.tagName == 'A' && n.target && n.target != '_self'); if (a && a.href) a.target = '_self' }, true);
  window.open = u => { if (u) location.href = u; return null };
  // Message boxes are separate windows too, and would stop the demo.
  window.alert = () => { }; window.confirm = () => true; window.prompt = (_, d) => d ?? '';
  // Drop-down lists are separate windows by default and would be missing from the video; draw them in the page.
  const style = () => { const s = document.createElement('style'); s.textContent = '@supports (appearance:base-select){select:not([multiple]):not([size]),select:not([multiple]):not([size])::picker(select){appearance:base-select}}'; (document.head || document.documentElement)?.append(s) };
  document.readyState == 'loading' ? addEventListener('DOMContentLoaded', style, { once: true }) : style();
})()

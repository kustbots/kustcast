// Evaluated in the page as (source)(mode, arg, x, y). Leaves nothing behind.
(mode, arg, px, py) => {
  const clean = s => (s || '').replace(/\s+/g, ' ').trim();
  const TAGS = { A: 'link', BUTTON: 'button', SELECT: 'combobox', TEXTAREA: 'textbox', SUMMARY: 'button', OPTION: 'option', IMG: 'image', LABEL: 'label', H1: 'heading', H2: 'heading', H3: 'heading', H4: 'heading', DIALOG: 'dialog', LI: 'listitem' };
  const INPUTS = { checkbox: 'checkbox', radio: 'radio', button: 'button', submit: 'button', reset: 'button', image: 'button', range: 'slider', search: 'searchbox' };
  const ROLES = /^(button|link|tab|menuitem|menuitemcheckbox|menuitemradio|checkbox|radio|switch|option|combobox|textbox|searchbox|slider|spinbutton|treeitem|gridcell)$/;
  const TYPED = e => e.isContentEditable || e.tagName == 'TEXTAREA' || (e.tagName == 'INPUT' && !/^(checkbox|radio|button|submit|reset|image|range|color|file|hidden)$/.test(e.type));
  const role = e => e.getAttribute('role') || (e.tagName == 'INPUT' ? INPUTS[e.type] || 'textbox' : TAGS[e.tagName]) || (e.isContentEditable ? 'textbox' : 'text');
  const ownText = e => { for (const n of e.childNodes) if (n.nodeType == 3 && n.data.trim()) return true; return false };
  // Every element, through open shadow roots and same-origin frames, with the frame's offset.
  const walk = function* (root, ox, oy) {
    for (const e of root.querySelectorAll('*')) {
      yield [e, ox, oy];
      if (e.shadowRoot) yield* walk(e.shadowRoot, ox, oy);
      if (e.tagName == 'IFRAME') {
        let d = null; try { d = e.contentDocument } catch { }
        if (d) { const r = e.getBoundingClientRect(); yield* walk(d, ox + r.x + e.clientLeft, oy + r.y + e.clientTop) }
      }
    }
  };
  const at = (x, y) => {
    let e = document.elementFromPoint(x, y);
    for (let i = 0; e && i < 12; i++) {
      if (e.shadowRoot) { const d = e.shadowRoot.elementFromPoint(x, y); if (d && d != e) { e = d; continue } }
      if (e.tagName == 'IFRAME') {
        let d = null; try { d = e.contentDocument } catch { }
        if (d) { const r = e.getBoundingClientRect(); x -= r.x + e.clientLeft; y -= r.y + e.clientTop; const n = d.elementFromPoint(x, y); if (n) { e = n; continue } }
      }
      break;
    }
    return e;
  };
  const up = e => e.parentElement || (e.getRootNode().host) || (e.ownerDocument.defaultView || {}).frameElement || null;
  const within = (a, b) => { for (let n = a; n; n = up(n)) if (n == b) return true; return false };
  const offset = e => { let x = 0, y = 0, f = e.ownerDocument.defaultView?.frameElement; while (f) { const r = f.getBoundingClientRect(); x += r.x + f.clientLeft; y += r.y + f.clientTop; f = f.ownerDocument.defaultView?.frameElement } return [x, y] };
  const box = (e, ox, oy) => { const r = e.getBoundingClientRect(); return [(r.x + ox) / innerWidth, (r.y + oy) / innerHeight, r.width / innerWidth, r.height / innerHeight] };
  const names = e => {
    const out = [], add = s => { s = clean(s); if (s && s.length < 400 && !out.includes(s)) out.push(s) };
    add(e.getAttribute('aria-label'));
    const by = e.getAttribute('aria-labelledby');
    if (by) add(by.split(/\s+/).map(i => e.ownerDocument.getElementById(i)?.textContent).join(' '));
    if (e.labels) for (const l of e.labels) add(l.innerText);
    if (e.tagName == 'INPUT' && INPUTS[e.type] == 'button') add(e.value);
    add(e.getAttribute('placeholder'));
    if (!TYPED(e) && e.tagName != 'SELECT') add(e.innerText ?? e.textContent);
    add(e.getAttribute('alt')); add(e.getAttribute('title'));
    return out;
  };
  const selector = e => {
    const doc = e.getRootNode(), q = CSS.escape, one = s => { try { return doc.querySelectorAll(s).length == 1 } catch { return false } };
    if (e.id && one('#' + q(e.id))) return '#' + q(e.id);
    for (const a of ['data-testid', 'data-test', 'name', 'aria-label', 'placeholder', 'href']) {
      const v = e.getAttribute(a); if (!v || v.length > 70) continue;
      const s = `${e.tagName.toLowerCase()}[${a}=${JSON.stringify(v)}]`; if (one(s)) return s;
    }
    const parts = [];
    for (let n = e; n && n.nodeType == 1 && parts.length < 7; n = n.parentElement) {
      if (n != e && n.id && one('#' + q(n.id))) { parts.unshift('#' + q(n.id)); break }
      const t = n.tagName.toLowerCase(), same = n.parentElement ? [...n.parentElement.children].filter(c => c.tagName == n.tagName) : [n];
      parts.unshift(same.length > 1 ? `${t}:nth-of-type(${same.indexOf(n) + 1})` : t);
      if (one(parts.join(' > '))) break;
    }
    return parts.join(' > ');
  };
  const interactive = (e, st) => /^(BUTTON|SELECT|TEXTAREA|SUMMARY|OPTION)$/.test(e.tagName) || (e.tagName == 'INPUT' && e.type != 'hidden') || (e.tagName == 'A' && e.hasAttribute('href'))
    || ROLES.test(e.getAttribute('role') || '') || e.hasAttribute('onclick') || e.isContentEditable && !e.parentElement?.isContentEditable || (e.tabIndex >= 0 && e.hasAttribute('tabindex'))
    || (st.cursor == 'pointer' && e.parentElement && getComputedStyle(e.parentElement).cursor != 'pointer');
  const describe = (e, ox, oy, want) => {
    const st = getComputedStyle(e), r = e.getBoundingClientRect();
    if (r.width < 2 || r.height < 2 || st.visibility != 'visible' || st.display == 'none') return null;
    const act = interactive(e, st);
    if (want != 'any' && !act && (want == 'interactive' || !(ownText(e) || e.tagName == 'IMG' || e.hasAttribute('aria-label')))) return null;
    const [x, y, w, h] = box(e, ox, oy), cx = (x + w / 2) * innerWidth, cy = (y + h / 2) * innerHeight;
    const inView = cx >= 0 && cy >= 0 && cx < innerWidth && cy < innerHeight;
    let covered = null, seen = inView;
    if (inView) {
      const top = at(cx, cy);
      // Scrolled out of its own container: needs scrolling, nothing is "on top".
      if (top && !within(top, e) && !within(e, top)) {
        if (!(e.labels && [...e.labels].some(l => within(top, l)))) covered = (top.id ? '#' + top.id : clean(top.innerText).slice(0, 30) || top.tagName.toLowerCase());
        for (let p = up(e); p; p = up(p)) { const o = getComputedStyle(p); if (/auto|scroll|hidden/.test(o.overflowY + o.overflowX)) { const [a, b] = offset(p), q = p.getBoundingClientRect(); if (cx < q.x + a || cx > q.right + a || cy < q.y + b || cy > q.bottom + b) { seen = false; covered = null; break } } }
      }
    }
    const n = names(e);
    return { role: role(e), name: n[0] || '', alt: n.slice(1), rect: [x, y, w, h], act, edit: TYPED(e), seen, covered };
  };
  const list = want => {
    const els = [], out = [];
    for (const [e, ox, oy] of walk(document, 0, 0)) {
      const d = describe(e, ox, oy, want);
      if (d) { d.i = els.length; els.push(e); out.push(d); if (out.length >= 3000) break }
    }
    // Selectors are slow to build, so only when they are going to be shown.
    if (want == 'interactive' || arg) out.forEach((d, i) => d.sel = selector(els[i]));
    return [els, out];
  };
  const bySelector = s => { for (const [root, ox, oy] of (function* () { yield [document, 0, 0]; for (const [e, ox, oy] of walk(document, 0, 0)) { if (e.shadowRoot) yield [e.shadowRoot, ox, oy]; if (e.tagName == 'IFRAME') { let d = null; try { d = e.contentDocument } catch { } if (d) { const r = e.getBoundingClientRect(); yield [d, ox + r.x + e.clientLeft, oy + r.y + e.clientTop] } } } })()) { const all = [...root.querySelectorAll(s)]; if (all.length) return all.map(e => [e, ox, oy]) } return [] };
  const scrollTo = e => { const r = e.getBoundingClientRect(); e.scrollIntoView({ behavior: 'smooth', block: 'center', inline: 'nearest' }); return [r.x, r.y] };
  const shape = (x, y) => {
    const e = at(x, y); if (!e) return null;
    let c = getComputedStyle(e).cursor.split(',').pop().trim();
    if (c == 'auto') {
      c = 'default';
      if (TYPED(e)) c = 'text';
      else if (e.closest('a[href]')) c = 'pointer';
      else if (getComputedStyle(e).userSelect != 'none' && !e.closest('button,select,label,input')) {
        const d = e.ownerDocument, [ox, oy] = offset(e);
        for (const n of e.childNodes) if (n.nodeType == 3 && n.data.trim()) { const g = d.createRange(); g.selectNodeContents(n); if ([...g.getClientRects()].some(q => x - ox >= q.x && x - ox <= q.right && y - oy >= q.y && y - oy <= q.bottom)) { c = 'text'; break } }
      }
    }
    // The thing a person would say they clicked: nearest interactive ancestor, if any.
    let t = e; for (let n = e; n && n.ownerDocument; n = up(n)) if (interactive(n, getComputedStyle(n))) { t = n; break }
    const [ox, oy] = offset(t); return [c, box(t, ox, oy)];
  };
  if (mode == 'list') return list(arg == 'interactive' ? 'interactive' : 'all')[1];
  if (mode == 'css') return bySelector(arg).slice(0, 50).map(([e, ox, oy], i) => { const d = describe(e, ox, oy, 'any'); return d && { ...d, i, sel: arg } }).filter(Boolean);
  if (mode == 'reveal_css') { const a = bySelector(arg)[px]; return a ? scrollTo(a[0]) : null }
  if (mode == 'reveal') { const s = arg; arg = ''; const e = list('all')[0][s]; return e ? scrollTo(e) : null }
  if (mode == 'shape') return shape(px, py);
  if (mode == 'focus') { let e = document.activeElement; while (e && (e.shadowRoot?.activeElement || e.contentDocument?.activeElement)) e = e.shadowRoot?.activeElement || e.contentDocument.activeElement; if (!e || e == e.ownerDocument.body) return null; const [x, y] = offset(e); return box(e, x, y) }
}

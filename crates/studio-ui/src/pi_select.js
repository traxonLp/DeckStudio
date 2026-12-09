// Injected into the property inspectors of plugins (panel.rs PluginPi): their native <select> stays in the
// page (hidden) and keeps its value, events and the plugin's own code; next to it sits a dropdown in the
// style of the app (select.rs, style.css .sel / .selpop) that reads from and writes to it.
(() => {
  if (window.__deckSel) return;
  window.__deckSel = true;
  const css = `
.dk-hide{display:none!important}
.dk-sel{all:unset;box-sizing:border-box;display:flex;align-items:center;justify-content:space-between;gap:10px;min-width:0;cursor:pointer;
  font:11px/1.5 "JetBrains Mono",Consolas,monospace;letter-spacing:.02em;color:#e8e8e8;background:#0e0e0e;border:1px solid rgba(255,255,255,.16);
  padding:6px 8px;transition:border-color .15s}
.dk-sel>span{min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.dk-sel>i{flex-shrink:0;width:7px;height:7px;margin-top:-4px;border:solid #7a7a7a;border-width:0 1.5px 1.5px 0;transform:rotate(45deg);
  transition:transform .3s cubic-bezier(.2,.8,.2,1),border-color .15s}
.dk-sel:hover{border-color:rgba(255,255,255,.38)}.dk-sel:hover>i{border-color:#fff}
.dk-sel:focus-visible,.dk-sel.open{border-color:rgba(255,255,255,.7)}
.dk-sel.open>i{transform:translateY(4px) rotate(-135deg);border-color:#fff}
.dk-sel[disabled]{opacity:.4;cursor:default}
.dk-pop{position:fixed;z-index:2147483647;overflow-y:auto;box-sizing:border-box;border:1px solid rgba(255,255,255,.7);background:#080808;
  box-shadow:0 18px 40px rgba(0,0,0,.6);font:11px/1.5 "JetBrains Mono",Consolas,monospace;letter-spacing:.02em;animation:dkIn .26s cubic-bezier(.2,.8,.2,1) both}
.dk-pop.up{animation-name:dkUp}
.dk-pop .o{position:relative;padding:6px 26px 6px 12px;line-height:16.5px;cursor:pointer;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;color:#e8e8e8}
.dk-pop .o::before{content:"";position:absolute;left:0;top:0;bottom:0;width:2px;background:#fff;transform:scaleY(0);transition:transform .2s cubic-bezier(.2,.8,.2,1)}
.dk-pop .o.hi{background:rgba(255,255,255,.06);color:#fff}.dk-pop .o.hi::before{transform:scaleY(1)}
.dk-pop .o.on{color:#fff;font-weight:700}
.dk-pop .o.on::after{content:"";position:absolute;right:11px;top:50%;width:5px;height:5px;margin-top:-2.5px;background:#fff}
.dk-pop .o.x{opacity:.4;cursor:default}
.dk-pop .g{padding:8px 12px 4px;color:#7a7a7a;font-size:9.5px;letter-spacing:.12em;text-transform:uppercase;cursor:default}
@keyframes dkIn{from{opacity:0;clip-path:inset(0 0 100% 0)}to{clip-path:inset(0 0 0 0)}}
@keyframes dkUp{from{opacity:0;clip-path:inset(100% 0 0 0)}to{clip-path:inset(0 0 0 0)}}
`;
  const st = document.createElement('style');
  st.textContent = css;
  document.head.appendChild(st);

  const all = new Set();
  let pop = null; // { s, b, el, hi, rows }

  const close = (focus) => {
    if (!pop) return;
    const { b, el } = pop;
    el.remove();
    b.classList.remove('open');
    b.setAttribute('aria-expanded', 'false');
    pop = null;
    if (focus) b.focus();
  };
  const mark = () => pop.rows.forEach((r, i) => r.el.classList.toggle('hi', i === pop.hi));
  const toView = () => {
    const r = pop.rows[pop.hi];
    if (!r) return;
    const l = pop.el, t = r.el.offsetTop, h = r.el.offsetHeight;
    if (t < l.scrollTop) l.scrollTop = t;
    else if (t + h > l.scrollTop + l.clientHeight) l.scrollTop = t + h - l.clientHeight;
  };
  const pick = (i) => {
    const { s } = pop;
    const r = pop.rows[i];
    close(true);
    if (!r || r.o.disabled || s.selectedIndex === r.idx) return;
    s.selectedIndex = r.idx;
    s.dispatchEvent(new Event('input', { bubbles: true }));
    s.dispatchEvent(new Event('change', { bubbles: true }));
  };
  const open = (s, b) => {
    close(false);
    if (!s.options.length) return;
    const el = document.createElement('div');
    el.className = 'dk-pop';
    el.setAttribute('role', 'listbox');
    const rows = [];
    for (const c of s.children) {
      const opts = c.tagName === 'OPTGROUP' ? [...c.children] : [c];
      if (c.tagName === 'OPTGROUP') {
        const g = document.createElement('div');
        g.className = 'g';
        g.textContent = c.label;
        el.appendChild(g);
      }
      for (const o of opts) {
        if (o.tagName !== 'OPTION' || o.hidden) continue;
        const d = document.createElement('div');
        d.className = 'o' + (o.selected ? ' on' : '') + (o.disabled ? ' x' : '');
        d.setAttribute('role', 'option');
        d.textContent = o.text;
        const i = rows.length;
        d.addEventListener('mousemove', () => { if (pop && pop.hi !== i) { pop.hi = i; mark(); } });
        d.addEventListener('click', () => pick(i));
        rows.push({ el: d, o, idx: o.index });
        el.appendChild(d);
      }
    }
    el.addEventListener('mousedown', (e) => e.preventDefault());
    const r = b.getBoundingClientRect();
    const vh = innerHeight, vw = innerWidth;
    const below = vh - r.bottom - 4, above = r.top - 4;
    const want = Math.min(rows.length * 29 + 2, 320);
    const up = below < want && above > below;
    if (r.left > vw / 2) {
      el.style.right = (vw - r.right) + 'px';
      el.style.maxWidth = Math.max(r.right - 4, r.width) + 'px';
    } else {
      el.style.left = r.left + 'px';
      el.style.maxWidth = Math.max(vw - r.left - 4, r.width) + 'px';
    }
    el.style.minWidth = r.width + 'px';
    if (up) { el.style.bottom = (vh - r.top - 1) + 'px'; el.classList.add('up'); }
    else el.style.top = (r.bottom - 1) + 'px';
    el.style.maxHeight = Math.max(Math.min(up ? above : below, 320), 60) + 'px';
    document.body.appendChild(el);
    b.classList.add('open');
    b.setAttribute('aria-expanded', 'true');
    pop = { s, b, el, rows, hi: Math.max(0, rows.findIndex((x) => x.idx === s.selectedIndex)) };
    mark();
    toView();
  };

  const wrap = (s) => {
    if (s.__dk || s.multiple || s.size > 1) return;
    s.__dk = true;
    const b = document.createElement('button');
    b.type = 'button';
    b.className = (s.className + ' dk-sel').trim();
    if (s.style.width) b.style.width = s.style.width;
    b.setAttribute('aria-haspopup', 'listbox');
    b.setAttribute('aria-expanded', 'false');
    b.innerHTML = '<span></span><i></i>';
    const span = b.firstChild;
    const render = () => {
      const o = s.options[s.selectedIndex];
      span.textContent = o ? o.text : '';
      b.disabled = s.disabled;
      // the plugin hides or shows the select (the class keeps the native one hidden either way)
      b.style.display = s.hidden || s.style.display === 'none' ? 'none' : '';
    };
    s.__dkRender = render;
    s.classList.add('dk-hide');
    s.after(b);
    render();
    all.add(s);
    // value set by the plugin's code
    for (const p of ['value', 'selectedIndex']) {
      const d = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, p);
      Object.defineProperty(s, p, { configurable: true, get() { return d.get.call(this); }, set(v) { d.set.call(this, v); render(); } });
    }
    s.addEventListener('change', render);
    new MutationObserver(render).observe(s, { childList: true, subtree: true, attributes: true, characterData: true });
    b.addEventListener('click', () => (pop && pop.s === s ? close(true) : open(s, b)));
    b.addEventListener('keydown', (e) => {
      const k = e.key;
      if (!pop || pop.s !== s) {
        if (['ArrowDown', 'ArrowUp', 'Enter', ' '].includes(k)) { e.preventDefault(); open(s, b); }
        return;
      }
      const n = pop.rows.length;
      if (k === 'ArrowDown') pop.hi = Math.min(pop.hi + 1, n - 1);
      else if (k === 'ArrowUp') pop.hi = Math.max(pop.hi - 1, 0);
      else if (k === 'PageDown') pop.hi = Math.min(pop.hi + 8, n - 1);
      else if (k === 'PageUp') pop.hi = Math.max(pop.hi - 8, 0);
      else if (k === 'Home') pop.hi = 0;
      else if (k === 'End') pop.hi = n - 1;
      else if (k === 'Enter' || k === ' ') { e.preventDefault(); pick(pop.hi); return; }
      else if (k === 'Escape') { e.preventDefault(); e.stopPropagation(); close(true); return; }
      else if (k === 'Tab') { close(false); return; }
      else if (k.length === 1) {
        const q = k.toLowerCase();
        for (let d = 1; d <= n; d++) {
          const i = (pop.hi + d) % n;
          if (pop.rows[i].o.text.trim().toLowerCase().startsWith(q)) { pop.hi = i; break; }
        }
      } else return;
      e.preventDefault();
      mark();
      toView();
    });
  };

  const scan = (root) => {
    if (root.tagName === 'SELECT') wrap(root);
    else if (root.querySelectorAll) root.querySelectorAll('select').forEach(wrap);
  };
  scan(document);
  new MutationObserver((ms) => ms.forEach((m) => m.addedNodes.forEach(scan))).observe(document.documentElement, { childList: true, subtree: true });
  // property changes the observers do not see (option.selected = true)
  setInterval(() => all.forEach((s) => (s.isConnected ? s.__dkRender() : all.delete(s))), 500);

  addEventListener('mousedown', (e) => { if (pop && !pop.el.contains(e.target) && !pop.b.contains(e.target)) close(false); }, true);
  addEventListener('wheel', (e) => { if (pop && !pop.el.contains(e.target)) close(false); }, true);
  addEventListener('resize', () => close(false));
  addEventListener('blur', () => close(false));
})();

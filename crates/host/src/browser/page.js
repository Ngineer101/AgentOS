// What the host adds to every page of a workspace's browser, in a world of its own (the
// page's scripts don't see it): what the pointer should look like over a point, the site's
// icon as a small PNG, and a menu for <select> boxes. A browser without a window draws no
// menu for those (it is a window of its own), so nothing would show in the tab's picture.
(() => {
  if (globalThis.__agenthost) return;
  const A = (globalThis.__agenthost = {});

  const deepest = (x, y) => {
    let el = document.elementFromPoint(x, y);
    while (el && el.shadowRoot) {
      const inner = el.shadowRoot.elementFromPoint(x, y);
      if (!inner || inner === el) break;
      el = inner;
    }
    return el;
  };

  // The CSS cursor a browser would show at (x, y), `auto` worked out as a browser does:
  // a hand over links, an I-beam over text and text fields, an arrow elsewhere.
  A.cursorAt = (x, y) => {
    const el = deepest(x, y);
    if (!el) return 'default';
    const style = getComputedStyle(el);
    const c = (style.cursor || 'auto').split(',').pop().trim();
    if (c !== 'auto') return c;
    if (el.closest('a[href], area[href]')) return 'pointer';
    if (el.tagName === 'TEXTAREA' || el.isContentEditable) return 'text';
    if (el.tagName === 'INPUT') return /^(text|search|url|email|password|tel|number)?$/.test((el.getAttribute('type') || '').toLowerCase()) ? 'text' : 'default';
    if (style.userSelect === 'none') return 'default';
    const at = document.caretRangeFromPoint ? document.caretRangeFromPoint(x, y) : null;
    const node = at && at.startContainer;
    if (node && node.nodeType === 3 && el.contains(node)) {
      const range = document.createRange();
      range.selectNodeContents(node);
      for (const b of range.getClientRects()) {
        if (x >= b.left && x <= b.right && y >= b.top && y <= b.bottom) return 'text';
      }
    }
    return 'default';
  };

  // The site's icon as a 32 pixel PNG (base64), or null. Whatever it is (ico, png, svg), the
  // browser decodes it and it is drawn again here, so the app only ever reads a small PNG.
  A.favicon = async () => {
    const rank = (l) => (/apple/i.test(l.rel) ? 2 : /svg/i.test(l.type || '') ? 1 : 0);
    const urls = [...document.querySelectorAll('link[rel~="icon" i], link[rel~="apple-touch-icon" i]')]
      .filter((l) => l.href)
      .sort((a, b) => rank(a) - rank(b))
      .map((l) => l.href);
    if (/^https?:$/.test(location.protocol)) urls.push(location.origin + '/favicon.ico');
    for (const url of urls.slice(0, 4)) {
      try {
        const r = await fetch(url, { credentials: 'omit', cache: 'force-cache' });
        if (!r.ok) continue;
        const blob = await r.blob();
        let pic;
        try {
          pic = await createImageBitmap(blob, { resizeWidth: 32, resizeHeight: 32, resizeQuality: 'high' });
        } catch (_) {
          pic = new Image();
          pic.src = URL.createObjectURL(blob);
          await pic.decode();
        }
        const canvas = document.createElement('canvas');
        canvas.width = canvas.height = 32;
        canvas.getContext('2d').drawImage(pic, 0, 0, 32, 32);
        const data = canvas.toDataURL('image/png').split(',')[1];
        if (data && data.length < 40000) return data;
      } catch (_) {}
    }
    return null;
  };

  // ---- <select> menus -------------------------------------------------------------------

  let menu = null;
  const close = () => {
    if (!menu) return;
    menu.host.remove();
    menu = null;
  };
  A.menuOpen = () => !!menu;

  const pick = (sel, index) => {
    close();
    if (index < 0 || sel.selectedIndex === index) return;
    sel.selectedIndex = index;
    sel.dispatchEvent(new Event('input', { bubbles: true }));
    sel.dispatchEvent(new Event('change', { bubbles: true }));
  };

  const open = (sel) => {
    close();
    const box = sel.getBoundingClientRect();
    const dark = matchMedia('(prefers-color-scheme: dark)').matches && /dark/.test(getComputedStyle(sel).colorScheme);
    const host = document.createElement('div');
    host.style.cssText = 'all: initial; position: fixed; inset: 0; z-index: 2147483647;';
    const root = host.attachShadow({ mode: 'closed' });
    const font = getComputedStyle(sel);
    const style = document.createElement('style');
    style.textContent = `
      .list { position: fixed; box-sizing: border-box; overflow-y: auto; padding: 4px 0; border-radius: 6px;
        background: ${dark ? '#292a2d' : '#fff'}; color: ${dark ? '#e8eaed' : '#1f1f1f'};
        border: 1px solid ${dark ? '#5f6368' : '#c7c7c7'}; box-shadow: 0 4px 16px rgba(0,0,0,.28);
        font: ${font.fontSize} ${font.fontFamily}; line-height: 1.5; cursor: default; user-select: none; }
      .o { padding: 2px 14px 2px 10px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
      .o.in { padding-left: 22px; }
      .o.on { background: ${dark ? '#8ab4f8' : '#0b57d0'}; color: ${dark ? '#202124' : '#fff'}; }
      .o.off { opacity: .45; }
      .g { padding: 2px 10px; font-weight: 600; }
      .o::before { content: ''; display: inline-block; width: 14px; }
      .o.sel::before { content: '✓'; }`;
    const list = document.createElement('div');
    list.className = 'list';
    list.setAttribute('role', 'listbox');
    const rows = [];
    const add = (o, inGroup) => {
      const row = document.createElement('div');
      const off = o.disabled || (o.parentElement.tagName === 'OPTGROUP' && o.parentElement.disabled);
      row.className = 'o' + (inGroup ? ' in' : '') + (o.index === sel.selectedIndex ? ' sel' : '') + (off ? ' off' : '');
      row.textContent = o.label || o.text;
      row.setAttribute('role', 'option');
      if (!off) {
        rows.push({ row, index: o.index });
        row.addEventListener('mousemove', () => mark(o.index));
        row.addEventListener('mouseup', (e) => (e.button === 0 ? pick(sel, o.index) : null));
      }
      list.append(row);
    };
    for (const child of sel.children) {
      if (child.tagName === 'OPTGROUP') {
        const g = document.createElement('div');
        g.className = 'g';
        g.textContent = child.label;
        list.append(g);
        for (const o of child.children) if (o.tagName === 'OPTION' && !o.hidden) add(o, true);
      } else if (child.tagName === 'OPTION' && !child.hidden) add(child, false);
    }
    let active = sel.selectedIndex;
    const mark = (index) => {
      active = index;
      for (const r of rows) r.row.classList.toggle('on', r.index === index);
    };
    root.append(style, list);
    // Outside the menu closes it, and the press goes no further.
    host.addEventListener('mousedown', (e) => {
      if (e.composedPath()[0] === host) {
        e.preventDefault();
        close();
      }
    });
    host.addEventListener('wheel', (e) => (e.composedPath().includes(list) ? null : e.preventDefault()), { passive: false });
    document.documentElement.append(host);
    // Under the box when there is room, above it otherwise; as wide as the box at least.
    const vw = document.documentElement.clientWidth || innerWidth;
    const vh = innerHeight;
    const below = vh - box.bottom - 6;
    const above = box.top - 6;
    const wanted = list.scrollHeight + 2;
    const down = wanted <= below || below >= above;
    list.style.maxHeight = Math.max(60, Math.min(wanted, down ? below : above, 480)) + 'px';
    list.style.minWidth = Math.min(box.width, vw - 8) + 'px';
    list.style.maxWidth = vw - 8 + 'px';
    const w = list.getBoundingClientRect().width;
    list.style.left = Math.max(4, Math.min(box.left, vw - w - 4)) + 'px';
    if (down) list.style.top = box.bottom + 2 + 'px';
    else list.style.bottom = vh - box.top + 2 + 'px';
    mark(active);
    const on = rows.find((r) => r.index === active);
    if (on) on.row.scrollIntoView({ block: 'nearest' });
    menu = { host, sel, rows, mark, step: (by) => {
      const at = rows.findIndex((r) => r.index === active);
      const next = rows[Math.max(0, Math.min(rows.length - 1, at < 0 ? 0 : at + by))];
      if (next) {
        mark(next.index);
        next.row.scrollIntoView({ block: 'nearest' });
      }
    }, active: () => active };
  };

  const plain = (sel) => sel && sel.tagName === 'SELECT' && !sel.multiple && sel.size <= 1 && !sel.disabled;

  // A press on a select opens our menu instead of the browser's own, which nobody would see.
  addEventListener('mousedown', (e) => {
    if (menu && e.composedPath().includes(menu.host)) return;
    const sel = e.composedPath().find((n) => n.tagName === 'SELECT');
    if (e.button !== 0 || !plain(sel)) return close();
    e.preventDefault();
    sel.focus();
    if (menu && menu.sel === sel) close();
    else open(sel);
  }, true);

  addEventListener('keydown', (e) => {
    if (menu) {
      const keys = { ArrowDown: () => menu.step(1), ArrowUp: () => menu.step(-1), PageDown: () => menu.step(8), PageUp: () => menu.step(-8),
        Home: () => menu.step(-1e6), End: () => menu.step(1e6), Enter: () => pick(menu.sel, menu.active()), ' ': () => pick(menu.sel, menu.active()),
        Escape: close, Tab: close };
      const f = keys[e.key];
      if (f) {
        if (e.key !== 'Tab') {
          e.preventDefault();
          e.stopPropagation();
        }
        f();
      }
      return;
    }
    const sel = e.composedPath()[0];
    const opens = e.key === ' ' || e.key === 'Enter' || (e.altKey && (e.key === 'ArrowDown' || e.key === 'ArrowUp'));
    if (opens && plain(sel) && !e.ctrlKey && !e.metaKey) {
      e.preventDefault();
      open(sel);
    }
  }, true);

  for (const gone of ['blur', 'resize', 'pagehide']) addEventListener(gone, close);
  addEventListener('scroll', (e) => (menu && e.target !== undefined && !(e.composedPath && e.composedPath().includes(menu.host)) ? close() : null), true);
})();

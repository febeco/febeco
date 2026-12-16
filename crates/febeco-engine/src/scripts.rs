//! JavaScript evaluated inside pages.

/// Registered for new documents in agent tabs while media boost is on. On YouTube
/// only, hides the Ambient Mode glow (a blurred canvas redrawn during playback)
/// and the moving previews and overlays shown when hovering feed thumbnails.
/// The player element itself is excluded from the class rule.
pub(crate) const YOUTUBE_MEDIA_BOOST_INIT: &str = r#"
(() => {
  const host = location.hostname;
  if (host !== 'youtube.com' && !host.endsWith('.youtube.com')) return;
  const ID = 'febeco-media-boost-style';
  const add = () => {
    const root = document.documentElement;
    if (!root) return false;
    if (!document.getElementById(ID)) {
      const style = document.createElement('style');
      style.id = ID;
      style.textContent = '#cinematics, #cinematics-container, '
        + '.ytp-ambient-mode:not(.html5-video-player):not(:has(video)), '
        + '#hover-overlays, ytd-moving-thumbnail-renderer { display: none !important; }';
      root.appendChild(style);
    }
    return true;
  };
  // This can run before the parser has created the root element.
  if (!add()) {
    new MutationObserver((_, observer) => { if (add()) observer.disconnect(); })
      .observe(document, { childList: true });
  }
})()
"#;

/// Social expert: keeps long infinite-scroll sessions (Instagram, X, TikTok,
/// Threads) from piling up decoded video. Offscreen `<video>` elements are paused
/// and stop preloading; far offscreen ones with a plain `src` also drop it so the
/// buffer is released (MSE / blob sources are only paused, since dropping them
/// would break the player). Elements coming back into view resume only if they
/// were playing when this script paused them.
pub(crate) const SOCIAL_VIDEO_MEMORY_GUARD_JS: &str = r#"
(() => {
  if (window.__FEBECO_SOCIAL_GUARD__) return;
  window.__FEBECO_SOCIAL_GUARD__ = true;
  const STATE = new WeakMap();
  const state = (v) => { let s = STATE.get(v); if (!s) { s = { wasPlaying: false, src: null }; STATE.set(v, s); } return s; };
  const release = (v) => {
    const s = state(v);
    const src = v.getAttribute('src');
    if (src && !src.startsWith('blob:') && !s.src) {
      s.src = src;
      v.removeAttribute('src');
      try { v.load(); } catch (_) {}
    }
  };
  const restore = (v) => {
    const s = state(v);
    if (s.src) {
      v.setAttribute('src', s.src);
      s.src = null;
      try { v.load(); } catch (_) {}
    }
  };
  const near = new IntersectionObserver((entries) => {
    for (const e of entries) {
      const v = e.target, s = state(v);
      if (e.isIntersecting) {
        restore(v);
        if (s.wasPlaying) { s.wasPlaying = false; const p = v.play(); if (p && p.catch) p.catch(() => {}); }
      } else {
        if (!v.paused && !v.ended) { s.wasPlaying = true; v.pause(); }
        v.preload = 'none';
      }
    }
  }, { rootMargin: '200px 0px' });
  const far = new IntersectionObserver((entries) => {
    for (const e of entries) {
      if (e.isIntersecting) restore(e.target); else release(e.target);
    }
  }, { rootMargin: '1500px 0px' });
  const watch = (v) => {
    if (STATE.has(v)) return;
    state(v);
    near.observe(v);
    far.observe(v);
  };
  const forget = (v) => {
    if (!STATE.has(v)) return;
    near.unobserve(v);
    far.unobserve(v);
    if (!v.isConnected) { try { v.pause(); } catch (_) {} release(v); }
    STATE.delete(v);
  };
  const each = (node, fn) => {
    if (node.nodeType !== 1) return;
    if (node.tagName === 'VIDEO') fn(node);
    if (node.querySelectorAll) node.querySelectorAll('video').forEach(fn);
  };
  const start = () => {
    document.querySelectorAll('video').forEach(watch);
    new MutationObserver((records) => {
      for (const r of records) {
        r.addedNodes.forEach((n) => each(n, watch));
        r.removedNodes.forEach((n) => each(n, forget));
      }
    }).observe(document.documentElement, { childList: true, subtree: true });
  };
  if (document.documentElement) start();
  else document.addEventListener('DOMContentLoaded', start, { once: true });
})()
"#;

/// Elements considered by the DOM fallback snapshot.
pub(crate) const DOM_COLLECT: &str = r#"
Array.from(document.querySelectorAll(
  'a[href],button,input:not([type=hidden]),select,textarea,summary,h1,h2,h3,h4,h5,h6,img[alt],[role],[tabindex],[contenteditable=true]'
)).filter(e => e.checkVisibility ? e.checkVisibility() : e.getClientRects().length > 0).slice(0, 500)
"#;

/// Called on the array returned by `DOM_COLLECT`.
pub(crate) const DOM_DESCRIBE: &str = r#"
function () {
  const roles = {A:'link',BUTTON:'button',SELECT:'combobox',TEXTAREA:'textbox',SUMMARY:'button',IMG:'image'};
  const inputs = {checkbox:'checkbox',radio:'radio',button:'button',submit:'button',reset:'button',range:'slider',number:'spinbutton',search:'searchbox'};
  return this.map(e => {
    const tag = e.tagName;
    const role = e.getAttribute('role')
      || (tag === 'INPUT' ? inputs[e.type] || 'textbox' : /^H[1-6]$/.test(tag) ? 'heading' : roles[tag] || 'generic');
    const field = tag === 'INPUT' || tag === 'SELECT' || tag === 'TEXTAREA';
    const label = e.getAttribute('aria-label') || (e.labels && e.labels[0] && e.labels[0].innerText)
      || e.getAttribute('alt') || e.getAttribute('placeholder') || e.getAttribute('title')
      || (field ? (role === 'button' ? e.value : '') : e.innerText) || '';
    let value = null;
    if (e.type === 'checkbox' || e.type === 'radio') value = 'checked=' + e.checked;
    else if (e.type === 'password') value = e.value ? '••••' : '';
    else if (field) value = String(e.value);
    return { role, name: String(label), value, focused: document.activeElement === e };
  });
}
"#;

/// Focuses the element and places the caret; selects everything when `clear`.
pub(crate) const PREPARE_TYPING: &str = r#"
function (clear) {
  this.focus();
  const active = this.getRootNode().activeElement;
  if (active !== this && !this.contains(active)) return false;
  if (typeof this.select === 'function') {
    if (clear) this.select();
    else try { this.setSelectionRange(this.value.length, this.value.length); } catch (_) {}
  } else if (this.isContentEditable) {
    const range = document.createRange();
    range.selectNodeContents(this);
    if (!clear) range.collapse(false);
    const sel = getSelection();
    sel.removeAllRanges();
    sel.addRange(range);
  }
  return true;
}
"#;

/// Returns an error message, or an empty string on success.
pub(crate) const SELECT_OPTION: &str = r#"
function (wanted) {
  if (this.tagName !== 'SELECT') return 'element is not a <select>; click it and pick an option instead';
  const options = Array.from(this.options);
  const hit = options.find(o => o.value === wanted) || options.find(o => o.label.trim() === wanted.trim());
  if (!hit) return 'no option "' + wanted + '"';
  if (this.disabled || hit.disabled) return 'option "' + wanted + '" is disabled';
  hit.selected = true;
  this.dispatchEvent(new Event('input', { bubbles: true }));
  this.dispatchEvent(new Event('change', { bubbles: true }));
  return '';
}
"#;

/// Scrolls the scrollable box under the viewport centre, else the window.
pub(crate) const SCROLL: &str = r#"
(dy => {
  let el = document.elementFromPoint(innerWidth / 2, innerHeight / 2);
  while (el && el !== document.body && el !== document.documentElement) {
    if (el.scrollHeight > el.clientHeight && /(auto|scroll)/.test(getComputedStyle(el).overflowY)) {
      el.scrollBy({ top: dy, behavior: 'instant' });
      return;
    }
    el = el.parentElement;
  }
  window.scrollBy({ top: dy, behavior: 'instant' });
})
"#;

/// Whether the page is in front or playing audio or video.
pub(crate) const IN_USE: &str = "document.visibilityState === 'visible' \
    || Array.from(document.querySelectorAll('video,audio')).some(m => !m.paused)";

pub(crate) const MARKDOWN: &str = r#"
(() => {
  const SKIP = new Set(['SCRIPT','STYLE','NOSCRIPT','TEMPLATE','SVG','IFRAME','CANVAS']);
  const BLOCK = new Set(['P','DIV','SECTION','ARTICLE','MAIN','HEADER','FOOTER','NAV','ASIDE','FORM','UL','OL','TABLE','FIGURE','BLOCKQUOTE','DL','DT','DD','FIELDSET']);
  const walk = node => {
    if (node.nodeType === 3) return node.textContent.replace(/\s+/g, ' ');
    if (node.nodeType !== 1 || SKIP.has(node.tagName.toUpperCase())) return '';
    const style = getComputedStyle(node);
    if (style.display === 'none' || style.visibility === 'hidden') return '';
    const tag = node.tagName;
    if (tag === 'PRE') return '\n\n```\n' + node.innerText.replace(/\n$/, '') + '\n```\n\n';
    const root = node.shadowRoot || node;
    const inner = Array.from(root.childNodes).map(walk).join('');
    const text = inner.trim();
    const h = /^H([1-6])$/.exec(tag);
    if (h) return text ? '\n\n' + '#'.repeat(+h[1]) + ' ' + text + '\n\n' : '';
    if (tag === 'A') {
      const href = node.href;
      return text && href && !href.startsWith('javascript:') ? '[' + text + '](' + href + ')' : inner;
    }
    if (tag === 'IMG') return node.alt ? '![' + node.alt + '](' + node.src + ')' : '';
    if (tag === 'BR') return '\n';
    if (tag === 'LI') return '\n- ' + text;
    if (tag === 'TR') return '\n| ' + Array.from(node.cells).map(c => walk(c).trim()).join(' | ') + ' |';
    if (tag === 'STRONG' || tag === 'B') return text ? '**' + text + '**' : inner;
    if (tag === 'CODE') return text ? '`' + text + '`' : inner;
    return BLOCK.has(tag) ? '\n\n' + inner + '\n\n' : inner;
  };
  if (!document.body) return '';
  return walk(document.body).replace(/[ \t]+\n/g, '\n').replace(/\n{3,}/g, '\n\n').trim().slice(0, 200000);
})()
"#;

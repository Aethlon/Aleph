/* eslint-disable no-undef */
(function () {
  if (window.top !== window) return;
  if (window.__HARU_DESIGN_INSTALLED__) return;
  window.__HARU_DESIGN_INSTALLED__ = true;
  window.__HARU_DESIGN_ENABLED__ = true;
  window.__HARU_DESIGN_SEQ__ = 0;
  window.__HARU_DESIGN_PICK__ = null;

  var STYLE_NAMES = [
    'display', 'position', 'width', 'height', 'min-width', 'max-width',
    'margin', 'padding', 'gap', 'flex-direction', 'justify-content',
    'align-items', 'grid-template-columns', 'color', 'background-color',
    'font-family', 'font-size', 'font-weight', 'line-height',
    'letter-spacing', 'text-align', 'border', 'border-radius',
    'box-shadow', 'opacity', 'overflow', 'transform', 'z-index'
  ];
  var overlay = null;
  var badge = null;

  function ensureOverlay() {
    if (overlay && overlay.isConnected) return overlay;
    overlay = document.createElement('div');
    overlay.id = '__haru_design_overlay__';
    overlay.style.cssText =
      'position:fixed;pointer-events:none;z-index:2147483646;display:none;' +
      'box-sizing:border-box;border:1.5px solid oklch(0.62 0.21 285);background:oklch(0.62 0.21 285 / 0.14);' +
      'border-radius:4px;transition:all 40ms ease-out;';
    (document.documentElement || document.body).appendChild(overlay);
    return overlay;
  }

  function ensureBadge() {
    if (badge && badge.isConnected) return badge;
    badge = document.createElement('div');
    badge.id = '__haru_design_badge__';
    badge.style.cssText =
      'position:fixed;pointer-events:none;z-index:2147483647;display:none;' +
      'padding:2px 7px;border-radius:4px;background:oklch(0.18 0.02 270);color:oklch(0.96 0.01 270);' +
      'border:1px solid oklch(0.62 0.21 285 / 0.5);font:600 11px/1.35 ui-monospace,SFMono-Regular,Consolas,monospace;' +
      'box-shadow:0 4px 12px oklch(0 0 0 / 0.28);white-space:nowrap;';
    (document.documentElement || document.body).appendChild(badge);
    return badge;
  }

  function clear() {
    if (overlay) overlay.style.display = 'none';
    if (badge) badge.style.display = 'none';
  }

  function cssEscape(value) {
    if (window.CSS && CSS.escape) return CSS.escape(String(value));
    return String(value).replace(/[^a-zA-Z0-9_-]/g, '\\$&');
  }

  function selectorFor(el) {
    if (!(el instanceof Element)) return '';
    if (el.id) return '#' + cssEscape(el.id);
    var testid = el.getAttribute('data-testid');
    if (testid) return '[data-testid="' + testid.replace(/"/g, '\\"') + '"]';
    var test = el.getAttribute('data-test');
    if (test) return '[data-test="' + test.replace(/"/g, '\\"') + '"]';
    var parts = [];
    var node = el;
    while (node && node.nodeType === 1 && parts.length < 6) {
      var part = node.tagName.toLowerCase();
      if (node.classList && node.classList.length) {
        part += '.' + Array.prototype.slice.call(node.classList, 0, 2).map(cssEscape).join('.');
      }
      var parent = node.parentElement;
      if (parent) {
        var same = Array.prototype.filter.call(parent.children, function (child) {
          return child.tagName === node.tagName;
        });
        if (same.length > 1) part += ':nth-of-type(' + (same.indexOf(node) + 1) + ')';
      }
      parts.unshift(part);
      var candidate = parts.join(' > ');
      try {
        if (document.querySelectorAll(candidate).length === 1) return candidate;
      } catch {
        /* invalid intermediate selector; keep climbing */
      }
      node = parent;
    }
    return parts.join(' > ');
  }

  function pick(el) {
    if (!(el instanceof Element)) return;
    var computed = window.getComputedStyle(el);
    var styles = {};
    STYLE_NAMES.forEach(function (name) {
      styles[name] = computed.getPropertyValue(name);
    });
    var selector = selectorFor(el);
    var css = selector + ' {\n' +
      STYLE_NAMES.map(function (name) {
        var value = styles[name];
        return value ? '  ' + name + ': ' + value + ';' : '';
      }).filter(Boolean).join('\n') + '\n}';
    var markup = el.outerHTML || '';
    var markupTruncated = markup.length > 20000;
    if (markupTruncated) markup = markup.slice(0, 20000);
    var text = (el.textContent || '').trim();
    var textTruncated = text.length > 2000;
    if (textTruncated) text = text.slice(0, 2000);
    var rect = el.getBoundingClientRect();
    window.__HARU_DESIGN_SEQ__ = (window.__HARU_DESIGN_SEQ__ || 0) + 1;
    window.__HARU_DESIGN_PICK__ = {
      seq: window.__HARU_DESIGN_SEQ__,
      selector: selector,
      tag: el.tagName.toLowerCase(),
      id: el.id || null,
      classes: el.classList ? Array.prototype.slice.call(el.classList) : [],
      css: css,
      markup: markup,
      markup_truncated: markupTruncated,
      text: text,
      text_truncated: textTruncated,
      styles: styles,
      rect: { x: rect.x, y: rect.y, width: rect.width, height: rect.height },
      url: location.href,
      title: document.title || ''
    };
  }

  function highlight(el) {
    if (!window.__HARU_DESIGN_ENABLED__ || !(el instanceof Element)) return;
    if (el.id === '__haru_design_overlay__' || el.id === '__haru_design_badge__') return;
    var rect = el.getBoundingClientRect();
    var node = ensureOverlay();
    node.style.display = 'block';
    node.style.left = rect.left + 'px';
    node.style.top = rect.top + 'px';
    node.style.width = rect.width + 'px';
    node.style.height = rect.height + 'px';
    var tagNode = ensureBadge();
    var cls = '';
    if (el.classList && el.classList.length) {
      cls = '.' + Array.prototype.slice.call(el.classList, 0, 2).join('.');
    }
    var idPart = el.id ? '#' + el.id : '';
    tagNode.textContent = el.tagName.toLowerCase() + idPart + cls + '  ' + Math.round(rect.width) + 'x' + Math.round(rect.height);
    var badgeTop = rect.top > 28 ? rect.top - 24 : rect.bottom + 4;
    var badgeLeft = Math.max(6, Math.min(window.innerWidth - 220, rect.left));
    tagNode.style.top = badgeTop + 'px';
    tagNode.style.left = badgeLeft + 'px';
    tagNode.style.display = 'block';
  }

  function setEnabled(enabled) {
    window.__HARU_DESIGN_ENABLED__ = !!enabled;
    if (!enabled) clear();
    var root = document.documentElement;
    if (root) root.style.cursor = enabled ? 'crosshair' : '';
  }

  window.__HARU_DESIGN_SET_ENABLED__ = setEnabled;
  document.addEventListener('mouseover', function (event) { highlight(event.target); }, true);
  document.addEventListener('mousemove', function (event) { highlight(event.target); }, true);
  document.addEventListener('mouseout', function () { clear(); }, true);
  document.addEventListener('click', function (event) {
    if (!window.__HARU_DESIGN_ENABLED__) return;
    event.preventDefault();
    event.stopPropagation();
    event.stopImmediatePropagation();
    pick(event.target);
    clear();
  }, true);
  document.addEventListener('keydown', function (event) {
    if (event.key === 'Escape') setEnabled(false);
  }, true);
  setEnabled(true);
})();

// Installed by the desktop shell only. Keep plain navigation, redirects and
// unsolicited popups separate from user-activated links, even inside srcdoc.
(() => {
  if (window !== top || location.origin !== '__ORIGIN__' || location.pathname !== '/') return;
  const popup = window.open.bind(window);
  const open = href => popup('__BROWSER__?url=' + encodeURIComponent(href), '_blank');

  function observe(doc) {
    function link(event) {
      if (!event.isTrusted || event.defaultPrevented) return;
      const anchor = event.target.closest?.('a[href]');
      const raw = anchor?.getAttribute('href')?.trim();
      if (!raw || raw.startsWith('#')) return;
      let url;
      try { url = new URL(raw, doc.baseURI); } catch { return; }
      if (url.protocol !== 'https:' && url.protocol !== 'http:') return;
      if (url.username || url.password) return;
      return url.href;
    }

    function activate(event) {
      if (event.button !== (event.type === 'click' ? 0 : 1)) return;
      const href = link(event);
      if (!href) return;
      event.preventDefault();
      open(href);
    }
    doc.addEventListener('click', activate, true);
    doc.addEventListener('auxclick', activate, true);

    // WebView context menu commands bypass the click handler. Offer only
    // actions we can actually deliver; the browser handles attachment headers.
    doc.addEventListener('contextmenu', event => {
      const href = link(event);
      if (!href) return;
      event.preventDefault();
      const menu = doc.createElement('dialog');
      menu.style.cssText = `position:fixed; margin:0; padding:4px; border:1px solid #8886;
        border-radius:10px; background:Canvas; color:CanvasText; color-scheme:light dark;
        box-shadow:0 6px 24px #0003; font:14px system-ui`;
      menu.setAttribute('aria-label', '链接操作');
      function item(label, action) {
        const button = doc.createElement('button');
        button.type = 'button';
        button.style.cssText = `display:block; width:100%; text-align:left; padding:7px 12px;
          background:transparent; color:inherit; border:0; border-radius:6px; font:inherit`;
        button.textContent = label;
        button.onmouseenter = () => button.style.background = '#8883';
        button.onmouseleave = () => button.style.background = 'transparent';
        button.onclick = e => {
          if (!e.isTrusted) return;
          menu.close();
          action();
        };
        menu.append(button);
      }
      item('在默认浏览器中打开或下载', () => open(href));
      item('复制链接地址', () => navigator.clipboard.writeText(href));
      menu.onclose = () => menu.remove();
      menu.onclick = e => {
        e.stopPropagation();
        if (e.target === menu) menu.close();
      };
      menu.onkeydown = e => e.stopPropagation();
      doc.body.append(menu);
      menu.showModal();
      const { clientWidth, clientHeight } = doc.documentElement;
      menu.style.left = Math.max(0, Math.min(event.clientX, clientWidth - menu.offsetWidth)) + 'px';
      menu.style.top = Math.max(0, Math.min(event.clientY, clientHeight - menu.offsetHeight)) + 'px';
    }, true);
  }
  observe(document);
  document.addEventListener('load', event => {
    const frame = event.target;
    if (frame.matches?.('iframe[srcdoc]') && frame.contentDocument) observe(frame.contentDocument);
  }, true);
})();

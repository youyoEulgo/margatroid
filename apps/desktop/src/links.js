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
      menu.className = 'mg-link-menu';
      const style = doc.createElement('style');
      // Custom Driver documents may not load the workbench theme.
      style.textContent = `
        .mg-link-menu {
          position:fixed; margin:0; padding:4px; border:1px solid var(--mg-border, #8884);
          border-radius:10px; background:var(--mg-bg-elevated, Canvas);
          color:var(--mg-text-primary, CanvasText); color-scheme:light dark;
          box-shadow:var(--mg-shadow-card, 0 6px 24px #0003);
          font:13px var(--mg-font-sans, system-ui);
        }
        .mg-link-menu::backdrop { background:transparent; }
        .mg-link-menu button {
          display:block; width:100%; text-align:left; padding:8px 12px; appearance:none;
          background:transparent; color:inherit; border:0; border-radius:6px;
          font:inherit; cursor:pointer;
        }
        .mg-link-menu button:is(:hover, :focus-visible) {
          outline:none; background:var(--mg-bg-hover, #8883);
        }
      `;
      menu.append(style);
      const zh = document.documentElement.lang === 'zh-CN';
      menu.setAttribute('aria-label', zh ? '链接操作' : 'Link actions');
      function item(label, action) {
        const button = doc.createElement('button');
        button.type = 'button';
        button.textContent = label;
        button.onclick = e => {
          if (!e.isTrusted) return;
          menu.close();
          action();
        };
        menu.append(button);
      }
      item(zh ? '在默认浏览器中打开或下载' : 'Open or download in default browser', () => open(href));
      item(zh ? '复制链接地址' : 'Copy link address', () => navigator.clipboard.writeText(href));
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

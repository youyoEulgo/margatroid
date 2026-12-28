// WebKitGTK: translate the active text control's caret to the top-level viewport.
(() => {
  if (window !== top) return;
  let pending = false;
  function update() {
    pending = false;
    const channel = window.webkit?.messageHandlers?.margatroidCaret;
    if (!channel || !document.hasFocus()) return;
    const frame = document.activeElement;
    const nested = frame?.matches("iframe[srcdoc]");
    const input = nested ? frame.contentDocument?.activeElement : frame;
    if (
      !input?.matches(
        "textarea, input[type=text], input:not([type]), input[type=search]",
      ) ||
      input.readOnly
    )
      return;
    const style = input.ownerDocument.defaultView.getComputedStyle(input);
    const mirror = input.ownerDocument.createElement("div");
    mirror.style.cssText =
      "position:fixed;left:0;top:0;visibility:hidden;pointer-events:none;overflow:hidden;box-sizing:border-box;";
    for (const name of [
      "font",
      "lineHeight",
      "letterSpacing",
      "wordSpacing",
      "tabSize",
      "padding",
      "direction",
      "textAlign",
      "textIndent",
      "wordBreak",
      "overflowWrap",
    ]) {
      mirror.style[name] = style[name];
    }
    mirror.style.width = `${input.clientWidth}px`;
    mirror.style.whiteSpace = input.tagName === "TEXTAREA" ? "pre-wrap" : "pre";
    const offset =
      input.selectionDirection === "backward"
        ? input.selectionStart
        : input.selectionEnd;
    const mark = input.ownerDocument.createElement("span");
    mark.textContent = input.value.slice(offset) || "\u200b";
    mirror.append(input.value.slice(0, offset), mark);
    input.ownerDocument.body.append(mirror);
    const pos = mark.getClientRects()[0];
    mirror.remove();
    if (!pos) return;
    const box = input.getBoundingClientRect();
    const origin = nested ? frame.getBoundingClientRect() : { left: 0, top: 0 };
    // Scrolling can finish one paint after selectionchange. Stay in the visible control.
    const clamp = (v, max) => Math.max(0, Math.min(v, max));
    const x =
      origin.left +
      box.left +
      input.clientLeft +
      clamp(pos.left - input.scrollLeft, input.clientWidth);
    const y =
      origin.top +
      box.top +
      input.clientTop +
      clamp(pos.top - input.scrollTop, input.clientHeight - pos.height);
    // No text or selection is passed to native code.
    channel.postMessage(JSON.stringify([x, y, pos.height].map(Math.round)));
  }
  function schedule() {
    if (!pending) requestAnimationFrame(update);
    pending = true;
  }
  function observe(win) {
    for (const name of [
      "focus",
      "selectionchange",
      "input",
      "scroll",
      "resize",
      "compositionend",
    ]) {
      win.addEventListener(name, schedule, true);
    }
  }
  observe(window);
  document.addEventListener(
    "load",
    (e) => {
      if (e.target.matches?.("iframe[srcdoc]") && e.target.contentDocument)
        observe(e.target.contentWindow);
    },
    true,
  );
})();

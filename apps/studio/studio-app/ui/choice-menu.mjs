// Keep the select as the form control and keyboard focus target. Its options
// are read when opened, including plans or GPU models added after mount.
const selector = "select.studio-choice";
let current;
let serial = 0;

function place(select, menu) {
  const rect = select.getBoundingClientRect(), gap = 4, edge = 8;
  const below = innerHeight - rect.bottom - gap - edge;
  const above = rect.top - gap - edge;
  menu.style.width = Math.min(rect.width, innerWidth - edge * 2) + "px";
  menu.style.left = Math.max(edge, Math.min(rect.left, innerWidth - menu.offsetWidth - edge)) + "px";
  const upward = below < Math.min(240, menu.scrollHeight + 4) && above > below;
  menu.style.maxHeight = Math.max(1, Math.min(240, upward ? above : below)) + "px";
  menu.style.top = (upward ? rect.top - gap - menu.offsetHeight : rect.bottom + gap) + "px";
}

function show(select) {
  current?.close();
  const options = Array.from(select.options).filter(option => !option.matches(":disabled") && !option.hidden);
  if (!options.length || select.matches(":disabled")) return;
  const menu = document.createElement("div");
  menu.className = "choice-menu";
  menu.id = "studio-choices-" + ++serial;
  menu.popover = "manual";
  menu.setAttribute("role", "listbox");
  const label = select.getAttribute("aria-label") ?? select.labels?.[0]?.firstChild?.textContent?.trim();
  if (label) menu.setAttribute("aria-label", label);
  const items = options.map((option, i) => {
    const item = document.createElement("div");
    item.setAttribute("role", "option");
    item.setAttribute("aria-selected", String(option.selected));
    item.id = menu.id + "-" + i;
    item.textContent = option.label;
    item.onclick = () => choose(i);
    item.onpointermove = () => { if (cursor !== i) highlight(i); };
    menu.append(item);
    return item;
  });

  let cursor = Math.max(0, options.findIndex(option => option.selected));
  function highlight(next) {
    items[cursor].classList.remove("highlight");
    cursor = Math.max(0, Math.min(next, items.length - 1));
    items[cursor].classList.add("highlight");
    select.setAttribute("aria-activedescendant", items[cursor].id);
    const row = items[cursor].getBoundingClientRect(), box = menu.getBoundingClientRect();
    if (row.top < box.top) menu.scrollTop -= box.top - row.top + 4;
    if (row.bottom > box.bottom) menu.scrollTop += row.bottom - box.bottom + 4;
  }
  function onScroll(event) {
    if (!event.composedPath().includes(menu)) close();
  }
  function close() {
    if (current?.menu !== menu) return;
    current = undefined;
    root.removeEventListener("scroll", onScroll, true);
    select.removeEventListener("blur", close);
    for (const name of ["aria-activedescendant", "aria-controls"]) select.removeAttribute(name);
    select.setAttribute("aria-expanded", "false");
    menu.remove();
  }
  function choose(index) {
    const option = options[index];
    close();
    if (!select.contains(option) || select.matches(":disabled") || option.matches(":disabled") || option.selected) return;
    select.selectedIndex = option.index;
    for (const type of ["input", "change"]) select.dispatchEvent(new Event(type, {bubbles:true}));
  }
  let prefix = "", lastTyped = 0;
  function key(event) {
    switch (event.key) {
      case "ArrowDown": highlight(cursor + 1); break;
      case "ArrowUp": highlight(cursor - 1); break;
      case "Home": highlight(0); break;
      case "End": highlight(items.length - 1); break;
      case " ": case "Enter": choose(cursor); break;
      case "Escape": close(); break;
      case "Tab": close(); return;
      default: {
        if (event.key.length !== 1 || event.ctrlKey || event.metaKey || event.altKey) return;
        const now = performance.now();
        prefix = (now - lastTyped > 700 ? "" : prefix) + event.key.toLocaleLowerCase();
        lastTyped = now;
        const next = options.findIndex(option => option.label.toLocaleLowerCase().startsWith(prefix));
        if (next >= 0) highlight(next);
      }
    }
    event.preventDefault();
    event.stopPropagation();
  }

  const root = select.getRootNode();
  (select.closest('[role="dialog"]') ?? (root instanceof ShadowRoot ? root : select.closest(".studio"))).append(menu);
  current = {select, menu, key, close};
  select.focus({preventScroll:true});
  select.setAttribute("aria-expanded", "true");
  select.setAttribute("aria-controls", menu.id);
  menu.addEventListener("toggle", () => { if (!menu.matches(":popover-open")) close(); });
  menu.addEventListener("mousedown", event => event.preventDefault());
  root.addEventListener("scroll", onScroll, true);
  select.addEventListener("blur", close);
  menu.showPopover();
  place(select, menu);
  highlight(cursor);
}

if ("showPopover" in HTMLElement.prototype) {
  function trigger(event) {
    const select = event.composedPath()[0];
    return select instanceof HTMLSelectElement && select.matches(selector) ? select : null;
  }
  document.addEventListener("mousedown", event => {
    const select = trigger(event);
    if (current && select !== current.select && !event.composedPath().includes(current.menu)) current.close();
    if (!select || event.button !== 0) return;
    event.preventDefault();
    if (current?.select === select) current.close();
    else show(select);
  });
  document.addEventListener("keydown", event => {
    const select = trigger(event);
    if (!select) return;
    if (current?.select === select) current.key(event);
    else if (["Enter", " ", "ArrowDown", "ArrowUp"].includes(event.key)) {
      event.preventDefault();
      show(select);
    }
  }, true);
  window.addEventListener("resize", () => current?.close());
  window.addEventListener("blur", () => current?.close());
}

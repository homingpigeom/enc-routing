// Scrollable marina dropdown for the route fields (inputs with
// data-harbor-field). One list element is shared and placed under the
// field in use. Picking an entry sets the field and fires "change".
export function setupSuggestions(getItems) {
  const list = document.getElementById("harbor-suggestions");
  let field = null;
  let items = [];
  let active = -1;
  // Keeps focus in the field when the list or its scrollbar is clicked.
  list.addEventListener("mousedown", (event) => event.preventDefault());

  const isHarborField = (el) => el?.dataset && "harborField" in el.dataset;

  function place() {
    const r = field.getBoundingClientRect();
    list.style.left = `${r.left}px`;
    list.style.width = `${r.width}px`;
    const below = window.innerHeight - r.bottom;
    if (below < 200 && r.top > below) {
      list.style.top = "";
      list.style.bottom = `${window.innerHeight - r.top + 4}px`;
      list.style.maxHeight = `${Math.min(260, r.top - 8)}px`;
    } else {
      list.style.bottom = "";
      list.style.top = `${r.bottom + 4}px`;
      list.style.maxHeight = `${Math.min(260, below - 8)}px`;
    }
  }

  function render() {
    const query = field.value.trim().toLowerCase();
    items = getItems().filter((item) => !query || item.label.toLowerCase().includes(query));
    active = -1;
    list.replaceChildren(...items.map((item, i) => {
      const row = document.createElement("div");
      row.className = "suggestion";
      row.setAttribute("role", "option");
      const name = document.createElement("span");
      name.className = "name";
      name.textContent = item.name;
      row.append(name);
      if (item.meta) {
        const meta = document.createElement("span");
        meta.className = "meta";
        meta.textContent = item.meta;
        row.append(meta);
      }
      // mousedown, not click: keeps focus in the field.
      row.addEventListener("mousedown", (event) => {
        event.preventDefault();
        pick(i);
      });
      return row;
    }));
    list.hidden = items.length === 0;
    if (!list.hidden) {
      place();
      list.scrollTop = 0;
    }
  }

  function open(el) {
    field = el;
    render();
  }

  function close() {
    list.hidden = true;
    field = null;
    active = -1;
  }

  function highlight(i) {
    list.children[active]?.classList.remove("active");
    active = Math.max(0, Math.min(items.length - 1, i));
    const row = list.children[active];
    row?.classList.add("active");
    row?.scrollIntoView({ block: "nearest" });
  }

  function pick(i) {
    const el = field;
    el.value = items[i].label;
    close();
    el.dispatchEvent(new Event("change", { bubbles: true }));
  }

  document.addEventListener("focusin", (event) => {
    if (isHarborField(event?.target)) open(event.target);
  });
  document.addEventListener("focusout", (event) => {
    if (event?.target === field) close();
  });
  document.addEventListener("input", (event) => {
    if (event?.target === field) render();
  });
  // Clicking a field opens the list, also when the field already has focus.
  document.addEventListener("mousedown", (event) => {
    if (isHarborField(event?.target) && list.hidden) open(event.target);
  });
  // Capture phase, so Enter on a highlighted entry is handled before the
  // field's own Enter handler.
  document.addEventListener("keydown", (event) => {
    if (!field || event?.target !== field || list.hidden) return;
    if (event.key === "ArrowDown") {
      event.preventDefault();
      highlight(active + 1);
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      highlight(active - 1);
    } else if (event.key === "Enter" && active >= 0) {
      event.preventDefault();
      event.stopPropagation();
      const el = field;
      pick(active);
      el.blur();
    } else if (event.key === "Escape") {
      close();
    }
  }, true);
  window.addEventListener("resize", () => { if (field && !list.hidden) place(); });
  document.addEventListener("scroll", () => { if (field && !list.hidden) place(); }, true);

  return {
    // Call when the item list changes, e.g. once marinas finish loading.
    refresh() {
      if (field) render();
    },
  };
}

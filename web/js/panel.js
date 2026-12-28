// Sidebar open/closed and the About dialog. Both remember their state in
// localStorage: the sidebar how it was left, About whether it was seen.
const SIDEBAR_KEY = "enc-routing:sidebar";
const ABOUT_KEY = "enc-routing:about-seen";

function stored(key) {
  try { return localStorage.getItem(key); } catch { return null; }
}
function store(key, value) {
  try { localStorage.setItem(key, value); } catch { /* private mode */ }
}

export function setupPanel() {
  const toggle = document.getElementById("sidebar-toggle");
  const small = window.matchMedia("(max-width: 720px)").matches;

  const setOpen = (open) => {
    document.body.classList.toggle("sidebar-closed", !open);
    toggle.setAttribute("aria-expanded", String(open));
  };
  const saved = stored(SIDEBAR_KEY);
  setOpen(saved ? saved === "open" : !small);
  toggle.addEventListener("click", () => {
    const open = document.body.classList.contains("sidebar-closed");
    setOpen(open);
    store(SIDEBAR_KEY, open ? "open" : "closed");
  });

  const about = document.getElementById("about");
  const close = () => {
    about.close();
    store(ABOUT_KEY, "1");
  };
  document.getElementById("about-open").addEventListener("click", () => about.showModal());
  document.getElementById("about-close").addEventListener("click", close);
  document.getElementById("about-ok").addEventListener("click", close);
  // A click on the backdrop lands on the dialog itself, outside its content box.
  about.addEventListener("click", (e) => {
    const r = about.getBoundingClientRect();
    const inside = e.clientX >= r.left && e.clientX <= r.right
      && e.clientY >= r.top && e.clientY <= r.bottom;
    if (!inside) close();
  });
  about.addEventListener("cancel", () => store(ABOUT_KEY, "1"));
  if (!stored(ABOUT_KEY)) about.showModal();
}

const toast = document.getElementById("route-toast");
let hideTimeout = null;

const AUTO_HIDE_MS = 5_000;

export function showToast(text, kind = "") {
  clearTimeout(hideTimeout);
  toast.textContent = "";
  if (kind === "busy") {
    const dot = document.createElement("span");
    dot.className = "spinner";
    toast.append(dot);
  }
  toast.append(document.createTextNode(text));
  toast.className = kind ? `toast open ${kind}` : "toast open";
  if (kind !== "busy") {
    hideTimeout = setTimeout(hideToast, AUTO_HIDE_MS);
  }
}

export function hideToast() {
  clearTimeout(hideTimeout);
  toast.classList.remove("open");
}

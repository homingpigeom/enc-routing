// The GPX download button.

let gpx = null;
let gpxName = "route";

// A file name from the route name: letters, digits and dashes.
function fileName(name) {
  const base = name.replace(/[^A-Za-z0-9]+/g, "-").replace(/^-|-$/g, "");
  return `${base || "route"}.gpx`;
}

export function setGpx(text, name) {
  gpx = text ?? null;
  gpxName = name ?? "route";
  document.getElementById("route-gpx").disabled = !gpx;
}

export function clearGpx() {
  setGpx(null);
}

export function setupGpxDownload() {
  document.getElementById("route-gpx").addEventListener("click", () => {
    if (!gpx) return;
    const url = URL.createObjectURL(new Blob([gpx], { type: "application/gpx+xml" }));
    const link = document.createElement("a");
    link.href = url;
    link.download = fileName(gpxName);
    link.click();
    URL.revokeObjectURL(url);
  });
}

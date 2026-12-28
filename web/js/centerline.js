import { BY_COMPONENT, CENTERLINE_LABEL_MIN_ZOOM, CENTERLINE_MIN_ZOOM } from "./config.js";
import { addThemedLayer } from "./theme.js";
import { empty } from "./util.js";

export function addCenterlineLayers(map) {
  map.addSource("centerline", { type: "geojson", data: empty() });

  addThemedLayer(map, {
    id: "centerline-edges",
    type: "line",
    source: "centerline",
    layout: { visibility: "none", "line-cap": "round", "line-join": "round" },
    paint: {
      "line-color": BY_COMPONENT,
      "line-width": ["interpolate", ["linear"], ["zoom"], 9, 1, 14, 3],
      "line-opacity": 0.9,
    },
  });

  // No text-font: the default stack is whatever the basemap's glyph endpoint
  // serves, and naming a missing one silently drops every label.
  addThemedLayer(map, {
    id: "centerline-labels",
    type: "symbol",
    source: "centerline",
    minzoom: CENTERLINE_LABEL_MIN_ZOOM,
    // One label per component: the server marks a single anchor edge, so a
    // channel is named once rather than stamped along all of its edges.
    filter: ["==", ["get", "anchor"], true],
    layout: {
      visibility: "none",
      "symbol-placement": "point",
      "text-field": ["to-string", ["get", "component"]],
      "text-size": 11,
      "text-letter-spacing": 0.05,
    },
    paint: {
      "text-color": "#ffffff",
      "text-halo-color": BY_COMPONENT,
      "text-halo-width": 2,
    },
  });
}

export function setupCenterline(map) {
  const box = document.getElementById("centerline-box");
  const hint = document.getElementById("centerline-hint");
  let pending = null;
  let debounce = null;
  let covered = null; // bbox of the last response

  const clear = () => {
    covered = null;
    map.getSource("centerline").setData(empty());
  };

  const inside = (view) => covered
    && view[0] >= covered[0] && view[1] >= covered[1]
    && view[2] <= covered[2] && view[3] <= covered[3];

  async function load() {
    if (!box.checked) return;

    const zoomedOut = map.getZoom() < CENTERLINE_MIN_ZOOM;
    hint.hidden = !zoomedOut;
    if (zoomedOut) {
      clear();
      return;
    }

    const b = map.getBounds();
    const view = [b.getWest(), b.getSouth(), b.getEast(), b.getNorth()];

    // Whole components come back, so a view inside the last response is already
    // fully drawn.
    if (inside(view)) return;

    if (pending) pending.abort();
    pending = new AbortController();

    try {
      const res = await fetch(`/centerline?bbox=${view.join(",")}`, { signal: pending.signal });
      if (!res.ok) {
        clear();
        return;
      }
      const geojson = await res.json();
      map.getSource("centerline").setData(geojson);
      covered = geojson.truncated ? null : view;
      if (geojson.truncated) {
        console.warn("centerline: response truncated, zoom in for the whole graph");
      }
    } catch (e) {
      if (e.name !== "AbortError") clear();
    }
  }

  box.addEventListener("change", () => (box.checked ? load() : clear()));
  map.on("moveend", () => {
    clearTimeout(debounce);
    debounce = setTimeout(load, 250);
  });
}

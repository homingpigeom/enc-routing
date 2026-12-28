import { OVERHEAD_MIN_ZOOM, OVERHEAD_PATH } from "./config.js";
import { addThemedLayer } from "./theme.js";

const BLOCKED = "#e5484d";
const CLEAR = "#8a9299";

const LAYERS = ["overhead-fill", "overhead-outline"];

// The air draft from the panel, or null when the field is empty.
function airDraft() {
  const typed = parseFloat(document.getElementById("air-draft").value.replace(",", "."));
  return Number.isFinite(typed) ? typed : null;
}

// Red where the vessel cannot pass: no charted clearance, or lower than the
// air draft. Grey elsewhere, and everywhere without an air draft.
function colour() {
  const needed = airDraft();
  if (needed === null) return CLEAR;
  return [
    "case",
    ["!", ["has", "clearance"]], BLOCKED,
    ["<", ["get", "clearance"], needed], BLOCKED,
    CLEAR,
  ];
}

export function addOverheadLayers(map) {
  map.addSource("overhead", {
    type: "vector",
    url: `pmtiles://${OVERHEAD_PATH}`,
  });

  map.addLayer({
    id: "overhead-fill",
    type: "fill",
    source: "overhead",
    "source-layer": "overhead",
    minzoom: OVERHEAD_MIN_ZOOM,
    paint: {
      "fill-color": colour(),
      "fill-opacity": 0.7,
    },
  });

  map.addLayer({
    id: "overhead-outline",
    type: "line",
    source: "overhead",
    "source-layer": "overhead",
    minzoom: OVERHEAD_MIN_ZOOM,
    paint: {
      "line-color": colour(),
      "line-width": ["interpolate", ["linear"], ["zoom"], 10, 1.5, 16, 3],
    },
  });

  // No text-font: the default stack is whatever the basemap's glyph endpoint serves.
  addThemedLayer(map, {
    id: "overhead-labels",
    type: "symbol",
    source: "overhead",
    "source-layer": "overhead",
    minzoom: 13,
    layout: {
      "symbol-placement": "point",
      "text-field": [
        "case",
        ["has", "clearance"],
        ["concat", ["to-string", ["get", "clearance"]], " m"],
        "no clearance",
      ],
      "text-size": 11,
      "text-offset": [0, 1],
    },
    paint: {
      "text-color": { light: "#1c2024", dark: "#edeef0" },
      "text-halo-color": { light: "#ffffff", dark: "#0b0f12" },
      "text-halo-width": 1.5,
    },
  });
}

// Recolours the spans when the air draft changes.
export function setupOverhead(map) {
  const repaint = () => {
    for (const id of LAYERS) {
      if (!map.getLayer(id)) continue;
      const prop = id === "overhead-fill" ? "fill-color" : "line-color";
      map.setPaintProperty(id, prop, colour());
    }
  };
  const field = document.getElementById("air-draft");
  field.addEventListener("input", repaint);
  field.addEventListener("change", repaint);
  repaint();
}

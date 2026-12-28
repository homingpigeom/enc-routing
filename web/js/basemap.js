import { BOYLAT_PATH, DEPARE_PATH } from "./config.js";
import { addThemedLayer } from "./theme.js";

const DEPARE_OPACITY = 0.6;
const BUOY_OPACITY = 0.78;
const BUOY_STROKE_OPACITY = 0.6;

// [layer, paint property, normal value, dimmed value]. The normal values are
// the ones the layers below are created with, so the chart cannot come back
// from a dim at the wrong opacity.
export const CHART_DIM = [
  ["depare-fill", "fill-opacity", DEPARE_OPACITY, 0.18],
  ["boylat-points", "circle-opacity", BUOY_OPACITY, 0.35],
  ["boylat-points", "circle-stroke-opacity", BUOY_STROKE_OPACITY, 0.35],
];

export function addBaseLayers(map) {
  map.addSource("depare", {
    type: "vector",
    url: `pmtiles://${DEPARE_PATH}`,
  });

  addThemedLayer(map, {
    id: "depare-fill",
    type: "fill",
    source: "depare",
    "source-layer": "depare",
    paint: {
      // Shallow bands are warm. On the light map deeper water gets a darker
      // blue, so charted deep water stays distinct from the basemap's own
      // water. On the dark map the two deepest bands lighten instead: dark
      // values there composite to within dE 9-10 of dark-matter's water
      // (#2C353C), making charted deep water look unsurveyed.
      "fill-color": {
        light: [
          "interpolate", ["linear"], ["coalesce", ["get", "drval2"], 0],
          0, "#e5484d", 2, "#f5a524", 5, "#a5d8ea", 10, "#6fb6d8", 20, "#4590c4", 50, "#2f6fa6",
        ],
        dark: [
          "interpolate", ["linear"], ["coalesce", ["get", "drval2"], 0],
          0, "#ff6a5c", 2, "#ffb347", 5, "#5ec8d8", 10, "#2f7fa8", 20, "#4ba3bf", 50, "#7cc4d6",
        ],
      },
      "fill-opacity": DEPARE_OPACITY,
    },
  });

  map.addSource("boylat", {
    type: "vector",
    url: `pmtiles://${BOYLAT_PATH}`,
  });

  addThemedLayer(map, {
    id: "boylat-points",
    type: "circle",
    source: "boylat",
    "source-layer": "boylat",
    paint: {
      "circle-radius": ["interpolate", ["linear"], ["zoom"], 8, 1.25, 12, 2.25, 18, 4.5],
      "circle-color": {
        light: ["match", ["get", "mark_colour"],
          "red", "#e4232f", "green", "#1fae4a", "preferred-channel", "#d97706", "#9aa0a6"],
        dark: ["match", ["get", "mark_colour"],
          "red", "#e4232f", "green", "#1fae4a", "preferred-channel", "#f5a623", "#9aa0a6"],
      },
      "circle-opacity": BUOY_OPACITY,
      "circle-stroke-color": { light: "#ffffff", dark: "#0b0f12" },
      "circle-stroke-width": 0.75,
      "circle-stroke-opacity": BUOY_STROKE_OPACITY,
    },
  });
}

// Fairways and dredged areas, coloured by channel class.

import { CHANNELS_PATH } from "./config.js";
import { addThemedLayer } from "./theme.js";

// small_craft green, general blue, none (not a route) grey, ship purple.
const CLASS_COLOUR = {
  light: ["match", ["get", "chan_class"],
    "small_craft", "#16a34a", "ship", "#9333ea", "none", "#6b7280", "#2563eb"],
  dark: ["match", ["get", "chan_class"],
    "small_craft", "#4ade80", "ship", "#c084fc", "none", "#9ca3af", "#60a5fa"],
};

export function addChannelLayers(map) {
  map.addSource("channels", {
    type: "vector",
    url: `pmtiles://${CHANNELS_PATH}`,
  });

  addThemedLayer(map, {
    id: "channels-fill",
    type: "fill",
    source: "channels",
    "source-layer": "channels",
    paint: {
      "fill-color": CLASS_COLOUR,
      "fill-opacity": 0.25,
    },
  });

  addThemedLayer(map, {
    id: "channels-outline",
    type: "line",
    source: "channels",
    "source-layer": "channels",
    paint: {
      "line-color": CLASS_COLOUR,
      "line-width": ["interpolate", ["linear"], ["zoom"], 8, 0.5, 14, 1.5],
      "line-opacity": 0.8,
    },
  });
}

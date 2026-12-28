// The GPX waypoints: straight legs and numbered points over the route.

import { addThemedLayer } from "./theme.js";
import { empty } from "./util.js";

const COLOUR = { light: "#111827", dark: "#f9fafb" };
const HALO = { light: "#ffffff", dark: "#0b0f12" };

// The same names as the GPX file: the start and end names, else WPnnn.
function waypointName(index, count, startName, endName) {
  if (index === 0) return startName;
  if (index === count - 1) return endName;
  return `WP${String(index + 1).padStart(3, "0")}`;
}

export function addWaypointLayers(map) {
  map.addSource("waypoints", { type: "geojson", data: empty() });

  addThemedLayer(map, {
    id: "waypoint-legs",
    type: "line",
    source: "waypoints",
    filter: ["==", ["geometry-type"], "LineString"],
    paint: {
      "line-color": COLOUR,
      "line-width": 1.5,
      "line-dasharray": [4, 3],
      "line-opacity": 0.8,
    },
  });

  addThemedLayer(map, {
    id: "waypoint-points",
    type: "circle",
    source: "waypoints",
    filter: ["==", ["geometry-type"], "Point"],
    paint: {
      "circle-radius": 4,
      "circle-color": HALO,
      "circle-stroke-color": COLOUR,
      "circle-stroke-width": 1.5,
    },
  });

  // No text-font: the default stack is whatever the basemap's glyph endpoint serves.
  addThemedLayer(map, {
    id: "waypoint-labels",
    type: "symbol",
    source: "waypoints",
    filter: ["==", ["geometry-type"], "Point"],
    minzoom: 11,
    layout: {
      "text-field": ["get", "name"],
      "text-size": 11,
      "text-offset": [0, 1.1],
      "text-anchor": "top",
    },
    paint: {
      "text-color": COLOUR,
      "text-halo-color": HALO,
      "text-halo-width": 1.5,
    },
  });
}

export function setWaypoints(map, waypoints, names = {}) {
  const source = map.getSource("waypoints");
  if (!source) return;
  if (!waypoints?.length) {
    source.setData(empty());
    return;
  }
  const count = waypoints.length;
  const startName = names.start_name ?? "START";
  const endName = names.end_name ?? "END";
  const features = [
    {
      type: "Feature",
      geometry: { type: "LineString", coordinates: waypoints },
      properties: {},
    },
    ...waypoints.map((point, index) => ({
      type: "Feature",
      geometry: { type: "Point", coordinates: point },
      properties: { name: waypointName(index, count, startName, endName) },
    })),
  ];
  source.setData({ type: "FeatureCollection", features });
}

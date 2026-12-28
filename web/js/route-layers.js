import { addThemedLayer } from "./theme.js";
import { empty } from "./util.js";

const SEARCH_STAGES = [
  {
    id: "single",
    grid: { light: "#64748b", dark: "#d7e3ee" },
    steps: { light: "#0e7490", dark: "#5ec8d8" },
    route: { light: "#b45309", dark: "#ffd166" },
  },
  {
    id: "coarse",
    grid: { light: "#475569", dark: "#9db4c7" },
    steps: { light: "#1d4ed8", dark: "#4fa6d8" },
    route: { light: "#b45309", dark: "#ffd166" },
  },
  {
    id: "fine-initial",
    grid: { light: "#64748b", dark: "#d7e3ee" },
    steps: { light: "#0e7490", dark: "#5ec8d8" },
    route: { light: "#c2410c", dark: "#ffb347" },
  },
  {
    id: "fine-widened",
    grid: { light: "#57534e", dark: "#bdced9" },
    steps: { light: "#047857", dark: "#69bfae" },
    route: { light: "#a16207", dark: "#f5a623" },
  },
  {
    id: "fine-full",
    grid: { light: "#52525b", dark: "#c9d1d6" },
    steps: { light: "#0369a1", dark: "#77a6bc" },
    route: { light: "#92400e", dark: "#e9c46a" },
  },
];

// Anything to do with a charted centerline is violet: a step the search took
// along one, or a stretch of route that ended up on one. Centerline expansions
// keep this colour in every stage, unlike the per-stage lattice layers below.
const CENTERLINE = { light: "#7c3aed", dark: "#b06ef5" };

// The route is drawn in three states. The grid can cross channel water without
// taking the centerline, and on a long transit most of the channel distance is
// exactly that, so a channel run and a centerline run are coloured separately.
const ROUTE_IN_CHANNEL = { light: "#ea580c", dark: "#ffa94d" };
const ROUTE_OPEN_WATER = { light: "#2563eb", dark: "#63b3ed" };

function stageFilter(debug, stage) {
  return ["all", ["==", ["get", "debug"], debug], ["==", ["get", "stage"], stage]];
}

export function addRouteLayers(map) {
  map.addSource("route", { type: "geojson", data: empty() });
  const routeWidth = ["interpolate", ["linear"], ["zoom"], 8, 2, 14, 4];
  const debugPointRadius = ["interpolate", ["linear"], ["zoom"], 8, 1, 14, 2.5];
  const layout = { "line-cap": "round", "line-join": "round" };

  addThemedLayer(map, {
    id: "debug-grid-bounds",
    type: "line",
    source: "route",
    filter: ["==", ["get", "debug"], "grid_bounds"],
    layout,
    paint: {
      "line-color": "#174ea6",
      "line-width": 2.5,
      "line-opacity": 0.95,
    },
  });

  for (const stage of SEARCH_STAGES) {
    addThemedLayer(map, {
      id: `debug-${stage.id}-grid`,
      type: "line",
      source: "route",
      filter: stageFilter("grid", stage.id),
      layout,
      paint: {
        "line-color": stage.grid,
        "line-width": 0.35,
        "line-opacity": 0.42,
      },
    });

    addThemedLayer(map, {
      id: `debug-${stage.id}-preferred`,
      type: "circle",
      source: "route",
      filter: stageFilter("grid_preferred", stage.id),
      paint: {
        "circle-radius": debugPointRadius,
        "circle-color": { light: "#d97706", dark: "#f5a623" },
        "circle-opacity": 0.72,
      },
    });

    addThemedLayer(map, {
      id: `debug-${stage.id}-steps`,
      type: "circle",
      source: "route",
      filter: stageFilter("grid_steps", stage.id),
      paint: {
        "circle-radius": debugPointRadius,
        "circle-color": stage.steps,
        "circle-opacity": 0.45,
      },
    });

    // Drawn larger and opaquer than lattice steps: there are far fewer of them.
    addThemedLayer(map, {
      id: `debug-${stage.id}-centerline`,
      type: "circle",
      source: "route",
      filter: stageFilter("grid_centerline", stage.id),
      paint: {
        "circle-radius": ["interpolate", ["linear"], ["zoom"], 8, 1.6, 14, 3.5],
        "circle-color": CENTERLINE,
        "circle-opacity": 0.85,
      },
    });
  }

  addThemedLayer(map, {
    id: "route-casing",
    type: "line",
    source: "route",
    filter: ["all", ["==", ["geometry-type"], "LineString"], ["!", ["has", "debug"]]],
    layout,
    paint: {
      "line-color": "#ffffff",
      "line-width": ["interpolate", ["linear"], ["zoom"], 8, 5, 14, 8],
      "line-opacity": 0.9,
    },
  });

  addThemedLayer(map, {
    id: "route-line",
    type: "line",
    source: "route",
    filter: ["all", ["==", ["geometry-type"], "LineString"], ["!", ["has", "debug"]]],
    layout,
    paint: {
      "line-color": Object.fromEntries(["light", "dark"].map((t) => [t, [
        "case",
        ["==", ["get", "centerline"], true], CENTERLINE[t],
        ["==", ["get", "channel"], true], ROUTE_IN_CHANNEL[t],
        ROUTE_OPEN_WATER[t],
      ]])),
      "line-width": routeWidth,
      "line-opacity": 0.95,
    },
  });

  for (const stage of SEARCH_STAGES) {
    addThemedLayer(map, {
      id: `debug-${stage.id}-raw`,
      type: "line",
      source: "route",
      filter: stageFilter("grid_raw", stage.id),
      paint: {
        "line-color": stage.route,
        "line-width": 1.5,
        "line-dasharray": [2, 2],
        "line-opacity": 0.9,
      },
    });
  }
}

import { CHART_DIM } from "./basemap.js";

const DEBUG_LAYER_SUFFIX = {
  grid: "grid",
  grid_preferred: "preferred",
  grid_steps: "steps",
  grid_centerline: "centerline",
  grid_raw: "raw",
};

let mapInstance = null;
let searchSelectors = [];
let availableSearchLayers = new Set();
let syncPanel = () => {};

function returnedSearchLayers(route) {
  const layers = new Set();
  for (const feature of route?.features ?? []) {
    const properties = feature.properties ?? {};
    if (properties.debug === "grid_bounds") {
      layers.add("debug-grid-bounds");
    } else if (properties.stage && DEBUG_LAYER_SUFFIX[properties.debug]) {
      layers.add(`debug-${properties.stage}-${DEBUG_LAYER_SUFFIX[properties.debug]}`);
    }
  }
  return layers;
}

function setVisibility(box) {
  if (!mapInstance) return;
  for (const id of box.dataset.layer.split(",")) {
    if (mapInstance.getLayer(id)) {
      mapInstance.setLayoutProperty(
        id,
        "visibility",
        box.checked && !box.disabled ? "visible" : "none",
      );
    }
  }
}

function syncSearchSelectors() {
  for (const box of searchSelectors) {
    const hasReturnedData = box.dataset.layer
      .split(",")
      .some((id) => availableSearchLayers.has(id));
    box.disabled = !hasReturnedData;
    setVisibility(box);
  }
}

// The server sends debug geometry only for passes it actually ran. Keep the
// corresponding controls inert until their data is present in the route source.
export function setSearchLayerAvailability(route) {
  availableSearchLayers = returnedSearchLayers(route);
  syncSearchSelectors();
  syncPanel();
}

export function setupLayers(map) {
  mapInstance = map;
  const panel = document.getElementById("layers");
  const debugBox = document.getElementById("p-debug");

  const boxes = [...panel.querySelectorAll("input[type=checkbox]")];
  const gridBoxes = boxes.filter((b) => "searchGeometry" in b.dataset);
  searchSelectors = boxes.filter((b) => "searchSelector" in b.dataset);

  function sync() {
    panel.classList.toggle("searching", debugBox.checked);

    // Chart fades back while search geometry is on top of it.
    const dim = debugBox.checked && gridBoxes.some((b) => b.checked && !b.disabled);
    for (const [layer, prop, normal, dimmed] of CHART_DIM) {
      if (map.getLayer(layer)) {
        map.setPaintProperty(layer, prop, dim ? dimmed : normal);
      }
    }
  }

  syncPanel = sync;

  for (const box of boxes) {
    box.addEventListener("change", () => {
      setVisibility(box);
      sync();
    });
    setVisibility(box);
  }

  debugBox.addEventListener("change", sync);
  syncSearchSelectors();
  sync();
}

// Smoke-test the viewer's JavaScript without a browser.
//
// The viewer is plain ES modules driven entirely by DOM events, so a name that
// goes missing in a refactor shows up only when a user clicks the right thing.
// This stubs the DOM and MapLibre, runs every setup function, then fires every
// handler they registered. That covers the paths a headless browser cannot:
// MapLibre needs a WebGL context, so `map.on("load")` never fires there.
//
//   node scripts/web/check_viewer.mjs
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, resolve } from "node:path";

const here = dirname(fileURLToPath(import.meta.url));
const web = resolve(here, "../../web");
const html = readFileSync(resolve(web, "index.html"), "utf8");

const IDS = new Set([...html.matchAll(/id="([^"]+)"/g)].map((m) => m[1]));
const LAYER_BOXES = [...html.matchAll(/<input\b([^>]*)>/g)].flatMap(([, attributes]) => {
  const layer = attributes.match(/\bdata-layer="([^"]+)"/)?.[1];
  return layer ? [{
    layer,
    searchGeometry: /data-search-geometry/.test(attributes),
    searchSelector: /data-search-selector/.test(attributes),
    checked: /\bchecked\b/.test(attributes),
    disabled: /\bdisabled\b/.test(attributes),
  }] : [];
});

const searchSelectors = LAYER_BOXES.filter((box) => box.searchSelector);
const selectedPassTwo = searchSelectors.filter(
  (box) => box.layer.startsWith("debug-fine-initial-") && box.checked,
);
const selectedOtherPass = searchSelectors.filter(
  (box) => box.layer !== "debug-grid-bounds"
    && !box.layer.startsWith("debug-fine-initial-")
    && box.checked,
);
if (selectedPassTwo.length !== 2 || selectedOtherPass.length || searchSelectors.some((box) => !box.disabled)) {
  throw new Error("Search selectors must start disabled with only pass 2 selected");
}

const handlers = [];   // every listener any module registers
const persistentElements = new Map();

function el(id = "", layerBox = null) {
  const node = {
    id,
    dataset: layerBox
      ? {
        layer: layerBox.layer,
        ...(layerBox.searchGeometry ? { searchGeometry: "" } : {}),
        ...(layerBox.searchSelector ? { searchSelector: "" } : {}),
        min: "0", max: "1000",
      }
      : { min: "0", max: "1000", lng: "-76.5", lat: "39.2" },
    checked: layerBox?.checked ?? true, disabled: layerBox?.disabled ?? false,
    value: "1", defaultValue: "1", textContent: "", title: "",
    className: "", style: {}, contains: () => false,
    classList: { toggle: () => true, contains: () => false, add() {}, remove() {} },
    setAttribute() {}, prepend() {}, append() {}, replaceChildren() {}, remove() {}, focus() {},
    addEventListener(type, fn) { handlers.push([`${id || "?"}:${type}`, fn]); },
    // Children matter: a handler registered on one of these is a path the
    // check would otherwise never reach.
    querySelectorAll(sel) {
      if (id === "menu" && sel.includes("button")) {
        return [Object.assign(el("menu-start"), { dataset: { set: "start" } }),
                Object.assign(el("menu-destination"), { dataset: { set: "destination" } }),
                Object.assign(el("menu-copy"), { dataset: { copy: "" } })];
      }
      if (id === "layers" && sel.includes("checkbox")) {
        return LAYER_BOXES.map((box) => el("box", box));
      }
      return [];
    },
  };
  return node;
}

globalThis.window = globalThis;
globalThis.addEventListener = (type, fn) => { handlers.push([`window:${type}`, fn]); };
globalThis.matchMedia = () => ({ matches: false });
globalThis.document = {
  body: el("body"),
  addEventListener(type, fn) { handlers.push([`document:${type}`, fn]); },
  getElementById(id) {
    if (!IDS.has(id)) throw new Error(`getElementById("${id}"): no such id in index.html`);
    if (id === "route-start" || id === "route-destination") {
      if (!persistentElements.has(id)) persistentElements.set(id, el(id));
      return persistentElements.get(id);
    }
    return el(id);
  },
  querySelectorAll(sel) {
    if (sel.includes("#layers input")) return LAYER_BOXES.map((box) => el("box", box));
    if (sel.includes("#route input")) return [el("draft")];
    return [];
  },
  // Resolves against the real index.html rather than handing back a stub for
  // anything asked of it. A selector that matches nothing must return null
  // here exactly as it would in a browser, or a dead lookup reads as working.
  querySelector(sel) {
    const byId = sel.match(/^#([\w-]+)$/);
    if (byId) return IDS.has(byId[1]) ? el(byId[1]) : null;

    const byLayer = sel.match(/\[data-layer="([^"]+)"\]/);
    if (byLayer) {
      const box = LAYER_BOXES.find(({ layer }) => layer === byLayer[1]);
      return box ? el("box", box) : null;
    }
    throw new Error(`querySelector("${sel}"): the check cannot resolve this selector`);
  },
  createElement: () => el(),
  createTextNode: (text) => ({ textContent: text }),
};

Object.defineProperty(globalThis.navigator, "clipboard", {
  value: { writeText: async () => {} },
  configurable: true,
});
globalThis.Option = class {
  constructor(text, value) { this.textContent = text; this.value = value; }
};
const HARBOR_DATA = {
  type: "FeatureCollection",
  features: [{
    id: "test-marina",
    type: "Feature",
    geometry: { type: "Point", coordinates: [-76.5, 39.2] },
    properties: { id: "test-marina", name: "Test Marina", category: "marina" },
  }],
};
globalThis.fetch = async (url) => {
  if (url === "/harbors.json") {
    return { ok: true, json: async () => HARBOR_DATA };
  }
  if (url === "/marina-marker.svg") {
    return { ok: true, text: async () => '<svg xmlns="http://www.w3.org/2000/svg"/>' };
  }
  return { ok: true, json: async () => ({ type: "FeatureCollection", features: [], length_m: 0 }) };
};
globalThis.Image = class {
  set src(_url) { queueMicrotask(() => this.onload?.()); }
};

const layers = new Set();
const visibility = new Map();
const images = new Set();
const layerHandlers = new Map();
const map = {
  addSource() {}, addControl() {},
  addLayer(def) { layers.add(def.id); },
  addImage(id) { images.add(id); },
  hasImage(id) { return images.has(id); },
  getLayer: (id) => (layers.has(id) ? {} : undefined),
  getSource: () => ({ setData() {} }),
  setLayoutProperty(id, property, value) {
    if (property === "visibility") visibility.set(id, value);
  },
  setPaintProperty() {},
  getZoom: () => 12,
  getCanvas: () => el("canvas"),
  queryRenderedFeatures: () => [],
  getBounds: () => ({
    getWest: () => -77, getSouth: () => 38, getEast: () => -76, getNorth: () => 40,
  }),
  on(type, ...args) {
    const fn = args.at(-1);
    if (args.length === 2) layerHandlers.set(`${type}:${args[0]}`, fn);
    handlers.push([`map:${type}`, fn]);
  },
  off() {},
};

globalThis.maplibregl = {
  Map: class {}, NavigationControl: class {}, addProtocol() {},
  Popup: class {
    setLngLat() { return this; }
    setDOMContent() { return this; }
    addTo() { return this; }
    getElement() { return el("popup"); }
    remove() {}
  },
  Marker: class {
    setLngLat() { return this; }
    addTo() { return this; }
    on() { return this; }
    setDraggable() {}
    remove() {}
    getLngLat() { return { lng: -76.5, lat: 39.2 }; }
  },
};
globalThis.pmtiles = { Protocol: class { tile = null; add() {} }, PMTiles: class {} };

const { addBaseLayers } = await import(resolve(web, "js/basemap.js"));
const { addRouteLayers } = await import(resolve(web, "js/route-layers.js"));
const { addCenterlineLayers, setupCenterline } = await import(resolve(web, "js/centerline.js"));
const { setupRouting } = await import(resolve(web, "js/routing.js"));
const { setupLayers, setSearchLayerAvailability } = await import(resolve(web, "js/layers.js"));
const { addOverheadLayers, setupOverhead } = await import(resolve(web, "js/overhead.js"));
const { addResareLayers } = await import(resolve(web, "js/resare.js"));
const { addChannelLayers } = await import(resolve(web, "js/channels.js"));
const { setupGpxDownload } = await import(resolve(web, "js/gpx-download.js"));
const { addWaypointLayers } = await import(resolve(web, "js/waypoints.js"));

addBaseLayers(map);                 // same order as main.js
addChannelLayers(map);
addResareLayers(map);
addOverheadLayers(map);
addRouteLayers(map);
addWaypointLayers(map);
addCenterlineLayers(map);
setupRouting(map);
setupGpxDownload();
setupLayers(map);
setupCenterline(map);
setupOverhead(map);
for (let tick = 0; tick < 8; tick++) await Promise.resolve();
console.log(`setup: ok, ${layers.size} layers, ${handlers.length} handlers registered`);

const harborClick = layerHandlers.get("click:harbor-points");
if (!harborClick) throw new Error("Marina click handler was not registered");
const handlersBeforePopup = handlers.length;
harborClick({ features: HARBOR_DATA.features, lngLat: { lng: -76.5, lat: 39.2 } });
const popupActions = handlers.slice(handlersBeforePopup).filter(([name]) => name === "?:click");
await popupActions[0]?.[1]({});
if (document.getElementById("route-start").value !== "Test Marina \u00b7 marina") {
  throw new Error("Selecting a marina from its popup did not fill the Start field");
}

setSearchLayerAvailability({
  features: [
    { properties: { debug: "grid", stage: "fine-initial" } },
    { properties: { debug: "grid_raw", stage: "fine-initial" } },
  ],
});
if (visibility.get("debug-fine-initial-grid") !== "visible"
  || visibility.get("debug-fine-initial-raw") !== "visible"
  || visibility.get("debug-coarse-grid") !== "none") {
  throw new Error("Search selectors did not follow the debug data returned by the route");
}
setSearchLayerAvailability();
if (visibility.get("debug-fine-initial-grid") !== "none") {
  throw new Error("Search selectors stayed enabled after debug data was cleared");
}

const event = {
  lngLat: { lng: -76.5, lat: 39.2 }, point: { x: 10, y: 10 },
  target: el("t"), preventDefault() {}, stopPropagation() {},
  clientX: 10, clientY: 10,
};

let failed = 0;
for (const [name, fn] of handlers) {
  try {
    await fn(event);
  } catch (e) {
    failed++;
    console.error(`FAIL ${name}: ${e.name}: ${e.message}`);
  }
}
console.log(failed ? `${failed} handler(s) threw` : `handlers: all ${handlers.length} ran clean`);

const declared = new Set(LAYER_BOXES.flatMap(({ layer }) => layer.split(",")));
const orphan = [...declared].filter((id) => !layers.has(id));
if (orphan.length) { failed++; console.error("checkbox names unknown layer:", orphan); }

process.exit(failed ? 1 : 0);

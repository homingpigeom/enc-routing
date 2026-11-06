import { addBaseLayers } from "./basemap.js";
import { addCenterlineLayers, setupCenterline } from "./centerline.js";
import { BOYLAT_PATH, DEPARE_PATH, START_CENTER, START_ZOOM } from "./config.js";
import { setupLayers } from "./layers.js";
import { addRouteLayers } from "./route-layers.js";
import { setupRouting } from "./routing.js";

const protocol = new pmtiles.Protocol();
maplibregl.addProtocol("pmtiles", protocol.tile);
protocol.add(new pmtiles.PMTiles(DEPARE_PATH));
protocol.add(new pmtiles.PMTiles(BOYLAT_PATH));

const map = new maplibregl.Map({
  container: "map",
  style: "https://basemaps.cartocdn.com/gl/dark-matter-gl-style/style.json",
  center: START_CENTER,
  zoom: START_ZOOM,
  // Mirror the view into the URL (#zoom/lat/lng) so any view is a permalink;
  // a hash on load takes precedence over the start view above.
  hash: true,
});

// Small screens start with the reference panels and advanced options closed.
if (window.matchMedia("(max-width: 720px)").matches) {
  for (const el of document.querySelectorAll("#info, #advanced")) el.open = false;
}

map.addControl(new maplibregl.NavigationControl(), "top-right");

map.on("load", () => {
  addBaseLayers(map);
  addRouteLayers(map);
  addCenterlineLayers(map);

  setupRouting(map);
  setupLayers(map);
  setupCenterline(map);
});

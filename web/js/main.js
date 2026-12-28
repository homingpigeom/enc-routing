import { addBaseLayers } from "./basemap.js";
import { addCenterlineLayers, setupCenterline } from "./centerline.js";
import {
  BOYLAT_PATH, CHANNELS_PATH, DEPARE_PATH, OVERHEAD_PATH, RESARE_PATH, START_CENTER, START_ZOOM,
} from "./config.js";
import { setupLayers } from "./layers.js";
import { addOverheadLayers, setupOverhead } from "./overhead.js";
import { addResareLayers } from "./resare.js";
import { addChannelLayers } from "./channels.js";
import { addWaypointLayers } from "./waypoints.js";
import { setupPanel } from "./panel.js";
import { BASEMAPS, setupThemeSwitch, theme } from "./theme.js";
import { addRouteLayers } from "./route-layers.js";
import { setupGpxDownload } from "./gpx-download.js";
import { setupRouting } from "./routing.js";

const protocol = new pmtiles.Protocol();
maplibregl.addProtocol("pmtiles", protocol.tile);
protocol.add(new pmtiles.PMTiles(DEPARE_PATH));
protocol.add(new pmtiles.PMTiles(BOYLAT_PATH));
protocol.add(new pmtiles.PMTiles(OVERHEAD_PATH));
protocol.add(new pmtiles.PMTiles(RESARE_PATH));
protocol.add(new pmtiles.PMTiles(CHANNELS_PATH));

const map = new maplibregl.Map({
  container: "map",
  style: BASEMAPS[theme()],
  center: START_CENTER,
  zoom: START_ZOOM,
  // Mirror the view into the URL (#zoom/lat/lng) so any view is a permalink;
  // a hash on load takes precedence over the start view above.
  hash: true,
});

// Small screens start with the advanced options closed.
if (window.matchMedia("(max-width: 720px)").matches) {
  document.getElementById("advanced").open = false;
}
setupPanel();
setupThemeSwitch(map);

map.addControl(new maplibregl.NavigationControl(), "top-right");

map.on("load", () => {
  addBaseLayers(map);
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
});

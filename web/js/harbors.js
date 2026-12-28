import { HARBORS_PATH, MARINA_ICON_PATH } from "./config.js";
import { setupSuggestions } from "./suggest.js";
import { addThemedLayer } from "./theme.js";

const HARBOR_LAYERS = "harbor-points,harbor-labels";
const MARINA_ICON = "marina-marker";

// MapLibre exposes GeoJSON's top-level `id` only in some query paths, but the
// generated data also carries a stable ID in properties. Read it in one place
// so a clicked feature's identity is found the same way everywhere.
const idOf = (feature) => feature.properties?.id ?? feature.id;

// Loads the generated Overture list once. The route module owns the actual
// start/destination/waypoint markers and field values; this module only
// presents the same choices in the route field dropdown and on the map.
export function setupHarbors(map, onChoose) {
  let popup = null;
  let byLabel = new Map();
  let allFeatures = [];

  function labelOf(feature) {
    const { name, category, locality } = feature.properties;
    return [name, locality, category].filter(Boolean).join(" · ");
  }

  function choose(kind, feature) {
    onChoose(kind, feature, labelOf(feature));
    popup?.remove();
    popup = null;
  }

  // Every marina, in list order, for the route field dropdown.
  let suggestionItems = [];
  const suggestions = setupSuggestions(() => suggestionItems);

  // Resolves text typed into a harbor-or-coordinate field against the loaded
  // list: an exact match (case-insensitive) of a harbor's displayed label,
  // i.e. what the dropdown suggests as the user types.
  function findByLabel(text) {
    return byLabel.get(text.trim().toLowerCase());
  }

  async function addLayers(data) {
    map.addSource("harbors", { type: "geojson", data });
    const visible = document.querySelector(`[data-layer="${HARBOR_LAYERS}"]`)?.checked
      ? "visible" : "none";

    if (!map.hasImage(MARINA_ICON)) {
      // MapLibre's loadImage accepts raster formats only. Decode our shipped
      // SVG in the browser first, then add the resulting HTMLImageElement.
      const response = await fetch(MARINA_ICON_PATH);
      if (!response.ok) throw new Error(`failed to load marina icon (${response.status})`);
      const svg = await response.text();
      const image = new Image();
      await new Promise((resolve, reject) => {
        image.onload = resolve;
        image.onerror = () => reject(new Error("failed to decode marina icon"));
        image.src = `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
      });
      map.addImage(MARINA_ICON, image);
      // Swapping the basemap style (theme switch) drops added images.
      map.on("styleimagemissing", (event) => {
        if (event.id === MARINA_ICON && !map.hasImage(MARINA_ICON)) map.addImage(MARINA_ICON, image);
      });
    }

    addThemedLayer(map, {
      id: "harbor-points",
      type: "symbol",
      source: "harbors",
      layout: {
        visibility: visible,
        "icon-image": MARINA_ICON,
        "icon-size": ["interpolate", ["linear"], ["zoom"], 7, 0.31, 12, 0.42, 16, 0.53],
        // Every harbor stays visible and clickable, even where the nearby
        // text labels or a dense marina cluster would otherwise cull it.
        "icon-allow-overlap": true,
        "icon-ignore-placement": true,
      },
      paint: {
        "icon-opacity": 0.98,
      },
    });

    addThemedLayer(map, {
      id: "harbor-labels",
      type: "symbol",
      source: "harbors",
      minzoom: 11,
      layout: {
        visibility: visible,
        "text-field": ["get", "name"],
        "text-font": ["Open Sans Regular"],
        "text-size": 11,
        "text-offset": [0, 1],
        "text-anchor": "top",
        "text-optional": true,
      },
      paint: {
        "text-color": { light: "#1b1b1a", dark: "#e7eff1" },
        "text-halo-color": { light: "#ffffff", dark: "#0b0f12" },
        "text-halo-width": 1.25,
      },
    });

    map.on("mouseenter", "harbor-points", () => { map.getCanvas().style.cursor = "pointer"; });
    map.on("mouseleave", "harbor-points", () => { map.getCanvas().style.cursor = ""; });
    map.on("click", "harbor-points", (event) => {
      const feature = event.features?.[0];
      if (!feature) return;
      showPopup(feature, event.lngLat);
    });
  }

  function showPopup(feature, lngLat) {
    const card = document.createElement("div");
    card.className = "harbor-popup";

    const name = document.createElement("div");
    name.className = "name";
    name.textContent = feature.properties.name;
    card.append(name);

    const details = [feature.properties.locality, feature.properties.category]
      .filter(Boolean)
      .join(" · ");
    if (details) {
      const meta = document.createElement("div");
      meta.className = "meta";
      meta.textContent = details;
      card.append(meta);
    }

    const actions = document.createElement("div");
    actions.className = "actions";
    for (const [kind, label] of [["start", "Set start"], ["destination", "Set destination"]]) {
      const button = document.createElement("button");
      button.type = "button";
      button.textContent = label;
      button.addEventListener("click", () => choose(kind, feature));
      actions.append(button);
    }
    card.append(actions);

    popup?.remove();
    popup = new maplibregl.Popup({ closeButton: true, closeOnClick: true })
      .setLngLat(lngLat)
      .setDOMContent(card)
      .addTo(map);
    popup.getElement().classList.add("harbor-map-popup");
  }

  async function load() {
    try {
      const response = await fetch(HARBORS_PATH);
      if (!response.ok) throw new Error(`failed to load harbor list (${response.status})`);
      const data = await response.json();
      const features = data?.features?.filter((feature) => (
        idOf(feature) && feature?.properties?.name
        && feature?.geometry?.type === "Point"
        && Array.isArray(feature.geometry.coordinates)
      ));
      if (!features?.length) throw new Error("harbor list is empty");

      allFeatures = features;
      byLabel = new Map(features.map((feature) => [labelOf(feature).toLowerCase(), feature]));
      suggestionItems = features.map((feature) => ({
        label: labelOf(feature),
        name: feature.properties.name,
        meta: [feature.properties.locality, feature.properties.category].filter(Boolean).join(" · "),
      }));
      suggestions.refresh();

      await addLayers({ ...data, features });
    } catch (error) {
      console.warn("Harbor list unavailable:", error);
    }
  }

  void load();

  return { findByLabel };
}

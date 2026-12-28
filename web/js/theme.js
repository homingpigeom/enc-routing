// Light and dark map themes. A paint value written as { light, dark } is
// resolved for the current theme when the layer is added, and remembered so a
// theme switch can repaint it. Everything else in a layer is theme-neutral.
const KEY = "enc-routing:theme";

export const BASEMAPS = {
  light: "https://basemaps.cartocdn.com/gl/positron-gl-style/style.json",
  dark: "https://basemaps.cartocdn.com/gl/dark-matter-gl-style/style.json",
};

// Sources this app adds. Layers on them are carried over when the basemap
// style is swapped; everything else belongs to the basemap.
const OWN_SOURCES = new Set(["depare", "boylat", "channels", "overhead", "resare", "route", "waypoints", "centerline", "harbors"]);

const themed = new Map(); // layer id -> { paint property -> { light, dark } }

function readStored() {
  try { return localStorage.getItem(KEY); } catch { return null; }
}

let current = readStored() === "dark" ? "dark" : "light";

export function theme() {
  return current;
}

const isThemed = (v) => v !== null && typeof v === "object" && !Array.isArray(v)
  && "light" in v && "dark" in v;

// map.addLayer, but paint values may be { light, dark }.
export function addThemedLayer(map, def) {
  const paint = {};
  for (const [prop, value] of Object.entries(def.paint ?? {})) {
    if (isThemed(value)) {
      if (!themed.has(def.id)) themed.set(def.id, {});
      themed.get(def.id)[prop] = value;
      paint[prop] = value[current];
    } else {
      paint[prop] = value;
    }
  }
  map.addLayer({ ...def, paint });
}

export function setTheme(map, next) {
  if (next === current) return;
  current = next;
  document.documentElement.dataset.theme = next;
  try { localStorage.setItem(KEY, next); } catch { /* private mode */ }

  // Swap the basemap but keep our sources and layers as they are now (data,
  // visibility, dimming), with their themed paint switched over.
  map.setStyle(BASEMAPS[next], {
    diff: false,
    transformStyle: (previous, style) => {
      const sources = { ...style.sources };
      for (const [id, source] of Object.entries(previous.sources)) {
        if (OWN_SOURCES.has(id)) sources[id] = source;
      }
      const own = previous.layers
        .filter((layer) => OWN_SOURCES.has(layer.source))
        .map((layer) => {
          const props = themed.get(layer.id);
          if (!props) return layer;
          const paint = { ...layer.paint };
          for (const [prop, value] of Object.entries(props)) paint[prop] = value[next];
          return { ...layer, paint };
        });
      return { ...style, sources, layers: [...style.layers, ...own] };
    },
  });
}

export function setupThemeSwitch(map) {
  const button = document.getElementById("theme-toggle");
  const label = () => {
    const other = current === "light" ? "dark" : "light";
    button.title = `Switch to ${other} map`;
    button.setAttribute("aria-label", button.title);
  };
  label();
  button.addEventListener("click", () => {
    setTheme(map, current === "light" ? "dark" : "light");
    label();
  });
}

import { RESARE_PATH } from "./config.js";
import { addThemedLayer } from "./theme.js";

const STRIPES = "resare-stripes";
const STRIPE_SIZE = 12;
const RED = [229, 72, 77];

// A square of diagonal red stripes on a clear background. It tiles without seams.
function stripeImage() {
  const size = STRIPE_SIZE;
  const data = new Uint8ClampedArray(size * size * 4);
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      if ((x + y) % size < 3) {
        const i = (y * size + x) * 4;
        data[i] = RED[0];
        data[i + 1] = RED[1];
        data[i + 2] = RED[2];
        data[i + 3] = 200;
      }
    }
  }
  return { width: size, height: size, data };
}

export function addResareLayers(map) {
  const image = stripeImage();
  if (!map.hasImage(STRIPES)) map.addImage(STRIPES, image);
  // A theme switch replaces the style, which drops the image.
  map.on("styleimagemissing", (event) => {
    if (event.id === STRIPES && !map.hasImage(STRIPES)) map.addImage(STRIPES, image);
  });

  map.addSource("resare", {
    type: "vector",
    url: `pmtiles://${RESARE_PATH}`,
  });

  map.addLayer({
    id: "resare-fill",
    type: "fill",
    source: "resare",
    "source-layer": "resare",
    paint: {
      "fill-pattern": STRIPES,
      "fill-opacity": 0.8,
    },
  });

  addThemedLayer(map, {
    id: "resare-outline",
    type: "line",
    source: "resare",
    "source-layer": "resare",
    paint: {
      "line-color": { light: "#c4282d", dark: "#ff6a5c" },
      "line-width": ["interpolate", ["linear"], ["zoom"], 8, 0.75, 14, 1.5],
      "line-dasharray": [3, 2],
    },
  });
}

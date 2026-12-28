export const DEPARE_PATH = "/data/depare.pmtiles";
export const BOYLAT_PATH = "/data/boylat.pmtiles";
export const OVERHEAD_PATH = "/data/overhead.pmtiles";
export const RESARE_PATH = "/data/resare.pmtiles";
export const CHANNELS_PATH = "/data/channels.pmtiles";
export const HARBORS_PATH = "/harbors.json";
export const MARINA_ICON_PATH = "/marina-marker.svg";

export const START_CENTER = [-77.51, 37.901];
export const START_ZOOM = 6.55;

export const CENTERLINE_MIN_ZOOM = 9;
export const OVERHEAD_MIN_ZOOM = 10;
export const CENTERLINE_LABEL_MIN_ZOOM = 12;

// Hue from the component label, so a channel keeps its colour across refetches.
// Darker on the light map, lighter on the dark one.
const byComponent = (lightness) => [
  "to-color",
  ["concat",
    "hsl(", ["to-string", ["%", ["*", ["get", "component"], 137], 360]], `,70%,${lightness}%)`],
];
export const BY_COMPONENT = { light: byComponent(45), dark: byComponent(62) };

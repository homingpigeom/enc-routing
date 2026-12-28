import { empty } from "./util.js";
import { setSearchLayerAvailability } from "./layers.js";
import { setupHarbors } from "./harbors.js";
import { showToast, hideToast } from "./toast.js";
import { clearGpx, setGpx } from "./gpx-download.js";
import { setWaypoints } from "./waypoints.js";

export function setupRouting(map) {
  const markers = { start: null, destination: null };
  const colors = { start: "#1fae4a", destination: "#e4232f", waypoint: "#f5a623" };
  const panel = document.getElementById("route");
  const menu = document.getElementById("menu");
  const waypointList = document.getElementById("route-waypoint-list");
  const waypointAddBtn = document.getElementById("route-waypoint-add");
  const distanceEl = document.getElementById("route-distance");
  // Each waypoint owns a row (label + combined marina-or-coordinate input +
  // remove button) and, once it has a valid value, a draggable marker. A row
  // can exist with no marker yet, mirroring how start and destination wait
  // for a valid typed coordinate.
  let waypoints = [];
  const coordinateFields = {
    start: document.getElementById("route-start"),
    destination: document.getElementById("route-destination"),
  };
  const num = (id) => {
    const el = document.getElementById(id);
    const raw = parseFloat(String(el.value).replace(",", "."));
    const v = Number.isFinite(raw)
      ? Math.min(Number(el.dataset.max), Math.max(Number(el.dataset.min), raw))
      : Number(el.defaultValue);
    el.value = String(v);
    return v;
  };
  const on = (id) => document.getElementById(id).checked;
  // Like num, but an empty or non-numeric field gives null.
  const optionalNum = (id) => {
    const el = document.getElementById(id);
    if (!Number.isFinite(parseFloat(String(el.value).replace(",", ".")))) {
      el.value = "";
      return null;
    }
    return num(id);
  };
  // Marina names for the GPX file. A coordinate gives no name.
  const stopName = (kind) => {
    const text = coordinateFields[kind].value.trim();
    if (!text || parseCoordinate(text)) return null;
    return text.split(" \u00b7 ")[0];
  };
  const stopNames = () => {
    const start = stopName("start");
    const end = stopName("destination");
    const names = {};
    if (start) names.start_name = start;
    if (end) names.end_name = end;
    if (start && end) names.name = `${start} to ${end}`;
    return names;
  };
    let pending = null;
  let debounce = null;

  function setBusy(busy) {
    panel.classList.toggle("busy", busy);
    for (const m of Object.values(markers)) {
      if (m) m.setDraggable(!busy);
    }
    for (const waypoint of waypoints) {
      if (waypoint.marker) waypoint.marker.setDraggable(!busy);
    }
  }

  function at(marker) {
    const { lng, lat } = marker.getLngLat();
    return [lng, lat];
  }

  function formatCoordinate([lon, lat]) {
    return `${lon.toFixed(6)},${lat.toFixed(6)}`;
  }

  function parseCoordinate(text) {
    const match = String(text).trim().match(
      /^(-?(?:\d+(?:\.\d*)?|\.\d+))\s*,\s*(-?(?:\d+(?:\.\d*)?|\.\d+))$/,
    );
    if (!match) return null;

    const point = [Number(match[1]), Number(match[2])];
    if (!Number.isFinite(point[0]) || !Number.isFinite(point[1])
      || point[0] < -180 || point[0] > 180 || point[1] < -90 || point[1] > 90) {
      return null;
    }
    return point;
  }

  function place(kind, lngLat, text = formatCoordinate(lngLat)) {
    if (markers[kind]) markers[kind].remove();
    const marker = new maplibregl.Marker({ draggable: true, color: colors[kind] })
      .setLngLat(lngLat)
      .addTo(map);
    marker.on("dragend", () => {
      coordinateFields[kind].value = formatCoordinate(at(marker));
      requestRoute();
    });
    marker.setDraggable(!panel.classList.contains("busy"));
    markers[kind] = marker;
    coordinateFields[kind].value = text;
    requestRoute();
  }

  function renumberWaypoints() {
    waypoints.forEach((waypoint, index) => {
      waypoint.label.textContent = `Waypoint ${index + 1}`;
    });
  }

  function removeWaypoint(waypoint) {
    if (waypoint.marker) waypoint.marker.remove();
    waypoint.row.remove();
    waypoints = waypoints.filter((entry) => entry !== waypoint);
    renumberWaypoints();
    requestRoute();
  }

  function placeWaypoint(waypoint, lngLat, text = formatCoordinate(lngLat)) {
    if (waypoint.marker) waypoint.marker.remove();
    const marker = new maplibregl.Marker({ draggable: true, color: colors.waypoint })
      .setLngLat(lngLat)
      .addTo(map);
    marker.on("dragend", () => {
      waypoint.input.value = formatCoordinate(at(marker));
      requestRoute();
    });
    marker.setDraggable(!panel.classList.contains("busy"));
    waypoint.marker = marker;
    waypoint.input.value = text;
  }

  // Accepts either a longitude,latitude pair or the exact label of a harbor
  // offered by the marina dropdown (case-insensitive), in one field.
  function useWaypointCoordinate(waypoint) {
    const text = waypoint.input.value.trim();
    const point = parseCoordinate(text);
    if (point) {
      const canonical = formatCoordinate(point);
      if (waypoint.marker && formatCoordinate(at(waypoint.marker)) === canonical) {
        waypoint.input.value = canonical;
        return;
      }
      placeWaypoint(waypoint, point);
      requestRoute();
      return;
    }
    const harbor = harbors.findByLabel(text);
    if (harbor) {
      placeWaypoint(waypoint, harbor.geometry.coordinates, text);
      requestRoute();
      return;
    }
    showToast("A waypoint must be a marina name or longitude,latitude.", "error");
  }

  function addWaypoint(point = null) {
    const row = document.createElement("label");
    row.className = "coordinate-field";
    const label = document.createElement("span");
    row.append(label);
    const wrap = document.createElement("span");
    wrap.className = "waypoint-row";
    const input = document.createElement("input");
    input.className = "coordinate";
    input.type = "text";
    input.autocomplete = "off";
    input.spellcheck = false;
    input.dataset.harborField = "";
    input.placeholder = "marina name or -76.46,39.21";
    const removeBtn = document.createElement("button");
    removeBtn.type = "button";
    removeBtn.className = "waypoint-remove";
    removeBtn.title = "Remove this waypoint";
    removeBtn.textContent = "×";
    wrap.append(input, removeBtn);
    row.append(wrap);
    waypointList.append(row);

    const waypoint = { row, label, input, marker: null };
    waypoints.push(waypoint);
    renumberWaypoints();

    input.addEventListener("change", () => useWaypointCoordinate(waypoint));
    input.addEventListener("keydown", (event) => {
      if (event.key === "Enter") {
        event.preventDefault();
        useWaypointCoordinate(waypoint);
        input.blur();
      }
    });
    removeBtn.addEventListener("click", () => removeWaypoint(waypoint));

    if (point) {
      placeWaypoint(waypoint, point);
      requestRoute();
    } else {
      // Added with no point (the panel button, not a map click): focus it
      // immediately so typing works without an extra click.
      input.focus();
    }
    return waypoint;
  }

  function requestRoute(immediate = false) {
    if (!markers.start || !markers.destination) {
      showToast("Set both start and destination.");
      return;
    }
    clearTimeout(debounce);
    if (immediate) {
      sendRoute();
    } else {
      debounce = setTimeout(sendRoute, 150);
    }
  }

  async function sendRoute() {
    if (pending) pending.abort();
    pending = new AbortController();

    setSearchLayerAvailability();
    showToast("Planning\u2026", "busy");
    setBusy(true);

    try {
      const res = await fetch("/route", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({
          start: at(markers.start),
          waypoints: waypoints.filter((w) => w.marker).map((w) => at(w.marker)),
          destination: at(markers.destination),
          draft: num("draft"),
          air_draft: optionalNum("air-draft"),
          corridor: num("p-corridor"),
          channels: on("p-channels"),
          channel_classes: on("p-channel-classes"),
          centerline_nodes: on("p-centerline-nodes"),
          grid_cell_m: num("p-grid"),
          smooth: on("p-smooth"),
          tighten: on("p-tighten"),
          corner_radius_m: num("p-corner"),
          debug: on("p-debug"),
          ...stopNames(),
          // Per-segment, so the route can be drawn by where its geometry came
          // from. The waypoint count below already sums across features.
          segments: true,
        }),
        signal: pending.signal,
      });

      if (!res.ok) {
        const body = await res.json().catch(() => ({}));
        map.getSource("route").setData(empty());
        setSearchLayerAvailability();
        distanceEl.textContent = "";
        clearGpx();
        setWaypoints(map, null);
        showToast(body.error || `Failed (${res.status})`, "error");
        return;
      }

      const geojson = await res.json();
      map.getSource("route").setData(geojson);
      setSearchLayerAvailability(geojson);
      const route = geojson.features.filter((f) => !("debug" in (f.properties ?? {})));
      // Distinct, not summed: neighbouring segments share their join, so
      // adding the lengths counts every join twice.
      const seen = new Set();
      for (const f of route) {
        for (const c of f.geometry?.coordinates ?? []) seen.add(`${c[0]},${c[1]}`);
      }
      const pts = seen.size;
      const km = (geojson.length_m ?? 0) / 1000;
      const nm = km / 1.852;
      const parts = [`${km.toFixed(1)} km (${nm.toFixed(1)} nm)`, `${pts} points`];
      const memory = geojson.features.find((f) => f.properties?.debug === "memory");
      if (memory) {
        parts.push(`${(memory.properties.peak_bytes / 1e6).toFixed(1)} MB peak`);
      }
      distanceEl.textContent = `${km.toFixed(1)} km`;
      setGpx(geojson.gpx, stopNames().name);
      setWaypoints(map, geojson.waypoints, stopNames());
      showToast(parts.join(", "), "success");
    } catch (err) {
      if (err.name !== "AbortError") {
        map.getSource("route").setData(empty());
        setSearchLayerAvailability();
        distanceEl.textContent = "";
        clearGpx();
        setWaypoints(map, null);
        showToast(err.message, "error");
      }
    } finally {
      pending = null;
      setBusy(false);
    }
  }

  // Same contract as `useWaypointCoordinate`, for the start and destination
  // fields.
  function useCoordinate(kind) {
    const field = coordinateFields[kind];
    const text = field.value.trim();
    const point = parseCoordinate(text);
    if (point) {
      const canonical = formatCoordinate(point);
      if (markers[kind] && formatCoordinate(at(markers[kind])) === canonical) {
        field.value = canonical;
        return;
      }
      place(kind, point);
      return;
    }
    const harbor = harbors.findByLabel(text);
    if (harbor) {
      place(kind, harbor.geometry.coordinates, text);
      return;
    }
    showToast(
      `${kind === "start" ? "Start" : "Destination"} must be a marina name or longitude,latitude.`,
      "error",
    );
  }

  for (const [kind, field] of Object.entries(coordinateFields)) {
    field.addEventListener("change", () => useCoordinate(kind));
    field.addEventListener("keydown", (event) => {
      if (event.key === "Enter") {
        event.preventDefault();
        useCoordinate(kind);
        field.blur();
      }
    });
  }

  const harbors = setupHarbors(map, (kind, feature, text) => {
    place(kind, feature.geometry.coordinates, text);
  });

  const openMenu = (e) => {
    menu.dataset.lng = e.lngLat.lng;
    menu.dataset.lat = e.lngLat.lat;
    menu.style.display = "block";
    // Keep the menu on screen when the click lands near an edge.
    menu.style.left = `${Math.max(0, Math.min(e.point.x, window.innerWidth - menu.offsetWidth))}px`;
    menu.style.top = `${Math.max(0, Math.min(e.point.y, window.innerHeight - menu.offsetHeight))}px`;
  };
  map.on("contextmenu", openMenu);

  const hide = () => { menu.style.display = "none"; };
  // Touch has no right-click and a long-press is hard to discover, so a tap on
  // empty map opens the menu there. A tap on a marina opens its popup instead.
  const tapOpensMenu = window.matchMedia("(pointer: coarse), (max-width: 720px)");
  map.on("movestart", hide);
  map.on("click", (e) => {
    const onMarina = map.queryRenderedFeatures(e.point, { layers: ["harbor-points"] }).length > 0;
    if (tapOpensMenu.matches && !onMarina) openMenu(e);
    else hide();
  });
  // Map clicks are handled above; this closes the menu for clicks on other UI.
  document.addEventListener("click", (e) => {
    if (!menu.contains(e.target) && !map.getCanvas().contains(e.target)) hide();
  });

  for (const btn of menu.querySelectorAll("button")) {
    btn.addEventListener("click", async () => {
      const point = [Number(menu.dataset.lng), Number(menu.dataset.lat)];
      if ("copy" in btn.dataset) {
        await copy(point);
      } else if ("waypoint" in btn.dataset) {
        addWaypoint(point);
      } else {
        place(btn.dataset.set, point);
      }
      hide();
    });
  }

  waypointAddBtn.addEventListener("click", () => addWaypoint());

  async function copy(point) {
    const text = formatCoordinate(point);
    try {
      await navigator.clipboard.writeText(text);
      showToast(`Copied ${text}`, "success");
    } catch {
      showToast(text);
    }
  }

  for (const el of document.querySelectorAll("#route input")) {
    if (!el.classList.contains("coordinate")) {
      el.addEventListener("change", requestRoute);
    }
  }

  document.getElementById("route-clear").addEventListener("click", () => {
    for (const kind of ["start", "destination"]) {
      if (markers[kind]) markers[kind].remove();
      markers[kind] = null;
      coordinateFields[kind].value = "";
    }
    for (const waypoint of waypoints.splice(0)) {
      if (waypoint.marker) waypoint.marker.remove();
      waypoint.row.remove();
    }
    map.getSource("route").setData(empty());
    setSearchLayerAvailability();
    distanceEl.textContent = "";
    clearGpx();
    setWaypoints(map, null);
    hideToast();
  });

  document.getElementById("route-fetch").addEventListener("click", () => {
    requestRoute(true);
  });

  showToast("Set both start and destination.");
}

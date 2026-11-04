//! Optional GeoJSON diagnostics for QGIS.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use crate::{
    LonLat,
    enc::{BBox, ObstacleIndex, collision::is_collision},
    geojson::coords,
    geometry::{haversine_m, interpolate},
};

static ENABLED: AtomicBool = AtomicBool::new(false);

thread_local! {
    static CAPTURE: std::cell::RefCell<Option<Vec<String>>> =
        const { std::cell::RefCell::new(None) };
}

pub fn start_capture() {
    CAPTURE.with(|capture| *capture.borrow_mut() = Some(Vec::new()));
}

pub fn take_capture() -> Vec<String> {
    CAPTURE
        .with(|capture| capture.borrow_mut().take())
        .unwrap_or_default()
}

pub(crate) fn capturing() -> bool {
    CAPTURE.with(|capture| capture.borrow().is_some())
}

/// Merges features captured on a different thread (e.g. one leg of a
/// `plan_waypoints` route, run on its own `std::thread::scope` thread with
/// its own `start_capture`/`take_capture` cycle, since `CAPTURE` is
/// thread-local) into this thread's buffer, if this thread is capturing.
pub(crate) fn extend_capture(features: Vec<String>) {
    CAPTURE.with(|capture| {
        if let Some(buffer) = capture.borrow_mut().as_mut() {
            buffer.extend(features);
        }
    });
}

fn emit(name: &str, features: Vec<String>) {
    if features.is_empty() {
        return;
    }
    if capturing() {
        CAPTURE.with(|capture| {
            if let Some(buffer) = capture.borrow_mut().as_mut() {
                buffer.extend(features.iter().cloned());
            }
        });
    }
    if enabled() {
        write(name, next(name), features.join(","));
    }
}

const DIR: &str = "out/debug";

fn counters() -> &'static Mutex<HashMap<String, usize>> {
    static COUNTERS: OnceLock<Mutex<HashMap<String, usize>>> = OnceLock::new();
    COUNTERS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn set_enabled(enable: bool) {
    ENABLED.store(enable, Ordering::Relaxed);
    if enable {
        let _ = std::fs::create_dir_all(DIR);
        log::info!("Debug dumps enabled -> {DIR}/");
    }
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub fn active() -> bool {
    enabled() || capturing()
}

fn next(name: &str) -> usize {
    let mut counters = counters().lock().expect("debug counters poisoned");
    let counter = counters.entry(name.to_string()).or_insert(0);
    let current = *counter;
    *counter += 1;
    current
}

fn write(name: &str, seq: usize, body: String) {
    let path = format!("{DIR}/{name}_{seq:02}.geojson");
    let json = format!(r#"{{"type":"FeatureCollection","features":[{body}]}}"#);
    if std::fs::write(&path, json).is_ok() {
        log::debug!("  debug: {path}");
    }
}

pub fn staged_line(name: &str, stage: &str, points: &[LonLat]) {
    if !active() || points.len() < 2 {
        return;
    }
    crate::alloc::without_tracking(|| {
        emit(
            name,
            vec![format!(
                r#"{{"type":"Feature","geometry":{{"type":"LineString","coordinates":[{}]}},"properties":{{"debug":"{}","stage":"{}","points":{}}}}}"#,
                coords(points),
                name,
                stage,
                points.len(),
            )],
        );
    });
}

pub fn staged_segments(name: &str, label: &str, stage: &str, segments: &[[LonLat; 2]]) {
    if !active() || segments.is_empty() {
        return;
    }
    crate::alloc::without_tracking(|| {
        let parts: Vec<String> = segments
            .iter()
            .map(|[from, to]| format!("[[{}, {}],[{}, {}]]", from[0], from[1], to[0], to[1]))
            .collect();
        emit(
            name,
            vec![format!(
                r#"{{"type":"Feature","geometry":{{"type":"MultiLineString","coordinates":[{}]}},"properties":{{"debug":"{}","stage":"{}","group":"{}","edges":{}}}}}"#,
                parts.join(","),
                name,
                stage,
                label,
                segments.len(),
            )],
        );
    });
}

pub fn staged_point_groups(name: &str, stage: &str, groups: &[(&str, &[LonLat])]) {
    if !active() {
        return;
    }
    crate::alloc::without_tracking(|| {
        let features: Vec<String> = groups
            .iter()
            .filter(|(_, points)| !points.is_empty())
            .map(|(label, points)| {
                format!(
                    r#"{{"type":"Feature","geometry":{{"type":"MultiPoint","coordinates":[{}]}},"properties":{{"debug":"{}","stage":"{}","group":"{}","points":{}}}}}"#,
                    coords(points),
                    name,
                    stage,
                    label,
                    points.len(),
                )
            })
            .collect();
        emit(name, features);
    });
}

pub fn bbox(name: &str, bbox: &BBox) {
    if !active() {
        return;
    }
    crate::alloc::without_tracking(|| {
        let ring = [
            [bbox.min_x, bbox.min_y],
            [bbox.max_x, bbox.min_y],
            [bbox.max_x, bbox.max_y],
            [bbox.min_x, bbox.max_y],
            [bbox.min_x, bbox.min_y],
        ];
        let (width_km, height_km) = bbox.extent_km();
        emit(
            name,
            vec![format!(
                r#"{{"type":"Feature","geometry":{{"type":"Polygon","coordinates":[[{}]]}},"properties":{{"debug":"{}","width_km":{:.1},"height_km":{:.1}}}}}"#,
                coords(&ring),
                name,
                width_km,
                height_km,
            )],
        );
    });
}

pub fn memory(peak_bytes: usize) {
    if !active() {
        return;
    }
    emit(
        "memory",
        vec![format!(
            r#"{{"type":"Feature","geometry":null,"properties":{{"debug":"memory","peak_bytes":{peak_bytes}}}}}"#
        )],
    );
}

pub fn probe_line(from: LonLat, to: LonLat, obstacles: &ObstacleIndex) {
    const STEPS: usize = 1000;

    log::info!("Probing the direct line for blockages:");
    let mut span_start: Option<LonLat> = None;
    let mut spans = 0usize;

    for step in 0..=STEPS {
        let point = interpolate(from, to, step as f64 / STEPS as f64);
        match (is_collision(point, obstacles), span_start) {
            (true, None) => span_start = Some(point),
            (false, Some(start)) => {
                spans += 1;
                log::info!(
                    "  blocked {:.5},{:.5} -> {:.5},{:.5}  ({:.1} km)",
                    start[0],
                    start[1],
                    point[0],
                    point[1],
                    haversine_m(&start, &point) / 1000.0,
                );
                span_start = None;
            }
            _ => {}
        }
    }
    if let Some(start) = span_start {
        spans += 1;
        log::info!("  blocked {:.5},{:.5} -> destination", start[0], start[1]);
    }

    if spans == 0 {
        log::info!("  direct line is clear — the obstruction is off-axis");
    } else {
        log::info!("  {spans} blocked span(s)");
    }
}

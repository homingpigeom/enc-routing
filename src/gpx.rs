//! GPX 1.1 route output (`<rte>` with `<rtept>`).

use std::fmt::Write;

use crate::LonLat;

pub struct GpxRoute<'a> {
    pub name: &'a str,
    pub description: &'a str,
    /// Name of the first waypoint. Empty: WP001.
    pub start_name: &'a str,
    /// Name of the last waypoint. Empty: WPnnn.
    pub end_name: &'a str,
    pub waypoints: &'a [LonLat],
}

/// Escapes text for XML and drops control characters XML does not allow.
fn xml_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

pub const DEFAULT_START_NAME: &str = "START";
pub const DEFAULT_END_NAME: &str = "END";

/// The GPX file for `waypoints`. `name` `None`: "enc-routing LAT,LON to LAT,LON".
pub fn route_file(
    waypoints: &[LonLat],
    name: Option<&str>,
    start_name: &str,
    end_name: &str,
) -> String {
    let start = waypoints.first().copied().unwrap_or([0.0, 0.0]);
    let end = waypoints.last().copied().unwrap_or(start);
    let default_name = format!(
        "enc-routing {:.3},{:.3} to {:.3},{:.3}",
        start[1], start[0], end[1], end[0]
    );
    route_gpx(&GpxRoute {
        name: name.unwrap_or(&default_name),
        description: "",
        start_name,
        end_name,
        waypoints,
    })
}

/// The name of waypoint `index` of `count`: the start or end name, else WPnnn.
pub fn waypoint_name(index: usize, count: usize, start_name: &str, end_name: &str) -> String {
    if index == 0 && !start_name.is_empty() {
        start_name.to_string()
    } else if index + 1 == count && !end_name.is_empty() {
        end_name.to_string()
    } else {
        format!("WP{:03}", index + 1)
    }
}

pub fn route_gpx(route: &GpxRoute<'_>) -> String {
    let mut out = String::new();
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str(
        "<gpx version=\"1.1\" creator=\"enc-routing\" xmlns=\"http://www.topografix.com/GPX/1/1\">\n",
    );
    out.push_str("  <rte>\n");
    let _ = writeln!(out, "    <name>{}</name>", xml_escape(route.name));
    if !route.description.is_empty() {
        let _ = writeln!(out, "    <desc>{}</desc>", xml_escape(route.description));
    }
    let count = route.waypoints.len();
    for (index, point) in route.waypoints.iter().enumerate() {
        let name = xml_escape(&waypoint_name(
            index,
            count,
            route.start_name,
            route.end_name,
        ));
        let _ = writeln!(
            out,
            "    <rtept lat=\"{:.6}\" lon=\"{:.6}\"><name>{name}</name></rtept>",
            point[1], point[0]
        );
    }
    out.push_str("  </rte>\n</gpx>\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_a_route_with_named_ends() {
        let gpx = route_gpx(&GpxRoute {
            name: "Test",
            description: "",
            start_name: "Start",
            end_name: "End",
            waypoints: &[[-76.5, 39.1], [-76.4, 39.2], [-76.3, 39.3]],
        });
        assert!(
            gpx.contains(r#"<rtept lat="39.100000" lon="-76.500000"><name>Start</name></rtept>"#)
        );
        assert!(gpx.contains("<name>WP002</name>"));
        assert!(gpx.contains("<name>End</name>"));
        assert!(!gpx.contains("<desc>"));
    }

    #[test]
    fn the_default_name_gives_both_ends() {
        let gpx = route_file(&[[-76.5, 39.1], [-76.3, 39.3]], None, "A", "B");
        assert!(gpx.contains("<name>enc-routing 39.100,-76.500 to 39.300,-76.300</name>"));
    }

    #[test]
    fn escapes_names() {
        let gpx = route_gpx(&GpxRoute {
            name: "A & B <\"x\">",
            description: "line\u{1}one",
            start_name: "",
            end_name: "",
            waypoints: &[[0.0, 0.0], [1.0, 1.0]],
        });
        assert!(gpx.contains("<name>A &amp; B &lt;&quot;x&quot;&gt;</name>"));
        assert!(gpx.contains("<desc>lineone</desc>"));
        assert!(gpx.contains("<name>WP001</name>"));
        assert!(gpx.contains("<name>WP002</name>"));
    }
}

//! GeoJSON serialisation for planner output.

use crate::{
    LonLat,
    geometry::polyline_len,
    planner::{RouteSegment, SegmentSource},
};

/// GeoJSON coordinate array body, without the enclosing brackets.
pub(crate) fn coords(points: &[LonLat]) -> String {
    points
        .iter()
        .map(|point| format!("[{}, {}]", point[0], point[1]))
        .collect::<Vec<_>>()
        .join(",")
}

fn feature(points: &[LonLat], name: &str) -> String {
    format!(
        r#"{{"type":"Feature","geometry":{{"type":"LineString","coordinates":[{}]}},"properties":{{"segment":"{}","points":{},"length_m":{:.1}}}}}"#,
        coords(points),
        name,
        points.len(),
        polyline_len(points),
    )
}

fn segment_feature(segment: &RouteSegment) -> String {
    let name = segment.source.label();
    let label = segment.label();
    format!(
        r#"{{"type":"Feature","geometry":{{"type":"LineString","coordinates":[{}]}},"properties":{{"segment":"{}","label":"{}","channel":{},"channel_class":{},"centerline":{},"points":{},"length_m":{:.1}}}}}"#,
        coords(&segment.points),
        name,
        label,
        matches!(segment.source, SegmentSource::Channel(_)),
        segment.class.map_or("null".to_string(), |class| format!(
            r#""{}""#,
            class.as_str()
        )),
        segment.on_centerline,
        segment.points.len(),
        polyline_len(&segment.points),
    )
}

/// `members` are extra top-level members, already encoded, each as
/// `"name":value` (GeoJSON foreign members, RFC 7946 section 6.1).
fn collection(features: Vec<String>, length_m: f64, members: &[String]) -> String {
    let members: String = members.iter().map(|member| format!(",{member}")).collect();
    format!(
        r#"{{"type":"FeatureCollection","length_m":{:.1}{},"features":[{}]}}"#,
        length_m,
        members,
        features.join(",")
    )
}

pub fn line_string(points: &[LonLat]) -> String {
    line_string_with(points, &[], &[])
}

pub fn line_string_with(points: &[LonLat], extra: &[String], members: &[String]) -> String {
    let mut features = vec![feature(points, "path")];
    features.extend(extra.iter().cloned());
    collection(features, polyline_len(points), members)
}

pub fn segments(segments: &[RouteSegment]) -> String {
    segments_with(segments, &[], &[])
}

pub fn segments_with(segments: &[RouteSegment], extra: &[String], members: &[String]) -> String {
    let usable: Vec<&RouteSegment> = segments
        .iter()
        .filter(|segment| segment.points.len() >= 2)
        .collect();
    let total = usable
        .iter()
        .fold(0.0, |total, segment| total + polyline_len(&segment.points));
    let mut features: Vec<String> = usable
        .iter()
        .map(|segment| segment_feature(segment))
        .collect();
    features.extend(extra.iter().cloned());
    collection(features, total, members)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segment(source: SegmentSource, points: Vec<LonLat>) -> RouteSegment {
        RouteSegment {
            source,
            points,
            on_centerline: false,
            class: None,
        }
    }

    #[test]
    fn foreign_members_sit_at_the_top_level() {
        let s = line_string_with(
            &[[1.0, 2.0], [3.0, 4.0]],
            &[],
            &[r#""gpx":"x""#.to_string()],
        );
        assert!(s.starts_with(r#"{"type":"FeatureCollection","length_m":"#));
        assert!(s.contains(r#","gpx":"x","features":["#), "{s}");
    }

    #[test]
    fn line_string_is_one_feature() {
        let s = line_string(&[[1.0, 2.0], [3.0, 4.0]]);
        assert_eq!(s.matches(r#""type":"Feature""#).count(), 1);
        assert!(s.contains("[1, 2],[3, 4]"));
    }

    #[test]
    fn segments_report_whether_they_came_off_a_centerline() {
        let mut charted = segment(SegmentSource::Channel(1), vec![[0.0, 0.0], [1.0, 1.0]]);
        charted.on_centerline = true;
        let json = segments(&[
            charted,
            segment(SegmentSource::GridWater(1), vec![[1.0, 1.0], [2.0, 2.0]]),
        ]);
        assert_eq!(json.matches(r#""centerline":true"#).count(), 1, "{json}");
        assert_eq!(json.matches(r#""centerline":false"#).count(), 1, "{json}");
        // Being in a channel and being on a centerline are separate.
        assert_eq!(json.matches(r#""channel":true"#).count(), 1, "{json}");
        assert_eq!(json.matches(r#""channel":false"#).count(), 1, "{json}");
    }

    #[test]
    fn segments_carry_their_channel_class() {
        let mut ship = segment(SegmentSource::Channel(1), vec![[0.0, 0.0], [1.0, 1.0]]);
        ship.class = Some(crate::ChannelClass::Ship);
        let json = segments(&[
            ship,
            segment(SegmentSource::GridWater(1), vec![[1.0, 1.0], [2.0, 2.0]]),
        ]);
        assert!(json.contains(r#""channel_class":"ship""#), "{json}");
        assert!(json.contains(r#""channel_class":null"#), "{json}");
    }

    #[test]
    fn segments_drops_degenerate() {
        let s = segments(&[
            segment(SegmentSource::Channel(1), vec![[0.0, 0.0], [1.0, 1.0]]),
            segment(SegmentSource::GridWater(1), vec![[2.0, 2.0]]),
        ]);
        assert_eq!(s.matches(r#""type":"Feature""#).count(), 1);
        assert!(s.contains(r#""segment":"channel-1""#));
    }

    #[test]
    fn length_is_reported_in_metres() {
        let s = line_string(&[[0.0, 39.0], [0.0, 40.0]]);
        let m: f64 = s
            .split(r#""length_m":"#)
            .nth(1)
            .and_then(|t| t.split([',', '}']).next())
            .unwrap()
            .parse()
            .unwrap();
        assert!((m - 111_195.0).abs() < 500.0, "got {m}");
    }

    #[test]
    fn an_all_degenerate_collection_reports_positive_zero() {
        let s = segments(&[segment(SegmentSource::GridWater(1), vec![[2.0, 2.0]])]);
        assert!(s.contains(r#""length_m":0.0"#), "{s}");
        assert!(!s.contains("-0.0"), "{s}");
    }

    #[test]
    fn collection_total_matches_features() {
        let s = segments(&[
            segment(SegmentSource::Channel(1), vec![[0.0, 0.0], [0.0, 1.0]]),
            segment(SegmentSource::GridWater(1), vec![[0.0, 1.0], [0.0, 2.0]]),
        ]);
        let vals: Vec<f64> = s
            .split(r#""length_m":"#)
            .skip(1)
            .map(|t| t.split([',', '}']).next().unwrap().parse().unwrap())
            .collect();
        assert_eq!(vals.len(), 3);
        assert!((vals[0] - (vals[1] + vals[2])).abs() < 1.0, "{vals:?}");
    }
}

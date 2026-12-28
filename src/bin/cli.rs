//! Command-line route planner.

use std::time::Instant;

use anyhow::{Context, Result, bail};
use clap::Parser;

use enc_routing::{
    AnySource, BBox, ChannelConfig, ChannelRates, ChartSource, GridConfig, LoadOptions, LonLat,
    PlanningWorld, debug, geojson,
    gpx::{self, DEFAULT_END_NAME, DEFAULT_START_NAME},
    limits::{self, DEFAULT_CORRIDOR},
    source::NO_CHARTS,
};

/// Plan a maritime route over ENC chart data.
#[derive(Parser)]
#[command(name = "enc-routing", version)]
struct Args {
    /// Start position as LON,LAT.
    #[arg(long, allow_hyphen_values = true, value_parser = parse_point)]
    start: LonLat,

    /// Destination position as LON,LAT.
    #[arg(long, allow_hyphen_values = true, value_parser = parse_point)]
    destination: LonLat,

    /// Required waypoint as LON,LAT. Repeat for multiple, in order.
    #[arg(
        long = "waypoint",
        value_name = "WAYPOINT",
        allow_hyphen_values = true,
        value_parser = parse_point
    )]
    waypoints: Vec<LonLat>,

    /// PostGIS URL or GeoPackage path.
    #[arg(long, env = "DATABASE_URL")]
    source: String,

    /// Vessel draft in metres.
    #[arg(long, default_value_t = 1.5)]
    draft: f64,

    /// Height above the waterline in metres. Lower bridges and
    /// overhead cables are blocked. Omitted: they are ignored.
    #[arg(long)]
    air_draft: Option<f64>,

    /// Grid margin as a fraction of route length.
    #[arg(long, default_value_t = DEFAULT_CORRIDOR)]
    corridor: f64,

    /// Requested grid-cell spacing in metres.
    #[arg(long, default_value_t = 100.0)]
    grid_cell: f64,

    /// Route output path.
    #[arg(long, default_value = "out/path.geojson")]
    out: String,

    /// Also write the waypoints as a GPX route to this path.
    #[arg(long)]
    gpx: Option<String>,

    /// Route name for the GPX file.
    #[arg(long)]
    name: Option<String>,

    /// Name of the first waypoint.
    #[arg(long, default_value = DEFAULT_START_NAME)]
    start_name: String,

    /// Name of the last waypoint.
    #[arg(long, default_value = DEFAULT_END_NAME)]
    end_name: String,

    /// Waypoints: a straight leg may cost this fraction more than the
    /// stretch it replaces.
    #[arg(long, default_value_t = 0.05)]
    simplify: f64,

    /// Waypoints: preferred shortest leg, in metres.
    #[arg(long, default_value_t = 460.0)]
    min_leg_m: f64,

    /// Also write per-segment output next to --out.
    #[arg(long)]
    segments: bool,

    /// Dump intermediate geometry to out/debug/ for inspection.
    #[arg(long)]
    debug: bool,

    /// Treat charted channels as special: lower step cost and channel/open-water
    /// sections.
    #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
    channels: bool,

    /// Price channels by class (src/channel_class.rs). false: every channel
    /// at 0.20.
    #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
    channel_classes: bool,

    /// Round the corners of the route.
    #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
    smooth: bool,

    /// After shortcutting, re-sample the result and look for a shorter
    /// chain between the samples.
    #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
    tighten: bool,

    /// Cosmetic corner-smoothing radius in metres.
    #[arg(long, default_value_t = 500.0)]
    corner_radius: f64,

    /// Log timing at INFO instead of DEBUG.
    #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
    timing: bool,
}

fn parse_point(text: &str) -> Result<LonLat, String> {
    let (lon, lat) = text
        .split_once(',')
        .ok_or_else(|| format!("expected LON,LAT, got `{text}`"))?;
    Ok([
        lon.trim()
            .parse()
            .map_err(|_| format!("bad longitude `{lon}`"))?,
        lat.trim()
            .parse()
            .map_err(|_| format!("bad latitude `{lat}`"))?,
    ])
}

/// Rejects settings outside the ranges the server uses.
fn check_settings(args: &Args, stops: &[LonLat]) -> Result<(), String> {
    for (index, stop) in stops.iter().enumerate() {
        limits::check_point(&limits::stop_label(index, stops.len()), *stop)?;
    }
    limits::DRAFT.check("--draft", args.draft)?;
    if let Some(air_draft) = args.air_draft {
        limits::AIR_DRAFT.check("--air-draft", air_draft)?;
    }
    limits::CORRIDOR.check("--corridor", args.corridor)?;
    limits::GRID_CELL_M.check("--grid-cell", args.grid_cell)?;
    limits::CORNER_RADIUS_M.check("--corner-radius", args.corner_radius)?;
    limits::SIMPLIFY.check("--simplify", args.simplify)?;
    limits::MIN_LEG_M.check("--min-leg-m", args.min_leg_m)?;
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();

    enc_routing::log_context::init_logger();
    debug::set_enabled(args.debug);
    let run_started = Instant::now();

    let stops: Vec<LonLat> = std::iter::once(args.start)
        .chain(args.waypoints.iter().copied())
        .chain(std::iter::once(args.destination))
        .collect();
    check_settings(&args, &stops).map_err(anyhow::Error::msg)?;

    let bbox = BBox::corridor_through(&stops, args.corridor);
    let (width_km, height_km) = bbox.extent_km();
    log::info!("Search corridor: {width_km:.0} x {height_km:.0} km");

    let options = LoadOptions {
        draft_m: args.draft,
        air_draft_m: args.air_draft,
    };
    log::info!("{}", options.overhead_summary());
    let charts_started = Instant::now();
    let source = AnySource::open(&args.source).await?;
    if !source.has_charts(&bbox).await? {
        remove_outputs(&args);
        bail!(NO_CHARTS);
    }
    let charts = source.load(&bbox, &options).await?;
    let charts_elapsed = charts_started.elapsed();

    let channel_config = ChannelConfig {
        enabled: args.channels,
    };
    let grid_config = GridConfig {
        timing: args.timing,
        cell_size_m: args.grid_cell,
        smooth: args.smooth,
        corner_radius_m: args.corner_radius,
        tighten: args.tighten,
        channel_rates: ChannelRates::select(args.channel_classes),
        simplify: args.simplify,
        min_leg_m: args.min_leg_m,
        ..GridConfig::default()
    };
    let centerline_started = Instant::now();
    let centerline = if grid_config.centerline_nodes {
        source
            .centerline_in_bbox(&bbox.expanded(enc_routing::source::COVERAGE_MARGIN_DEG))
            .await?
            .map(enc_routing::CenterlineNetwork::new)
            .filter(|centerline| !centerline.is_empty())
    } else {
        None
    };
    let centerline_elapsed = centerline_started.elapsed();
    if let Some(centerline) = &centerline {
        log::info!(
            "Loaded prebuilt channel centerline: {} edges",
            centerline.edge_count()
        );
    }
    let world = PlanningWorld {
        bbox: &bbox,
        obstacles: &charts.obstacles,
        channels: Some(&charts.channels),
        centerline: centerline.as_ref(),
    };
    enc_routing::alloc::reset_peak();
    let result = match enc_routing::plan_waypoints(
        args.start,
        &args.waypoints,
        args.destination,
        args.corridor,
        &world,
        &grid_config,
        &channel_config,
    ) {
        Ok(result) => result,
        Err(error) => {
            remove_outputs(&args);
            // Check the direct line, for routes without waypoints.
            if args.waypoints.is_empty() {
                debug::probe_line(args.start, args.destination, &charts.obstacles);
            }
            bail!("no route found: {error}");
        }
    };

    let peak_bytes = enc_routing::alloc::peak_bytes();
    debug::memory(peak_bytes);
    log::info!("Route planned: {}", result.summary());
    if args.debug {
        log::info!(
            "Peak heap during planning: {:.1} MB",
            peak_bytes as f64 / 1e6
        );
    }

    let output_started = Instant::now();
    if let Some(dir) = std::path::Path::new(&args.out).parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&args.out, geojson::line_string(&result.path))
        .with_context(|| format!("writing {}", args.out))?;
    log::info!("Wrote {}", args.out);

    if let Some(gpx_path) = &args.gpx {
        if let Some(dir) = std::path::Path::new(gpx_path).parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(
            gpx_path,
            gpx::route_file(
                &result.waypoints,
                args.name.as_deref(),
                &args.start_name,
                &args.end_name,
            ),
        )
        .with_context(|| format!("writing {gpx_path}"))?;
        log::info!("Wrote {gpx_path} ({} waypoints)", result.waypoints.len());
    }

    if args.segments {
        let path = segments_path(&args.out);
        std::fs::write(&path, geojson::segments(&result.segments))?;
        log::info!("Wrote {path} ({} segments)", result.segments.len());
    }

    log::log!(
        if grid_config.timing {
            log::Level::Info
        } else {
            log::Level::Debug
        },
        "Timing summary (CLI): total {:.1?}: charts {:.1?}; centerline {:.1?}; planner {:.1?}; file output {:.1?}",
        run_started.elapsed(),
        charts_elapsed,
        centerline_elapsed,
        result.timing.total,
        output_started.elapsed(),
    );

    Ok(())
}

/// Removes the files this run would have written, so that a failed run does not
/// leave an old route behind.
fn remove_outputs(args: &Args) {
    let _ = std::fs::remove_file(&args.out);
    if let Some(gpx_path) = &args.gpx {
        let _ = std::fs::remove_file(gpx_path);
    }
    if args.segments {
        let _ = std::fs::remove_file(segments_path(&args.out));
    }
}

/// `dir/route.geojson` becomes `dir/route.segments.geojson`, and `dir/route`
/// becomes `dir/route.segments`.
fn segments_path(out: &str) -> String {
    let extension = std::path::Path::new(out)
        .extension()
        .and_then(|extension| extension.to_str());
    match extension {
        Some(extension) => {
            let stem = &out[..out.len() - extension.len() - 1];
            format!("{stem}.segments.{extension}")
        }
        None => format!("{out}.segments"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_segments_file_is_next_to_the_route() {
        for (out, expected) in [
            ("route.geojson", "route.segments.geojson"),
            ("out/a.b.geojson", "out/a.b.segments.geojson"),
            ("./dir/route", "./dir/route.segments"),
            ("../route", "../route.segments"),
            ("dir.v1/route", "dir.v1/route.segments"),
        ] {
            assert_eq!(segments_path(out), expected);
        }
    }
}

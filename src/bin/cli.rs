use std::time::Instant;

use anyhow::{Context, Result, bail};
use clap::Parser;

use enc_routing::{
    AnySource, BBox, ChannelConfig, ChartSource, GridConfig, LoadOptions, LonLat, PlanningWorld,
    debug, geojson,
};

/// Plan a maritime route over ENC chart data.
#[derive(Parser)]
#[command(name = "enc-routing", version)]
struct Args {
    /// Start position as LON,LAT
    #[arg(long, allow_hyphen_values = true, value_parser = parse_point)]
    start: LonLat,

    /// Destination position as LON,LAT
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

    /// Vessel draft in metres
    #[arg(long, default_value_t = 1.5)]
    draft: f64,

    /// Grid margin as a fraction of route length.
    #[arg(long, default_value_t = 0.25)]
    corridor: f64,

    /// Requested grid-cell spacing in metres.
    #[arg(long, default_value_t = 100.0)]
    grid_cell: f64,

    /// Route output path.
    #[arg(long, default_value = "out/path.geojson")]
    out: String,

    /// Also write per-segment output next to --out
    #[arg(long)]
    segments: bool,

    /// Dump intermediate geometry to debug/ for inspection
    #[arg(long)]
    debug: bool,

    /// Treat charted channels as special: lower step cost, channel/open-water
    /// sections, centerline map-matching, and centerlines in the search.
    #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
    channels: bool,

    /// Simplify and round matched channel centerlines.
    #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
    channel_cleanup: bool,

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

    /// Report stage timing at INFO. It stays available at DEBUG either way.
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
    let bbox = BBox::corridor_through(&stops, args.corridor);
    let (width_km, height_km) = bbox.extent_km();
    log::info!("Search corridor: {width_km:.0} x {height_km:.0} km");

    let options = LoadOptions {
        draft_m: args.draft,
    };
    let charts_started = Instant::now();
    let source = AnySource::open(&args.source).await?;
    let charts = source.load(&bbox, &options).await?;
    let charts_elapsed = charts_started.elapsed();

    let channel_config = ChannelConfig {
        enabled: args.channels,
        cleanup: args.channel_cleanup,
    };
    let grid_config = GridConfig {
        timing: args.timing,
        cell_size_m: args.grid_cell,
        smooth: args.smooth,
        corner_radius_m: args.corner_radius,
        tighten: args.tighten,
        ..GridConfig::default()
    };
    let centerline_started = Instant::now();
    let centerline = if channel_config.enabled {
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
            let _ = std::fs::remove_file(&args.out);
            // Only meaningful for a direct start -> destination line; a waypoint
            // route's failing leg isn't necessarily that line.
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
        "Timing summary (CLI): total {:.1?} — charts {:.1?}; centerline {:.1?}; planner {:.1?}; file output {:.1?}",
        run_started.elapsed(),
        charts_elapsed,
        centerline_elapsed,
        result.timing.total,
        output_started.elapsed(),
    );

    Ok(())
}

fn segments_path(out: &str) -> String {
    match out.rsplit_once('.') {
        Some((stem, ext)) => format!("{stem}.segments.{ext}"),
        None => format!("{out}.segments"),
    }
}

use std::time::{Duration, Instant};

use crate::{
    LonLat, debug,
    enc::{
        BBox, ChannelIndex, ObstacleIndex,
        collision::{edge_between_clear_points, is_collision, rect_touches_channel},
    },
    geometry::haversine_m,
};

/// Smallest cell the grid will lay out, whatever the request asks for.
pub const MIN_CELL_SIZE_M: f64 = 40.0;

/// Ceiling on cells in one grid, so a large request area cannot allocate
/// without bound. Raising it is cheap: a cell is 24 bytes, classification is
/// lazy, and routes that never approach the limit are unaffected. Set too
/// low, the grid is coarsened until narrow channels vanish, and the search
/// then spends longer failing over the whole area than succeeding on a finer
/// grid would have cost.
const MAX_CELLS: usize = 1_000_000;
const ATTACH_CELLS: isize = 4;
const NEIGHBOURS: [(isize, isize); 8] = [
    (-1, -1),
    (0, -1),
    (1, -1),
    (-1, 0),
    (1, 0),
    (-1, 1),
    (0, 1),
    (1, 1),
];

#[derive(Clone, Copy)]
pub(super) struct Cell {
    pub(super) point: LonLat,
    pub(super) blocked: bool,
    pub(super) channel: bool,
}

pub(super) struct Guide<'a> {
    path: &'a [LonLat],
    margin_m: f64,
    lon_m: f64,
    lat_m: f64,
}

impl<'a> Guide<'a> {
    pub(super) fn new(path: &'a [LonLat], bbox: &BBox, margin_m: f64) -> Self {
        let latitude = (bbox.min_y + bbox.max_y) / 2.0;
        Self {
            path,
            margin_m,
            lon_m: 111_320.0 * latitude.to_radians().cos(),
            lat_m: 110_570.0,
        }
    }

    /// The ribbon's own bounding box, in degrees.
    ///
    /// The fine pass lays its grid over this rather than the whole request
    /// area. Masking cells outside the ribbon still leaves them allocated, so
    /// the cell budget gets spent on cells the search will never visit — on a
    /// long route that is most of the budget, and the grid is coarsened for
    /// nothing.
    pub(super) fn bounds(&self) -> Option<BBox> {
        let first = *self.path.first()?;
        let (lon_margin, lat_margin) = (self.margin_m / self.lon_m, self.margin_m / self.lat_m);
        let bounds = self.path.iter().fold(
            BBox {
                min_x: first[0],
                min_y: first[1],
                max_x: first[0],
                max_y: first[1],
            },
            |mut bounds, point| {
                bounds.min_x = bounds.min_x.min(point[0]);
                bounds.min_y = bounds.min_y.min(point[1]);
                bounds.max_x = bounds.max_x.max(point[0]);
                bounds.max_y = bounds.max_y.max(point[1]);
                bounds
            },
        );
        Some(BBox {
            min_x: bounds.min_x - lon_margin,
            min_y: bounds.min_y - lat_margin,
            max_x: bounds.max_x + lon_margin,
            max_y: bounds.max_y + lat_margin,
        })
    }

    fn contains(&self, point: LonLat) -> bool {
        let limit_squared = self.margin_m * self.margin_m;
        self.path.windows(2).any(|edge| {
            point_to_segment_squared(point, edge[0], edge[1], self.lon_m, self.lat_m)
                <= limit_squared
        })
    }
}

pub(super) struct Grid {
    bbox: BBox,
    pub(super) rows: usize,
    pub(super) columns: usize,
    pub(super) cell_size_m: f64,
    pub(super) cells: Vec<Option<Cell>>,
    allowed: Option<Vec<bool>>,
    pub(super) classification: Classification,
}

/// Split of cell-classification cost. `is_collision` and `cell_touches_channel`
/// are very different shapes of work — a point ray-cast against merged land
/// versus a rect/polygon intersection against fairways — so they are measured
/// apart rather than as one bucket.
#[derive(Clone, Copy, Default)]
pub(super) struct Classification {
    pub(super) obstacle: Duration,
    pub(super) obstacle_checks: usize,
    pub(super) channel: Duration,
    pub(super) channel_checks: usize,
}

impl Grid {
    pub(super) fn new(bbox: &BBox, requested_cell_size_m: f64, guide: Option<&Guide>) -> Self {
        let (width_km, height_km) = bbox.extent_km();
        let mut cell_size_m = requested_cell_size_m.max(MIN_CELL_SIZE_M);
        let mut columns = grid_count(width_km * 1_000.0, cell_size_m);
        let mut rows = grid_count(height_km * 1_000.0, cell_size_m);
        let count = rows.saturating_mul(columns);
        if count > MAX_CELLS {
            cell_size_m *= (count as f64 / MAX_CELLS as f64).sqrt();
            columns = grid_count(width_km * 1_000.0, cell_size_m);
            rows = grid_count(height_km * 1_000.0, cell_size_m);
            // Logged because the search is now coarser than requested, and a
            // passage narrower than the new spacing will not be found. A
            // tighter corridor is the usual remedy, since the budget is spent
            // over the whole bounding box.
            log::info!(
                "Search area needs {count} cells at {requested_cell_size_m:.0}m, over the \
                 {MAX_CELLS} limit — using {cell_size_m:.0}m instead ({columns} x {rows}). \
                 Narrow channels may be missed; try a smaller corridor.",
            );
        }

        let mut grid = Self {
            bbox: bbox.clone(),
            rows,
            columns,
            cell_size_m,
            cells: vec![None; rows * columns],
            allowed: None,
            classification: Classification::default(),
        };
        grid.allowed = guide.map(|guide| {
            (0..grid.cells.len())
                .map(|index| guide.contains(grid.point(index)))
                .collect()
        });
        grid
    }

    pub(super) fn index(&self, row: usize, column: usize) -> usize {
        row * self.columns + column
    }

    fn row_column(&self, index: usize) -> (usize, usize) {
        (index / self.columns, index % self.columns)
    }

    pub(super) fn point(&self, index: usize) -> LonLat {
        let (row, column) = self.row_column(index);
        [
            self.bbox.min_x
                + column as f64 * (self.bbox.max_x - self.bbox.min_x) / (self.columns - 1) as f64,
            self.bbox.min_y
                + row as f64 * (self.bbox.max_y - self.bbox.min_y) / (self.rows - 1) as f64,
        ]
    }

    pub(super) fn cell(
        &mut self,
        index: usize,
        obstacles: &ObstacleIndex,
        channels: Option<&ChannelIndex>,
    ) -> Cell {
        if let Some(cell) = self.cells[index] {
            return cell;
        }

        let point = self.point(index);
        let cell = if self.allowed.as_ref().is_some_and(|allowed| !allowed[index]) {
            // Outside the guide ribbon: no geometry is consulted, so there is
            // nothing to attribute.
            Cell {
                point,
                blocked: true,
                channel: false,
            }
        } else {
            let started = Instant::now();
            let blocked = is_collision(point, obstacles);
            self.classification.obstacle += started.elapsed();
            self.classification.obstacle_checks += 1;

            let channel = match channels {
                Some(channels) if !blocked => {
                    let lon_step = (self.bbox.max_x - self.bbox.min_x) / (self.columns - 1) as f64;
                    let lat_step = (self.bbox.max_y - self.bbox.min_y) / (self.rows - 1) as f64;
                    let started = Instant::now();
                    let touches = cell_touches_channel(point, lon_step, lat_step, channels);
                    self.classification.channel += started.elapsed();
                    self.classification.channel_checks += 1;
                    touches
                }
                _ => false,
            };
            Cell {
                point,
                blocked,
                channel,
            }
        };
        self.cells[index] = Some(cell);
        cell
    }

    pub(super) fn neighbours(&self, index: usize) -> impl Iterator<Item = usize> + '_ {
        let (row, column) = self.row_column(index);
        NEIGHBOURS.into_iter().filter_map(move |(dx, dy)| {
            let next_column = column.checked_add_signed(dx)?;
            let next_row = row.checked_add_signed(dy)?;
            (next_column < self.columns && next_row < self.rows)
                .then(|| self.index(next_row, next_column))
        })
    }

    pub(super) fn attachment_cells(
        &mut self,
        point: LonLat,
        obstacles: &ObstacleIndex,
        channels: Option<&ChannelIndex>,
    ) -> Vec<usize> {
        let column = ((point[0] - self.bbox.min_x) / (self.bbox.max_x - self.bbox.min_x)
            * (self.columns - 1) as f64)
            .round()
            .clamp(0.0, (self.columns - 1) as f64) as isize;
        let row = ((point[1] - self.bbox.min_y) / (self.bbox.max_y - self.bbox.min_y)
            * (self.rows - 1) as f64)
            .round()
            .clamp(0.0, (self.rows - 1) as f64) as isize;
        let mut cells = Vec::new();
        for dy in -ATTACH_CELLS..=ATTACH_CELLS {
            for dx in -ATTACH_CELLS..=ATTACH_CELLS {
                let (column, row) = (column + dx, row + dy);
                if column < 0
                    || row < 0
                    || column >= self.columns as isize
                    || row >= self.rows as isize
                {
                    continue;
                }
                let index = self.index(row as usize, column as usize);
                let cell = self.cell(index, obstacles, channels);
                if !cell.blocked && edge_between_clear_points(point, cell.point, obstacles) {
                    cells.push(index);
                }
            }
        }
        cells.sort_by(|left, right| {
            haversine_m(&point, &self.point(*left))
                .total_cmp(&haversine_m(&point, &self.point(*right)))
        });
        cells
    }

    pub(super) fn debug(&self, stage: &str, expanded: &[LonLat], centerline: &[LonLat]) {
        let is_allowed = |index| self.allowed.as_ref().is_none_or(|allowed| allowed[index]);
        let mut lines = Vec::new();
        for row in 0..self.rows {
            add_runs(
                &mut lines,
                0..=self.columns,
                |column| column < self.columns && is_allowed(self.index(row, column)),
                |from, to| {
                    [
                        self.point(self.index(row, from)),
                        self.point(self.index(row, to)),
                    ]
                },
            );
        }
        for column in 0..self.columns {
            add_runs(
                &mut lines,
                0..=self.rows,
                |row| row < self.rows && is_allowed(self.index(row, column)),
                |from, to| {
                    [
                        self.point(self.index(from, column)),
                        self.point(self.index(to, column)),
                    ]
                },
            );
        }
        debug::staged_segments("grid", "lines", stage, &lines);

        let preferred: Vec<LonLat> = self
            .cells
            .iter()
            .flatten()
            .filter(|cell| cell.channel)
            .map(|cell| cell.point)
            .collect();
        debug::staged_point_groups("grid_preferred", stage, &[("channel", &preferred)]);
        debug::staged_point_groups("grid_steps", stage, &[("expanded", expanded)]);
        debug::staged_point_groups("grid_centerline", stage, &[("expanded", centerline)]);
    }
}

fn grid_count(span_m: f64, cell_size_m: f64) -> usize {
    ((span_m / cell_size_m).ceil() as usize + 1).max(2)
}

fn point_to_segment_squared(
    point: LonLat,
    start: LonLat,
    end: LonLat,
    lon_m: f64,
    lat_m: f64,
) -> f64 {
    let (px, py) = ((point[0] - start[0]) * lon_m, (point[1] - start[1]) * lat_m);
    let (dx, dy) = ((end[0] - start[0]) * lon_m, (end[1] - start[1]) * lat_m);
    let length_squared = dx * dx + dy * dy;
    if length_squared == 0.0 {
        return px * px + py * py;
    }
    let t = ((px * dx + py * dy) / length_squared).clamp(0.0, 1.0);
    let (nearest_x, nearest_y) = (t * dx, t * dy);
    let (x, y) = (px - nearest_x, py - nearest_y);
    x * x + y * y
}

fn cell_touches_channel(
    point: LonLat,
    lon_step: f64,
    lat_step: f64,
    channels: &ChannelIndex,
) -> bool {
    let (half_lon, half_lat) = (lon_step / 2.0, lat_step / 2.0);
    rect_touches_channel(
        [point[0] - half_lon, point[1] - half_lat],
        [point[0] + half_lon, point[1] + half_lat],
        channels,
    )
}

fn add_runs(
    lines: &mut Vec<[LonLat; 2]>,
    indices: std::ops::RangeInclusive<usize>,
    allowed: impl Fn(usize) -> bool,
    line: impl Fn(usize, usize) -> [LonLat; 2],
) {
    let mut first = None;
    for index in indices {
        if allowed(index) && first.is_none() {
            first = Some(index);
        } else if !allowed(index)
            && let Some(start) = first.take()
        {
            let end = index - 1;
            if start != end {
                lines.push(line(start, end));
            }
        }
    }
}

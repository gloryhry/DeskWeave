//! Desktop geometry in DIPs. Saved partition rectangles are workspace-local.

use deskweave_render::Rect;

pub const OUTER_MARGIN: f32 = 32.0;
pub const CARD_SHADOW_PAD: f32 = 6.0;
pub const SPLIT_GAP: f32 = 24.0;
pub const PART_GAP: f32 = 16.0;
pub const MIN_PART_W: f32 = 180.0;
pub const MIN_PART_H: f32 = 120.0;
pub const COLLAPSED_H: f32 = 46.0;
const CELL_W: f32 = 84.0;
const CELL_H: f32 = 92.0;
const SNAP_DISTANCE: f32 = 10.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DesktopZones {
    pub workspace: Rect,
    pub splitter: Rect,
    pub calendar_month: Rect,
    pub calendar_year: Rect,
    pub countdown_collapsed: Rect,
    pub countdown_expanded: Rect,
}

impl DesktopZones {
    pub fn compute(work_w: f32, work_h: f32, left_ratio: f32) -> Self {
        let work_w = finite(work_w, 1024.0).max(1.0);
        let work_h = finite(work_h, 768.0).max(1.0);
        let ratio = finite(left_ratio, 0.68).clamp(0.20, 0.85);
        let min_cal_w = 250.0_f32.min(((work_w - 64.0 - 24.0) * 0.45).max(180.0));
        let workspace_right = (work_w * ratio - 12.0).clamp(
            OUTER_MARGIN + MIN_PART_W,
            (work_w - OUTER_MARGIN - SPLIT_GAP - min_cal_w).max(OUTER_MARGIN + MIN_PART_W),
        );
        let bottom = (work_h - OUTER_MARGIN).max(OUTER_MARGIN);
        let workspace = Rect::new(OUTER_MARGIN, OUTER_MARGIN, workspace_right, bottom);
        let splitter = Rect::new(
            workspace_right + 6.0,
            OUTER_MARGIN,
            workspace_right + 18.0,
            bottom,
        );
        let right = work_w - OUTER_MARGIN;
        let available_right = (right - (workspace_right + SPLIT_GAP)).max(min_cal_w);
        let month_w = available_right.min(440.0);
        let year_w = available_right.min(480.0);
        let available_h = (bottom - OUTER_MARGIN).max(0.0);
        let collapsed_h = COLLAPSED_H.min(available_h);
        let month_max_h = (available_h - collapsed_h - PART_GAP).max(0.0);
        let month_bottom = OUTER_MARGIN + month_max_h.min(404.0);
        let countdown_top = (month_bottom + PART_GAP)
            .min(bottom - collapsed_h)
            .max(OUTER_MARGIN);
        Self {
            workspace,
            splitter,
            calendar_month: Rect::new(right - month_w, OUTER_MARGIN, right, month_bottom),
            calendar_year: Rect::new(right - year_w, OUTER_MARGIN, right, bottom),
            countdown_collapsed: Rect::new(
                right - month_w,
                countdown_top,
                right,
                countdown_top + collapsed_h,
            ),
            countdown_expanded: Rect::new(
                right - month_w,
                countdown_top,
                right,
                bottom.max(countdown_top + collapsed_h),
            ),
        }
    }
}

/// Balanced initial cards; every returned rectangle uses saved local coordinates.
pub fn compute_default_partitions(count: usize, workspace: Rect) -> Vec<Rect> {
    if count == 0 {
        return Vec::new();
    }
    let width = workspace.width();
    let height = workspace.height();
    let column_w = (width - PART_GAP * count.saturating_sub(1) as f32) / count as f32;
    if column_w >= 220.0 {
        return (0..count)
            .map(|index| {
                let x = index as f32 * (column_w + PART_GAP);
                Rect::new(x, 0.0, x + column_w, height)
            })
            .collect();
    }
    let stack_h = (height - PART_GAP * count.saturating_sub(1) as f32) / count as f32;
    if stack_h >= MIN_PART_H {
        return (0..count)
            .map(|index| {
                let y = index as f32 * (stack_h + PART_GAP);
                Rect::new(0.0, y, width, y + stack_h)
            })
            .collect();
    }
    // Large partition counts use the available two-dimensional capacity. When
    // the count exceeds that capacity, every card still remains reachable.
    let max_cols = (((width + PART_GAP) / (MIN_PART_W + PART_GAP)).floor() as usize).max(1);
    let max_rows = (((height + PART_GAP) / (MIN_PART_H + PART_GAP)).floor() as usize).max(1);
    let cols = count.div_ceil(max_rows).min(max_cols).max(1);
    let rows = count.div_ceil(cols).min(max_rows);
    let capacity = cols * rows;
    let card_w = ((width - PART_GAP * cols.saturating_sub(1) as f32) / cols as f32).max(0.0);
    let card_h = ((height - PART_GAP * rows.saturating_sub(1) as f32) / rows as f32).max(0.0);
    (0..count)
        .map(|index| {
            let slot = index % capacity;
            let x = ((slot % cols) as f32 * (card_w + PART_GAP)).min(width);
            let y = ((slot / cols) as f32 * (card_h + PART_GAP)).min(height);
            Rect::new(x, y, (x + card_w).min(width), (y + card_h).min(height))
        })
        .collect()
}

/// Find a free card position, scanning a bounded grid before reusing the origin.
#[allow(dead_code)] // Compatibility entry point; new cards use place_new_partition.
pub fn find_open_slot(existing: &[Rect], workspace: Rect) -> Rect {
    let width = workspace.width();
    let height = workspace.height();
    let card_w = 260.0_f32.min(width);
    let card_h = 240.0_f32.min(height);
    let max_x = (width - card_w).max(0.0);
    let max_y = (height - card_h).max(0.0);
    let cols = (max_x / PART_GAP).floor() as usize + 1;
    let rows = (max_y / PART_GAP).floor() as usize + 1;
    for row in 0..rows {
        let y = (row as f32 * PART_GAP).min(max_y);
        for col in 0..cols {
            let x = (col as f32 * PART_GAP).min(max_x);
            let candidate = Rect::new(x, y, x + card_w, y + card_h);
            if existing
                .iter()
                .all(|other| !overlaps_with_gap(candidate, *other, PART_GAP))
            {
                return candidate;
            }
        }
    }
    // Cards can fill the workspace. Keep a new card reachable and within bounds.
    Rect::new(0.0, 0.0, card_w, card_h)
}

pub fn clamp_partition_to_workspace(r: Rect, workspace: Rect, collapsed: bool) -> Rect {
    let available_w = workspace.width();
    let available_h = workspace.height();
    let width = finite(r.width(), MIN_PART_W).clamp(MIN_PART_W.min(available_w), available_w);
    let height = if collapsed {
        COLLAPSED_H.min(available_h)
    } else {
        finite(r.height(), MIN_PART_H).clamp(MIN_PART_H.min(available_h), available_h)
    };
    let left = finite(r.left, 0.0).clamp(0.0, (available_w - width).max(0.0));
    let top = finite(r.top, 0.0).clamp(0.0, (available_h - height).max(0.0));
    Rect::new(left, top, left + width, top + height)
}

/// A partition's visible bounds and the size constraint applied to it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PartitionBox {
    pub rect: Rect,
    pub collapsed: bool,
}

const LAYOUT_EPSILON: f32 = 0.05;

/// Add a full-size card to free space, splitting an existing card if necessary.
/// Existing and returned rectangles use workspace-local coordinates.
pub fn place_new_partition(existing: &[PartitionBox], workspace: Rect) -> (Vec<Rect>, Rect) {
    let workspace = local_workspace(workspace);
    if existing.is_empty() {
        return (Vec::new(), workspace);
    }
    let mut rects = resolve_non_overlapping_layout(existing, None, None, None, workspace);
    if let Some(free) = largest_free_rectangle(&rects, workspace) {
        return (rects, free);
    }
    let split = rects
        .iter()
        .enumerate()
        .filter(|(index, r)| {
            !existing[*index].collapsed
                && (r.width() + LAYOUT_EPSILON >= MIN_PART_W * 2.0 + PART_GAP
                    || r.height() + LAYOUT_EPSILON >= MIN_PART_H * 2.0 + PART_GAP)
        })
        .max_by(|(ai, a), (bi, b)| {
            (a.width() * a.height())
                .total_cmp(&(b.width() * b.height()))
                .then_with(|| bi.cmp(ai))
        })
        .map(|(index, r)| (index, *r));
    if let Some((index, r)) = split {
        let can_x = r.width() + LAYOUT_EPSILON >= MIN_PART_W * 2.0 + PART_GAP;
        let can_y = r.height() + LAYOUT_EPSILON >= MIN_PART_H * 2.0 + PART_GAP;
        let horizontal = can_x && (r.width() >= r.height() || !can_y);
        let added = if horizontal {
            let half = (r.width() - PART_GAP) / 2.0;
            rects[index].right = r.left + half;
            Rect::new(r.left + half + PART_GAP, r.top, r.right, r.bottom)
        } else {
            let half = (r.height() - PART_GAP) / 2.0;
            rects[index].bottom = r.top + half;
            Rect::new(r.left, r.top + half + PART_GAP, r.right, r.bottom)
        };
        return (rects, added);
    }
    // Keep the new card last in visual order before assigning the default slots.
    let mut boxes: Vec<_> = existing
        .iter()
        .zip(&rects)
        .map(|(item, rect)| PartitionBox {
            rect: *rect,
            collapsed: item.collapsed,
        })
        .collect();
    boxes.push(PartitionBox {
        rect: Rect::new(
            workspace.right,
            workspace.bottom,
            workspace.right + MIN_PART_W,
            workspace.bottom + MIN_PART_H,
        ),
        collapsed: false,
    });
    let mut tiled = retile_preserving_order(&boxes, None, workspace);
    let added = tiled.pop().unwrap_or(workspace);
    (tiled, added)
}

/// Resolve collisions with the active card taking precedence over its neighbors.
/// A resize uses the gesture's original bounds to keep neighbors on their side.
/// When minimum-size capacity is exceeded, the existing default-slot fallback
/// keeps every partition; those slots can repeat at that documented boundary.
pub fn resolve_non_overlapping_layout(
    items: &[PartitionBox],
    active: Option<usize>,
    resize_edge: Option<ResizeEdge>,
    origins: Option<&[Rect]>,
    workspace: Rect,
) -> Vec<Rect> {
    let workspace = local_workspace(workspace);
    let mut rects: Vec<_> = items
        .iter()
        .map(|item| clamp_partition_to_workspace(item.rect, workspace, item.collapsed))
        .collect();
    let active = active.filter(|index| *index < items.len());
    let origins = origins.filter(|origins| origins.len() == items.len());
    for _ in 0..24 {
        if !has_overlap(&rects) {
            return rects;
        }
        let before = rects.clone();
        if let Some(a) = active {
            let mut neighbors: Vec<_> = (0..items.len()).filter(|b| *b != a).collect();
            neighbors.sort_by(|left, right| {
                center_distance(rects[a], rects[*left])
                    .total_cmp(&center_distance(rects[a], rects[*right]))
                    .then_with(|| left.cmp(right))
            });
            for b in neighbors {
                let original = origins.map(|origins| (origins[a], origins[b]));
                resolve_pair(&mut rects, items, a, b, resize_edge, original, workspace);
            }
        }
        for a in 0..items.len() {
            if active == Some(a) {
                continue;
            }
            for b in a + 1..items.len() {
                if active == Some(b) {
                    continue;
                }
                resolve_pair(&mut rects, items, a, b, None, None, workspace);
            }
        }
        if before == rects {
            break;
        }
    }
    if !has_overlap(&rects) {
        return rects;
    }
    let current: Vec<_> = items
        .iter()
        .zip(rects)
        .map(|(item, rect)| PartitionBox {
            rect,
            collapsed: item.collapsed,
        })
        .collect();
    let order = if resize_edge.is_some() { origins } else { None };
    retile_preserving_order(&current, order, workspace)
}

/// Scale saved local bounds to a changed workspace and resolve any reduced gaps.
pub fn scale_partitions_to_workspace(
    items: &[PartitionBox],
    old_workspace: Rect,
    new_workspace: Rect,
) -> Vec<Rect> {
    let old = local_workspace(old_workspace);
    let new = local_workspace(new_workspace);
    let scale_x = if old.width() > LAYOUT_EPSILON {
        new.width() / old.width()
    } else {
        1.0
    };
    let scale_y = if old.height() > LAYOUT_EPSILON {
        new.height() / old.height()
    } else {
        1.0
    };
    let scaled: Vec<_> = items
        .iter()
        .map(|item| {
            let left = finite(item.rect.left, 0.0) * scale_x;
            let top = finite(item.rect.top, 0.0) * scale_y;
            let height = if item.collapsed {
                COLLAPSED_H
            } else {
                item.rect.height() * scale_y
            };
            PartitionBox {
                rect: Rect::new(left, top, left + item.rect.width() * scale_x, top + height),
                collapsed: item.collapsed,
            }
        })
        .collect();
    resolve_non_overlapping_layout(&scaled, None, None, None, new)
}

/// True when two cards intersect or have less than the required 16-DIP gap.
/// Rounding errors of up to 0.05 DIP at a shared separation are accepted.
pub fn has_overlap(rects: &[Rect]) -> bool {
    rects
        .iter()
        .enumerate()
        .any(|(index, a)| rects[index + 1..].iter().any(|b| partition_overlap(*a, *b)))
}

fn local_workspace(workspace: Rect) -> Rect {
    Rect::new(
        0.0,
        0.0,
        finite(workspace.width(), 0.0),
        finite(workspace.height(), 0.0),
    )
}

fn partition_overlap(a: Rect, b: Rect) -> bool {
    overlaps_with_gap(a, b, PART_GAP - LAYOUT_EPSILON)
}

fn largest_free_rectangle(existing: &[Rect], workspace: Rect) -> Option<Rect> {
    let width = workspace.width();
    let height = workspace.height();
    let mut xs = vec![0.0, width];
    let mut ys = vec![0.0, height];
    for r in existing {
        xs.extend([
            (r.left - PART_GAP).clamp(0.0, width),
            (r.right + PART_GAP).clamp(0.0, width),
        ]);
        ys.extend([
            (r.top - PART_GAP).clamp(0.0, height),
            (r.bottom + PART_GAP).clamp(0.0, height),
        ]);
    }
    xs.sort_by(f32::total_cmp);
    ys.sort_by(f32::total_cmp);
    xs.dedup_by(|a, b| (*a - *b).abs() <= LAYOUT_EPSILON);
    ys.dedup_by(|a, b| (*a - *b).abs() <= LAYOUT_EPSILON);
    let cols = xs.len().saturating_sub(1);
    let rows = ys.len().saturating_sub(1);
    let mut free = vec![vec![true; cols]; rows];
    for (row, y) in ys.windows(2).enumerate() {
        for (col, x) in xs.windows(2).enumerate() {
            let cell = Rect::new(x[0], y[0], x[1], y[1]);
            free[row][col] = !existing.iter().any(|r| partition_overlap(cell, *r));
        }
    }
    let mut best = None;
    let mut best_area = 0.0;
    for top in 0..rows {
        let mut open = vec![true; cols];
        for bottom in top..rows {
            for (col, value) in open.iter_mut().enumerate() {
                *value &= free[bottom][col];
            }
            if ys[bottom + 1] - ys[top] + LAYOUT_EPSILON < MIN_PART_H {
                continue;
            }
            let mut col = 0;
            while col < cols {
                if !open[col] {
                    col += 1;
                    continue;
                }
                let start = col;
                while col < cols && open[col] {
                    col += 1;
                }
                let candidate = Rect::new(xs[start], ys[top], xs[col], ys[bottom + 1]);
                let area = candidate.width() * candidate.height();
                if candidate.width() + LAYOUT_EPSILON >= MIN_PART_W
                    && area > best_area + LAYOUT_EPSILON
                {
                    best = Some(candidate);
                    best_area = area;
                }
            }
        }
    }
    best
}

fn retile_preserving_order(
    items: &[PartitionBox],
    origins: Option<&[Rect]>,
    workspace: Rect,
) -> Vec<Rect> {
    let mut order: Vec<_> = (0..items.len()).collect();
    let visual = |index: usize| origins.map_or(items[index].rect, |original| original[index]);
    order.sort_by(|a, b| {
        let a_rect = visual(*a);
        let b_rect = visual(*b);
        (a_rect.top + a_rect.bottom)
            .total_cmp(&(b_rect.top + b_rect.bottom))
            .then_with(|| (a_rect.left + a_rect.right).total_cmp(&(b_rect.left + b_rect.right)))
            .then_with(|| a.cmp(b))
    });
    let slots = compute_default_partitions(items.len(), workspace);
    let mut rects = vec![Rect::default(); items.len()];
    for (slot, index) in slots.into_iter().zip(order) {
        rects[index] = clamp_partition_to_workspace(slot, workspace, items[index].collapsed);
    }
    rects
}

fn center_distance(a: Rect, b: Rect) -> f32 {
    let dx = (a.left + a.right - b.left - b.right) / 2.0;
    let dy = (a.top + a.bottom - b.top - b.bottom) / 2.0;
    dx * dx + dy * dy
}

#[derive(Clone, Copy)]
enum PushSide {
    Left,
    Right,
    Up,
    Down,
}

fn resolve_pair(
    rects: &mut [Rect],
    items: &[PartitionBox],
    a: usize,
    b: usize,
    resize_edge: Option<ResizeEdge>,
    origins: Option<(Rect, Rect)>,
    workspace: Rect,
) {
    if !partition_overlap(rects[a], rects[b]) {
        return;
    }
    let mut sides = if let Some(edge) = resize_edge {
        let (origin_a, origin_b) = origins.unwrap_or((rects[a], rects[b]));
        let mut sides = Vec::with_capacity(2);
        if matches!(
            edge,
            ResizeEdge::E
                | ResizeEdge::W
                | ResizeEdge::NE
                | ResizeEdge::NW
                | ResizeEdge::SE
                | ResizeEdge::SW
        ) {
            let side = if origin_b.left + origin_b.right < origin_a.left + origin_a.right {
                PushSide::Left
            } else if origin_b.left + origin_b.right > origin_a.left + origin_a.right {
                PushSide::Right
            } else if matches!(edge, ResizeEdge::W | ResizeEdge::NW | ResizeEdge::SW) {
                PushSide::Left
            } else {
                PushSide::Right
            };
            sides.push(side);
        }
        if matches!(
            edge,
            ResizeEdge::N
                | ResizeEdge::S
                | ResizeEdge::NE
                | ResizeEdge::NW
                | ResizeEdge::SE
                | ResizeEdge::SW
        ) {
            let side = if origin_b.top + origin_b.bottom < origin_a.top + origin_a.bottom {
                PushSide::Up
            } else if origin_b.top + origin_b.bottom > origin_a.top + origin_a.bottom {
                PushSide::Down
            } else if matches!(edge, ResizeEdge::N | ResizeEdge::NE | ResizeEdge::NW) {
                PushSide::Up
            } else {
                PushSide::Down
            };
            sides.push(side);
        }
        sides
    } else {
        vec![
            PushSide::Left,
            PushSide::Right,
            PushSide::Up,
            PushSide::Down,
        ]
    };
    let penetration = |side: &PushSide| match side {
        PushSide::Left => rects[b].right + PART_GAP - rects[a].left,
        PushSide::Right => rects[a].right + PART_GAP - rects[b].left,
        PushSide::Up => rects[b].bottom + PART_GAP - rects[a].top,
        PushSide::Down => rects[a].bottom + PART_GAP - rects[b].top,
    };
    sides.sort_by(|left, right| penetration(left).total_cmp(&penetration(right)));
    for side in sides {
        if let Some((new_a, new_b)) = separate_pair(
            rects[a],
            rects[b],
            items[a].collapsed,
            items[b].collapsed,
            side,
            workspace,
        ) {
            rects[a] = new_a;
            rects[b] = new_b;
            return;
        }
    }
}

fn separate_pair(
    a: Rect,
    b: Rect,
    a_collapsed: bool,
    b_collapsed: bool,
    side: PushSide,
    workspace: Rect,
) -> Option<(Rect, Rect)> {
    let (horizontal, positive) = match side {
        PushSide::Left => (true, false),
        PushSide::Right => (true, true),
        PushSide::Up => (false, false),
        PushSide::Down => (false, true),
    };
    let (mut a_low, mut a_high, mut b_low, mut b_high, bound) = if horizontal {
        (a.left, a.right, b.left, b.right, workspace.width())
    } else {
        (a.top, a.bottom, b.top, b.bottom, workspace.height())
    };
    let minimum = if horizontal {
        MIN_PART_W.min(bound)
    } else {
        MIN_PART_H.min(bound)
    };
    let a_min = if !horizontal && a_collapsed {
        a_high - a_low
    } else {
        minimum
    };
    let b_min = if !horizontal && b_collapsed {
        b_high - b_low
    } else {
        minimum
    };
    let mut needed = if positive {
        a_high + PART_GAP - b_low
    } else {
        b_high + PART_GAP - a_low
    };
    let movement = needed
        .min(if positive { bound - b_high } else { b_low })
        .max(0.0);
    if positive {
        b_low += movement;
        b_high += movement;
    } else {
        b_low -= movement;
        b_high -= movement;
    }
    needed -= movement;
    let shrink_b = needed.min((b_high - b_low - b_min).max(0.0)).max(0.0);
    if positive {
        b_low += shrink_b;
    } else {
        b_high -= shrink_b;
    }
    needed -= shrink_b;
    let shrink_a = needed.min((a_high - a_low - a_min).max(0.0)).max(0.0);
    if positive {
        a_high -= shrink_a;
    } else {
        a_low += shrink_a;
    }
    needed -= shrink_a;
    if needed > LAYOUT_EPSILON {
        return None;
    }
    let a = if horizontal {
        Rect::new(a_low, a.top, a_high, a.bottom)
    } else {
        Rect::new(a.left, a_low, a.right, a_high)
    };
    let b = if horizontal {
        Rect::new(b_low, b.top, b_high, b.bottom)
    } else {
        Rect::new(b.left, b_low, b.right, b_high)
    };
    (!partition_overlap(a, b)).then_some((a, b))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResizeEdge {
    N,
    S,
    E,
    W,
    NE,
    NW,
    SE,
    SW,
}

pub fn hit_resize_edge(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    edge: f32,
    collapsed: bool,
) -> Option<ResizeEdge> {
    if !x.is_finite() || !y.is_finite() || x < 0.0 || y < 0.0 || x >= w || y >= h {
        return None;
    }
    let edge = finite(edge, CARD_SHADOW_PAD).max(0.0).min(w.min(h) / 2.0);
    let west = x < edge;
    let east = x >= w - edge;
    if collapsed {
        return if west {
            Some(ResizeEdge::W)
        } else if east {
            Some(ResizeEdge::E)
        } else {
            None
        };
    }
    let north = y < edge;
    let south = y >= h - edge;
    match (north, south, east, west) {
        (true, _, true, _) => Some(ResizeEdge::NE),
        (true, _, _, true) => Some(ResizeEdge::NW),
        (_, true, true, _) => Some(ResizeEdge::SE),
        (_, true, _, true) => Some(ResizeEdge::SW),
        (true, _, _, _) => Some(ResizeEdge::N),
        (_, true, _, _) => Some(ResizeEdge::S),
        (_, _, true, _) => Some(ResizeEdge::E),
        (_, _, _, true) => Some(ResizeEdge::W),
        _ => None,
    }
}

pub fn apply_resize(
    origin: Rect,
    edge: ResizeEdge,
    dx: f32,
    dy: f32,
    workspace: Rect,
    collapsed: bool,
) -> Rect {
    let mut r = clamp_partition_to_workspace(origin, workspace, collapsed);
    let dx = finite(dx, 0.0);
    let dy = finite(dy, 0.0);
    let min_w = MIN_PART_W.min(workspace.width());
    let min_h = MIN_PART_H.min(workspace.height());
    if matches!(edge, ResizeEdge::W | ResizeEdge::NW | ResizeEdge::SW) {
        r.left = (r.left + dx).clamp(0.0, r.right - min_w);
    }
    if matches!(edge, ResizeEdge::E | ResizeEdge::NE | ResizeEdge::SE) {
        r.right = (r.right + dx).clamp(r.left + min_w, workspace.width());
    }
    if !collapsed {
        if matches!(edge, ResizeEdge::N | ResizeEdge::NE | ResizeEdge::NW) {
            r.top = (r.top + dy).clamp(0.0, r.bottom - min_h);
        }
        if matches!(edge, ResizeEdge::S | ResizeEdge::SE | ResizeEdge::SW) {
            r.bottom = (r.bottom + dy).clamp(r.top + min_h, workspace.height());
        }
    }
    r
}

pub fn snap_partition_rect(r: Rect, siblings: &[Rect], workspace: Rect, collapsed: bool) -> Rect {
    let grid = |value: f32| (finite(value, 0.0) / 8.0).round() * 8.0;
    let left = grid(r.left);
    let top = grid(r.top);
    let r = clamp_partition_to_workspace(
        Rect::new(left, top, left + grid(r.width()), top + grid(r.height())),
        workspace,
        collapsed,
    );
    let mut best_x = SNAP_DISTANCE + 1.0;
    let mut best_y = SNAP_DISTANCE + 1.0;
    let mut offer_x = |offset: f32| {
        if offset.abs() <= SNAP_DISTANCE && offset.abs() < best_x.abs() {
            best_x = offset;
        }
    };
    let mut offer_y = |offset: f32| {
        if offset.abs() <= SNAP_DISTANCE && offset.abs() < best_y.abs() {
            best_y = offset;
        }
    };
    offer_x(-r.left);
    offer_x(workspace.width() - r.right);
    offer_y(-r.top);
    offer_y(workspace.height() - r.bottom);
    for sibling in siblings {
        for offset in [
            sibling.left - r.left,
            sibling.right - r.right,
            sibling.left - PART_GAP - r.right,
            sibling.right + PART_GAP - r.left,
        ] {
            offer_x(offset);
        }
        for offset in [
            sibling.top - r.top,
            sibling.bottom - r.bottom,
            sibling.top - PART_GAP - r.bottom,
            sibling.bottom + PART_GAP - r.top,
        ] {
            offer_y(offset);
        }
    }
    let dx = if best_x.abs() <= SNAP_DISTANCE {
        best_x
    } else {
        0.0
    };
    let dy = if best_y.abs() <= SNAP_DISTANCE {
        best_y
    } else {
        0.0
    };
    clamp_partition_to_workspace(
        Rect::new(r.left + dx, r.top + dy, r.right + dx, r.bottom + dy),
        workspace,
        collapsed,
    )
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridMetrics {
    pub cols: usize,
    pub cell_w: f32,
    pub cell_h: f32,
    pub content_h: f32,
    pub viewport_h: f32,
    pub max_scroll: f32,
}

pub fn icon_grid_metrics(content: Rect, count: usize) -> GridMetrics {
    let cols = ((content.width() / CELL_W).floor() as usize).max(1);
    let content_h = count.div_ceil(cols) as f32 * CELL_H;
    let viewport_h = content.height();
    GridMetrics {
        cols,
        cell_w: content.width() / cols as f32,
        cell_h: CELL_H,
        content_h,
        viewport_h,
        max_scroll: (content_h - viewport_h).max(0.0),
    }
}

pub fn scrollbar_thumb(
    track: Rect,
    scroll_y: f32,
    viewport_h: f32,
    content_h: f32,
) -> Option<Rect> {
    if !viewport_h.is_finite()
        || !content_h.is_finite()
        || viewport_h <= 0.0
        || content_h <= viewport_h
        || track.height() <= 0.0
        || track.width() <= 0.0
    {
        return None;
    }
    let thumb_h = (track.height() * viewport_h / content_h)
        .clamp(28.0_f32.min(track.height()), track.height());
    let max_scroll = content_h - viewport_h;
    let scroll = finite(scroll_y, 0.0).clamp(0.0, max_scroll);
    let top = track.top + (track.height() - thumb_h) * scroll / max_scroll;
    Some(Rect::new(track.left, top, track.right, top + thumb_h))
}

pub fn scroll_from_thumb_y(track: Rect, thumb_h: f32, thumb_top: f32, max_scroll: f32) -> f32 {
    let travel = (track.height() - finite(thumb_h, track.height())).max(0.0);
    if travel <= 0.0 || !max_scroll.is_finite() || max_scroll <= 0.0 {
        return 0.0;
    }
    ((finite(thumb_top, track.top) - track.top) / travel).clamp(0.0, 1.0) * max_scroll
}

/// Position a memo near its calendar, keeping it inside the monitor work area.
pub fn compute_memo_rect(
    cal_screen: Rect,
    occupied_below: Option<Rect>,
    work_screen: Rect,
    target_w: f32,
    target_h: f32,
) -> Rect {
    let width = finite(target_w, cal_screen.width())
        .clamp(240.0_f32.min(work_screen.width()), work_screen.width());
    let height =
        finite(target_h, 390.0).clamp(260.0_f32.min(work_screen.height()), work_screen.height());
    let gap = 12.0;
    let below = occupied_below.map_or(cal_screen.bottom, |r| r.bottom) + gap;
    let (preferred_left, preferred_top) = if below + height <= work_screen.bottom {
        (cal_screen.right - width, below)
    } else {
        (cal_screen.left - gap - width, cal_screen.top)
    };
    let left = preferred_left.clamp(work_screen.left, work_screen.right - width);
    let top = preferred_top.clamp(work_screen.top, work_screen.bottom - height);
    Rect::new(left, top, left + width, top + height)
}

fn finite(value: f32, fallback: f32) -> f32 {
    if value.is_finite() { value } else { fallback }
}

fn overlaps_with_gap(a: Rect, b: Rect, gap: f32) -> bool {
    a.left < b.right + gap
        && a.right + gap > b.left
        && a.top < b.bottom + gap
        && a.bottom + gap > b.top
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_zones(width: f32, ratio: f32) {
        let z = DesktopZones::compute(width, 900.0, ratio);
        assert_eq!(z.workspace.left, OUTER_MARGIN);
        assert!(z.workspace.width() >= MIN_PART_W);
        assert!(z.workspace.right < z.splitter.left);
        assert!(z.splitter.right < z.calendar_month.left);
        assert!(z.splitter.right < z.calendar_year.left);
        assert!(z.workspace.right + SPLIT_GAP <= z.calendar_month.left + 0.001);
        assert!(z.workspace.right + SPLIT_GAP <= z.calendar_year.left + 0.001);
        assert_eq!(z.calendar_month.right, width - OUTER_MARGIN);
        assert_eq!(z.calendar_year.right, width - OUTER_MARGIN);
        assert!(z.calendar_month.width() <= 440.0);
        assert!(z.calendar_year.width() <= 480.0);
        assert_eq!(z.calendar_month.height(), 404.0);
        assert_eq!(z.calendar_year.bottom, 868.0);
    }

    fn expanded(rect: Rect) -> PartitionBox {
        PartitionBox {
            rect,
            collapsed: false,
        }
    }

    fn assert_partition_invariants(rects: &[Rect], items: &[PartitionBox], workspace: Rect) {
        assert_eq!(rects.len(), items.len());
        assert!(!has_overlap(rects), "partition collision: {rects:?}");
        for (rect, item) in rects.iter().zip(items) {
            assert!(rect.left.is_finite() && rect.top.is_finite());
            assert!(rect.right.is_finite() && rect.bottom.is_finite());
            assert!(rect.left >= -LAYOUT_EPSILON && rect.top >= -LAYOUT_EPSILON);
            assert!(rect.right <= workspace.width() + LAYOUT_EPSILON);
            assert!(rect.bottom <= workspace.height() + LAYOUT_EPSILON);
            assert!(rect.width() + LAYOUT_EPSILON >= MIN_PART_W.min(workspace.width()));
            if item.collapsed {
                assert!(
                    (rect.height() - COLLAPSED_H.min(workspace.height())).abs() <= LAYOUT_EPSILON
                );
            } else {
                assert!(rect.height() + LAYOUT_EPSILON >= MIN_PART_H.min(workspace.height()));
            }
        }
    }

    #[test]
    fn first_new_partition_fills_workspace_in_local_coordinates() {
        let workspace = Rect::new(32.0, 32.0, 832.0, 632.0);
        let (existing, added) = place_new_partition(&[], workspace);
        assert!(existing.is_empty());
        assert_eq!(added, Rect::new(0.0, 0.0, 800.0, 600.0));
    }

    #[test]
    fn second_new_partition_splits_long_edge_and_keeps_original_index() {
        let workspace = Rect::new(0.0, 0.0, 800.0, 600.0);
        let original = expanded(workspace);
        let (existing, added) = place_new_partition(&[original], workspace);
        assert_eq!(existing, vec![Rect::new(0.0, 0.0, 392.0, 600.0)]);
        assert_eq!(added, Rect::new(408.0, 0.0, 800.0, 600.0));
        assert_partition_invariants(
            &[existing[0], added],
            &[original, expanded(added)],
            workspace,
        );
    }

    #[test]
    fn third_and_fourth_new_partitions_split_largest_remaining_cards() {
        let workspace = Rect::new(0.0, 0.0, 800.0, 600.0);
        let (second, added) = place_new_partition(&[expanded(workspace)], workspace);
        let two = [expanded(second[0]), expanded(added)];
        let (third, added) = place_new_partition(&two, workspace);
        assert_eq!(third[0], Rect::new(0.0, 0.0, 392.0, 292.0));
        assert_eq!(third[1], two[1].rect);
        assert_eq!(added, Rect::new(0.0, 308.0, 392.0, 600.0));
        let three = [expanded(third[0]), expanded(third[1]), expanded(added)];
        let (fourth, added) = place_new_partition(&three, workspace);
        assert_eq!(fourth[0], three[0].rect);
        assert_eq!(fourth[1], Rect::new(408.0, 0.0, 800.0, 292.0));
        assert_eq!(fourth[2], three[2].rect);
        assert_eq!(added, Rect::new(408.0, 308.0, 800.0, 600.0));
        let mut all = fourth;
        all.push(added);
        assert_partition_invariants(&all, &[expanded(added); 4], workspace);
    }

    #[test]
    fn free_space_placement_preserves_old_bounds_and_uses_largest_blank_rectangle() {
        let workspace = Rect::new(100.0, 200.0, 1000.0, 800.0);
        let items = [
            expanded(Rect::new(0.0, 0.0, 280.0, 600.0)),
            expanded(Rect::new(296.0, 0.0, 560.0, 200.0)),
        ];
        let (old, added) = place_new_partition(&items, workspace);
        assert_eq!(old, items.map(|item| item.rect));
        assert_eq!(added, Rect::new(296.0, 216.0, 900.0, 600.0));
        let mut all = old;
        all.push(added);
        assert_partition_invariants(&all, &[expanded(added); 3], workspace);
    }

    #[test]
    fn creation_uses_only_feasible_split_axis_and_never_splits_collapsed_cards() {
        let tall = Rect::new(0.0, 0.0, 300.0, 600.0);
        let (old, added) = place_new_partition(&[expanded(tall)], tall);
        assert_eq!(old[0], Rect::new(0.0, 0.0, 300.0, 292.0));
        assert_eq!(added, Rect::new(0.0, 308.0, 300.0, 600.0));
        let wide = Rect::new(0.0, 0.0, 800.0, 180.0);
        let (old, added) = place_new_partition(&[expanded(wide)], wide);
        assert_eq!(old[0], Rect::new(0.0, 0.0, 392.0, 180.0));
        assert_eq!(added, Rect::new(408.0, 0.0, 800.0, 180.0));
        let workspace = Rect::new(0.0, 0.0, 600.0, 400.0);
        let collapsed = PartitionBox {
            rect: workspace,
            collapsed: true,
        };
        let (old, added) = place_new_partition(&[collapsed], workspace);
        assert_eq!(old[0].height(), COLLAPSED_H);
        assert_eq!(added.top, COLLAPSED_H + PART_GAP);
        assert_eq!(added.width(), workspace.width());
    }

    #[test]
    fn creation_without_free_or_splittable_card_retiles_in_visual_order() {
        let workspace = Rect::new(0.0, 0.0, 600.0, 250.0);
        let items = [
            expanded(Rect::new(340.0, 0.0, 600.0, 250.0)),
            expanded(Rect::new(0.0, 0.0, 260.0, 250.0)),
        ];
        let (old, added) = place_new_partition(&items, workspace);
        assert!(old[1].left < old[0].left);
        assert!(old[0].left < added.left);
        let mut all = old;
        all.push(added);
        assert_partition_invariants(&all, &[expanded(added); 3], workspace);
    }

    #[test]
    fn active_move_pushes_neighbor_then_shrinks_it_at_workspace_boundary() {
        let workspace = Rect::new(0.0, 0.0, 800.0, 400.0);
        let items = [
            expanded(Rect::new(200.0, 0.0, 600.0, 400.0)),
            expanded(Rect::new(500.0, 0.0, 800.0, 400.0)),
        ];
        let rects = resolve_non_overlapping_layout(&items, Some(0), None, None, workspace);
        assert_eq!(rects[0], items[0].rect);
        assert_eq!(rects[1], Rect::new(616.0, 0.0, 800.0, 400.0));
        assert_partition_invariants(&rects, &items, workspace);
        let movable = [items[0], expanded(Rect::new(500.0, 0.0, 700.0, 400.0))];
        let rects = resolve_non_overlapping_layout(&movable, Some(0), None, None, workspace);
        assert_eq!(rects[0], movable[0].rect);
        assert_eq!(rects[1], Rect::new(616.0, 0.0, 800.0, 400.0));
    }

    #[test]
    fn active_move_shrinks_itself_after_neighbor_reaches_minimum_at_edge() {
        let workspace = Rect::new(0.0, 0.0, 800.0, 400.0);
        let items = [
            expanded(Rect::new(300.0, 0.0, 700.0, 400.0)),
            expanded(Rect::new(620.0, 0.0, 800.0, 400.0)),
        ];
        let rects = resolve_non_overlapping_layout(&items, Some(0), None, None, workspace);
        assert_eq!(rects[0], Rect::new(300.0, 0.0, 604.0, 400.0));
        assert_eq!(rects[1], items[1].rect);
        assert_partition_invariants(&rects, &items, workspace);
    }

    #[test]
    fn moving_past_neighbor_center_can_switch_its_side() {
        let workspace = Rect::new(0.0, 0.0, 800.0, 400.0);
        let items = [
            expanded(Rect::new(500.0, 0.0, 800.0, 400.0)),
            expanded(Rect::new(400.0, 0.0, 700.0, 400.0)),
        ];
        let rects = resolve_non_overlapping_layout(&items, Some(0), None, None, workspace);
        assert_eq!(rects[0], items[0].rect);
        assert_eq!(rects[1], Rect::new(184.0, 0.0, 484.0, 400.0));
        assert_partition_invariants(&rects, &items, workspace);
    }

    #[test]
    fn horizontal_resize_keeps_neighbor_on_its_original_side() {
        let workspace = Rect::new(0.0, 0.0, 800.0, 400.0);
        let origins = [
            Rect::new(0.0, 0.0, 200.0, 400.0),
            Rect::new(216.0, 0.0, 416.0, 400.0),
        ];
        let items = [
            expanded(Rect::new(0.0, 0.0, 780.0, 400.0)),
            expanded(origins[1]),
        ];
        let rects = resolve_non_overlapping_layout(
            &items,
            Some(0),
            Some(ResizeEdge::E),
            Some(&origins),
            workspace,
        );
        assert_eq!(rects[0], Rect::new(0.0, 0.0, 604.0, 400.0));
        assert_eq!(rects[1], Rect::new(620.0, 0.0, 800.0, 400.0));
        assert_partition_invariants(&rects, &items, workspace);
    }

    #[test]
    fn vertical_resize_keeps_neighbor_below_even_after_crossing_its_center() {
        let workspace = Rect::new(0.0, 0.0, 400.0, 800.0);
        let origins = [
            Rect::new(0.0, 0.0, 400.0, 160.0),
            Rect::new(0.0, 176.0, 400.0, 356.0),
        ];
        let items = [
            expanded(Rect::new(0.0, 0.0, 400.0, 760.0)),
            expanded(origins[1]),
        ];
        let rects = resolve_non_overlapping_layout(
            &items,
            Some(0),
            Some(ResizeEdge::S),
            Some(&origins),
            workspace,
        );
        assert_eq!(rects[0].bottom + PART_GAP, rects[1].top);
        assert!(rects[0].top < rects[1].top);
        assert_partition_invariants(&rects, &items, workspace);
    }

    #[test]
    fn resize_with_no_room_on_locked_axis_falls_back_without_collision() {
        let workspace = Rect::new(0.0, 0.0, 300.0, 600.0);
        let origins = [
            Rect::new(0.0, 0.0, 300.0, 240.0),
            Rect::new(0.0, 256.0, 300.0, 496.0),
        ];
        let items = [
            expanded(Rect::new(0.0, 180.0, 300.0, 420.0)),
            expanded(origins[1]),
        ];
        let rects = resolve_non_overlapping_layout(
            &items,
            Some(0),
            Some(ResizeEdge::E),
            Some(&origins),
            workspace,
        );
        assert!(rects[0].bottom + PART_GAP <= rects[1].top + LAYOUT_EPSILON);
        assert_partition_invariants(&rects, &items, workspace);
    }

    #[test]
    fn collapsed_neighbor_keeps_height_and_expansion_reclaims_its_space() {
        let workspace = Rect::new(0.0, 0.0, 400.0, 600.0);
        let collapsed = [
            PartitionBox {
                rect: Rect::new(0.0, 0.0, 400.0, 240.0),
                collapsed: true,
            },
            expanded(Rect::new(0.0, 256.0, 400.0, 600.0)),
        ];
        let rects = resolve_non_overlapping_layout(&collapsed, Some(0), None, None, workspace);
        assert_eq!(rects[0].height(), COLLAPSED_H);
        assert_eq!(rects[1], collapsed[1].rect);
        let expanded_items = [
            expanded(Rect::new(0.0, 0.0, 400.0, 400.0)),
            expanded(rects[1]),
        ];
        let rects = resolve_non_overlapping_layout(&expanded_items, Some(0), None, None, workspace);
        assert_eq!(rects[0], expanded_items[0].rect);
        assert_eq!(rects[1], Rect::new(0.0, 416.0, 400.0, 600.0));
        assert_partition_invariants(&rects, &expanded_items, workspace);
    }

    #[test]
    fn collapsed_cards_move_vertically_and_shrink_only_horizontally() {
        let workspace = Rect::new(0.0, 0.0, 800.0, 300.0);
        let items = [
            PartitionBox {
                rect: Rect::new(200.0, 100.0, 600.0, 146.0),
                collapsed: true,
            },
            PartitionBox {
                rect: Rect::new(500.0, 100.0, 800.0, 146.0),
                collapsed: true,
            },
        ];
        let rects = resolve_non_overlapping_layout(&items, Some(0), None, None, workspace);
        assert_partition_invariants(&rects, &items, workspace);
        assert_eq!(rects[0].height(), COLLAPSED_H);
        assert_eq!(rects[1].height(), COLLAPSED_H);
        let short_workspace = Rect::new(0.0, 0.0, 800.0, COLLAPSED_H);
        let rects = resolve_non_overlapping_layout(&items, Some(0), None, None, short_workspace);
        assert_partition_invariants(&rects, &items, short_workspace);
        assert_eq!(rects[1].width(), 184.0);
    }

    #[test]
    fn narrowing_workspace_scales_both_axes_and_resolves_reduced_gaps() {
        let old = Rect::new(32.0, 32.0, 932.0, 632.0);
        let new = Rect::new(32.0, 32.0, 632.0, 432.0);
        let items: Vec<_> = compute_default_partitions(3, old)
            .into_iter()
            .map(expanded)
            .collect();
        let rects = scale_partitions_to_workspace(&items, old, new);
        assert_partition_invariants(&rects, &items, new);
        assert!(rects[0].left < rects[1].left && rects[1].left < rects[2].left);
        let one = [expanded(Rect::new(90.0, 60.0, 450.0, 300.0))];
        assert_eq!(
            scale_partitions_to_workspace(&one, old, new),
            vec![Rect::new(60.0, 40.0, 300.0, 200.0)]
        );
    }

    #[test]
    fn workspace_scaling_preserves_collapsed_height() {
        let old = Rect::new(0.0, 0.0, 800.0, 600.0);
        let new = Rect::new(0.0, 0.0, 1000.0, 900.0);
        let items = [PartitionBox {
            rect: Rect::new(80.0, 120.0, 400.0, 166.0),
            collapsed: true,
        }];
        assert_eq!(
            scale_partitions_to_workspace(&items, old, new),
            vec![Rect::new(100.0, 180.0, 500.0, 226.0)]
        );
    }

    #[test]
    fn active_resize_resolves_a_chain_without_changing_item_order() {
        let workspace = Rect::new(0.0, 0.0, 1200.0, 400.0);
        let origins = [
            Rect::new(0.0, 0.0, 280.0, 400.0),
            Rect::new(296.0, 0.0, 576.0, 400.0),
            Rect::new(592.0, 0.0, 872.0, 400.0),
            Rect::new(888.0, 0.0, 1200.0, 400.0),
        ];
        let mut items = origins.map(expanded);
        items[0].rect.right = 600.0;
        let rects = resolve_non_overlapping_layout(
            &items,
            Some(0),
            Some(ResizeEdge::E),
            Some(&origins),
            workspace,
        );
        assert_partition_invariants(&rects, &items, workspace);
        for pair in rects.windows(2) {
            assert!(pair[0].right + PART_GAP <= pair[1].left + LAYOUT_EPSILON);
        }
    }

    #[test]
    fn overlapping_persisted_bounds_are_normalized_even_without_active_partition() {
        let workspace = Rect::new(32.0, 32.0, 832.0, 632.0);
        let items = [
            expanded(Rect::new(-100.0, -10.0, 600.0, 500.0)),
            expanded(Rect::new(150.0, 20.0, 750.0, 600.0)),
            expanded(Rect::new(300.0, 30.0, 1000.0, 800.0)),
        ];
        let rects = resolve_non_overlapping_layout(&items, Some(99), None, Some(&[]), workspace);
        assert_partition_invariants(&rects, &items, workspace);
    }

    #[test]
    fn empty_and_small_workspaces_keep_solver_results_finite() {
        let items = [expanded(Rect::new(-10.0, -10.0, 400.0, 300.0))];
        for workspace in [Rect::default(), Rect::new(10.0, 10.0, 100.0, 80.0)] {
            let rects = resolve_non_overlapping_layout(
                &items,
                Some(0),
                Some(ResizeEdge::SE),
                None,
                workspace,
            );
            assert_partition_invariants(&rects, &items, workspace);
            assert_partition_invariants(
                &scale_partitions_to_workspace(&items, Rect::default(), workspace),
                &items,
                workspace,
            );
            let (old, added) = place_new_partition(&[], workspace);
            assert!(old.is_empty());
            assert_eq!(added, local_workspace(workspace));
        }
    }

    #[test]
    fn overlap_detection_honors_gap_and_rounding_epsilon() {
        let a = Rect::new(0.0, 0.0, 200.0, 120.0);
        assert!(!has_overlap(&[a, Rect::new(216.0, 0.0, 416.0, 120.0)]));
        assert!(!has_overlap(&[a, Rect::new(215.96, 0.0, 415.96, 120.0)]));
        assert!(has_overlap(&[a, Rect::new(215.90, 0.0, 415.90, 120.0)]));
        assert!(!has_overlap(&[a, Rect::new(0.0, 136.0, 200.0, 256.0)]));
        assert!(has_overlap(&[a, Rect::new(0.0, 135.90, 200.0, 255.90)]));
        assert!(!has_overlap(&[]));
    }

    #[test]
    fn solver_is_deterministic_idempotent_and_preserves_invariants_across_gestures() {
        for (width, height, count) in [(800.0, 600.0, 4), (1080.0, 800.0, 6), (600.0, 500.0, 5)] {
            let workspace = Rect::new(0.0, 0.0, width, height);
            let base: Vec<_> = compute_default_partitions(count, workspace)
                .into_iter()
                .map(expanded)
                .collect();
            for active in 0..count {
                for (dx, dy) in [(-210.0, 96.0), (180.0, -110.0), (350.0, 180.0)] {
                    let mut items = base.clone();
                    let r = items[active].rect;
                    items[active].rect =
                        Rect::new(r.left + dx, r.top + dy, r.right + dx, r.bottom + dy);
                    let result =
                        resolve_non_overlapping_layout(&items, Some(active), None, None, workspace);
                    assert_partition_invariants(&result, &items, workspace);
                    assert_eq!(
                        result,
                        resolve_non_overlapping_layout(&items, Some(active), None, None, workspace)
                    );
                    let stable: Vec<_> = result.iter().copied().map(expanded).collect();
                    assert_eq!(
                        result,
                        resolve_non_overlapping_layout(
                            &stable,
                            Some(active),
                            None,
                            None,
                            workspace
                        )
                    );
                }
            }
        }
    }

    #[test]
    fn over_capacity_fallback_preserves_all_partitions_and_existing_minimum_bounds() {
        let workspace = Rect::new(0.0, 0.0, 360.0, 240.0);
        let items = [expanded(workspace); 4];
        let rects = resolve_non_overlapping_layout(&items, None, None, None, workspace);
        assert_eq!(rects.len(), items.len());
        assert!(has_overlap(&rects)); // Documented default-slot capacity boundary.
        for r in rects {
            assert!(r.width() >= MIN_PART_W && r.height() >= MIN_PART_H);
            assert!(r.left >= 0.0 && r.top >= 0.0 && r.right <= 360.0 && r.bottom <= 240.0);
        }
    }

    #[test]
    fn zones_1024_at_max_ratio_do_not_overlap() {
        assert_zones(1024.0, 0.85);
    }
    #[test]
    fn zones_1280_at_max_ratio_do_not_overlap() {
        assert_zones(1280.0, 0.85);
    }
    #[test]
    fn zones_1366_at_max_ratio_do_not_overlap() {
        assert_zones(1366.0, 0.85);
    }
    #[test]
    fn zones_1920_at_max_ratio_do_not_overlap() {
        assert_zones(1920.0, 0.85);
    }
    #[test]
    fn zones_1920_at_min_ratio_do_not_overlap() {
        assert_zones(1920.0, 0.20);
    }
    #[test]
    fn zones_2560_at_min_ratio_do_not_overlap() {
        assert_zones(2560.0, 0.20);
    }

    #[test]
    fn short_monitor_bounds_calendar_height() {
        let z = DesktopZones::compute(1024.0, 420.0, 0.68);
        assert_eq!(z.calendar_month.bottom, 326.0);
        assert_eq!(z.countdown_collapsed.height(), COLLAPSED_H);
        assert_eq!(z.countdown_collapsed.bottom, 388.0);
        assert_eq!(z.countdown_expanded.bottom, 388.0);
        assert_eq!(z.calendar_year.bottom, 388.0);
    }

    #[test]
    fn initial_one_and_two_cards_use_full_height_equal_columns() {
        let workspace = Rect::new(32.0, 32.0, 632.0, 832.0);
        assert_eq!(
            compute_default_partitions(1, workspace),
            vec![Rect::new(0.0, 0.0, 600.0, 800.0)]
        );
        assert_eq!(
            compute_default_partitions(2, workspace),
            vec![
                Rect::new(0.0, 0.0, 292.0, 800.0),
                Rect::new(308.0, 0.0, 600.0, 800.0),
            ]
        );
    }

    #[test]
    fn initial_three_cards_stack_when_columns_would_be_narrow() {
        let workspace = Rect::new(32.0, 32.0, 632.0, 832.0);
        assert_eq!(
            compute_default_partitions(3, workspace),
            vec![
                Rect::new(0.0, 0.0, 600.0, 256.0),
                Rect::new(0.0, 272.0, 600.0, 528.0),
                Rect::new(0.0, 544.0, 600.0, 800.0),
            ]
        );
        let wide = Rect::new(32.0, 32.0, 964.0, 832.0);
        assert_eq!(
            compute_default_partitions(3, wide),
            vec![
                Rect::new(0.0, 0.0, 300.0, 800.0),
                Rect::new(316.0, 0.0, 616.0, 800.0),
                Rect::new(632.0, 0.0, 932.0, 800.0),
            ]
        );
    }

    #[test]
    fn many_initial_cards_stay_reachable_with_minimum_dimensions() {
        let workspace = Rect::new(32.0, 32.0, 632.0, 432.0);
        for r in compute_default_partitions(30, workspace) {
            assert!(r.width() >= MIN_PART_W && r.height() >= MIN_PART_H);
            assert!(r.left >= 0.0 && r.top >= 0.0);
            assert!(r.right <= 600.0 && r.bottom <= 400.0);
        }
    }

    #[test]
    fn initial_cards_are_local_and_do_not_overlap() {
        let workspace = Rect::new(32.0, 32.0, 1112.0, 832.0);
        let cards = compute_default_partitions(6, workspace);
        assert_eq!(cards.len(), 6);
        for (i, card) in cards.iter().enumerate() {
            assert!(card.left >= 0.0 && card.top >= 0.0);
            assert!(card.right <= workspace.width() && card.bottom <= workspace.height());
            for other in &cards[i + 1..] {
                assert!(!overlaps_with_gap(*card, *other, 0.0));
            }
        }
        assert!(compute_default_partitions(0, workspace).is_empty());
    }

    #[test]
    fn open_slot_preserves_gap_without_using_workspace_origin() {
        let workspace = Rect::new(500.0, 300.0, 1200.0, 900.0);
        let first = find_open_slot(&[], workspace);
        let second = find_open_slot(&[first], workspace);
        assert_eq!(first.left, 0.0);
        assert_eq!(first.width(), 260.0);
        assert_eq!(first.height(), 240.0);
        assert!(!overlaps_with_gap(first, second, PART_GAP));
        assert!(second.right <= workspace.width());
    }

    #[test]
    fn clamp_bounds_and_collapsed_height() {
        let workspace = Rect::new(32.0, 32.0, 632.0, 432.0);
        let r =
            clamp_partition_to_workspace(Rect::new(-100.0, 380.0, 900.0, 800.0), workspace, false);
        assert_eq!(r, Rect::new(0.0, 0.0, 600.0, 400.0));
        let r =
            clamp_partition_to_workspace(Rect::new(580.0, 390.0, 800.0, 600.0), workspace, true);
        assert_eq!(r.height(), COLLAPSED_H);
        assert_eq!(r.bottom, 400.0);
    }

    #[test]
    fn collapsed_cards_resize_only_horizontally() {
        assert_eq!(
            hit_resize_edge(2.0, 2.0, 300.0, COLLAPSED_H, 6.0, true),
            Some(ResizeEdge::W)
        );
        assert_eq!(
            hit_resize_edge(150.0, 2.0, 300.0, COLLAPSED_H, 6.0, true),
            None
        );
        let workspace = Rect::new(0.0, 0.0, 800.0, 600.0);
        let r = apply_resize(
            Rect::new(10.0, 20.0, 310.0, 66.0),
            ResizeEdge::SE,
            40.0,
            100.0,
            workspace,
            true,
        );
        assert_eq!(r, Rect::new(10.0, 20.0, 350.0, 66.0));
    }

    #[test]
    fn resize_corners_take_precedence_and_shared_edges_are_half_open() {
        assert_eq!(
            hit_resize_edge(2.0, 2.0, 300.0, 200.0, 6.0, false),
            Some(ResizeEdge::NW)
        );
        assert_eq!(
            hit_resize_edge(298.0, 198.0, 300.0, 200.0, 6.0, false),
            Some(ResizeEdge::SE)
        );
        assert_eq!(
            hit_resize_edge(300.0, 100.0, 300.0, 200.0, 6.0, false),
            None
        );
        assert_eq!(
            hit_resize_edge(150.0, 100.0, 300.0, 200.0, 6.0, false),
            None
        );
    }

    #[test]
    fn resizing_preserves_opposite_anchor_and_minimum_size() {
        let workspace = Rect::new(32.0, 32.0, 832.0, 632.0);
        let origin = Rect::new(100.0, 100.0, 400.0, 340.0);
        let small = apply_resize(origin, ResizeEdge::NW, 500.0, 500.0, workspace, false);
        assert_eq!(small.right, origin.right);
        assert_eq!(small.bottom, origin.bottom);
        assert_eq!(small.width(), MIN_PART_W);
        assert_eq!(small.height(), MIN_PART_H);
        let large = apply_resize(origin, ResizeEdge::SE, 1000.0, 1000.0, workspace, false);
        assert_eq!(large, Rect::new(100.0, 100.0, 800.0, 600.0));
    }

    #[test]
    fn snapping_aligns_workspace_and_sibling_gap() {
        let workspace = Rect::new(32.0, 32.0, 832.0, 632.0);
        let sibling = Rect::new(0.0, 0.0, 240.0, 200.0);
        let r = snap_partition_rect(
            Rect::new(261.0, 5.0, 501.0, 205.0),
            &[sibling],
            workspace,
            false,
        );
        assert_eq!(r.left, sibling.right + PART_GAP);
        assert_eq!(r.top, 0.0);
        let r = snap_partition_rect(Rect::new(4.0, 301.0, 244.0, 501.0), &[], workspace, false);
        assert_eq!(r.left, 0.0);
        assert_eq!(r.top, 304.0);
    }

    #[test]
    fn grid_snapping_rounds_position_and_size_before_sibling_alignment() {
        let workspace = Rect::new(0.0, 0.0, 800.0, 600.0);
        let r = snap_partition_rect(Rect::new(101.0, 103.0, 342.0, 305.0), &[], workspace, false);
        assert_eq!(r, Rect::new(104.0, 104.0, 344.0, 304.0));
        let sibling = Rect::new(3.0, 101.0, 238.0, 302.0);
        let r = snap_partition_rect(
            Rect::new(262.0, 103.0, 502.0, 303.0),
            &[sibling],
            workspace,
            false,
        );
        assert_eq!(r.left, 254.0); // ten DIP difference after 8-DIP grid rounding.
        assert_eq!(r.top, 102.0);
    }

    #[test]
    fn grid_has_distributed_cells_and_accurate_overflow() {
        let grid = icon_grid_metrics(Rect::new(6.0, 52.0, 258.0, 252.0), 10);
        assert_eq!(grid.cols, 3);
        assert_eq!(grid.cell_w, 84.0);
        assert_eq!(grid.cell_h, 92.0);
        assert_eq!(grid.content_h, 368.0);
        assert_eq!(grid.max_scroll, 168.0);
        assert_eq!(
            icon_grid_metrics(Rect::new(0.0, 0.0, 280.0, 200.0), 3).cell_w,
            280.0 / 3.0
        );
        assert_eq!(
            icon_grid_metrics(Rect::new(0.0, 0.0, 20.0, 100.0), 0).cols,
            1
        );
    }

    #[test]
    fn scrollbar_drag_maps_both_endpoints_and_middle() {
        let track = Rect::new(0.0, 50.0, 4.0, 250.0);
        let start = scrollbar_thumb(track, 0.0, 200.0, 1000.0).unwrap();
        let end = scrollbar_thumb(track, 800.0, 200.0, 1000.0).unwrap();
        let middle = scrollbar_thumb(track, 400.0, 200.0, 1000.0).unwrap();
        assert_eq!(start.top, track.top);
        assert_eq!(end.bottom, track.bottom);
        assert_eq!(
            scroll_from_thumb_y(track, middle.height(), middle.top, 800.0),
            400.0
        );
        assert_eq!(
            scroll_from_thumb_y(track, start.height(), -1000.0, 800.0),
            0.0
        );
        assert_eq!(
            scroll_from_thumb_y(track, end.height(), 1000.0, 800.0),
            800.0
        );
    }

    #[test]
    fn scrollbars_hide_without_overflow_and_have_minimum_thumb() {
        let track = Rect::new(0.0, 0.0, 4.0, 200.0);
        assert!(scrollbar_thumb(track, 0.0, 200.0, 100.0).is_none());
        assert!(scrollbar_thumb(track, 0.0, 0.0, 1000.0).is_none());
        assert_eq!(
            scrollbar_thumb(track, 0.0, 200.0, 100000.0)
                .unwrap()
                .height(),
            28.0
        );
        assert_eq!(scroll_from_thumb_y(track, 200.0, 0.0, 800.0), 0.0);
    }

    #[test]
    fn memo_prefers_below_and_supports_negative_monitor_coordinates() {
        let work = Rect::new(-1920.0, -100.0, 0.0, 980.0);
        let cal = Rect::new(-460.0, -68.0, -32.0, 336.0);
        assert_eq!(
            compute_memo_rect(cal, None, work, cal.width(), 320.0),
            Rect::new(-460.0, 348.0, -32.0, 668.0)
        );
        let low_cal = Rect::new(-460.0, 700.0, -32.0, 900.0);
        let memo = compute_memo_rect(low_cal, None, work, low_cal.width(), 320.0);
        assert_eq!(memo.left, -900.0);
        assert_eq!(memo.top, 660.0);
        assert_eq!(memo.bottom, 980.0);
    }

    #[test]
    fn countdown_zones_and_custom_memo_size_avoid_occupied_space() {
        let zones = DesktopZones::compute(1920.0, 1080.0, 0.68);
        assert_eq!(zones.countdown_collapsed.height(), COLLAPSED_H);
        assert_eq!(
            zones.countdown_collapsed.top,
            zones.calendar_month.bottom + PART_GAP
        );
        assert_eq!(zones.countdown_expanded.bottom, 1048.0);
        let work = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        let below = compute_memo_rect(
            zones.calendar_month,
            Some(zones.countdown_collapsed),
            work,
            500.0,
            300.0,
        );
        assert_eq!(below.width(), 500.0);
        assert!(below.top > zones.countdown_collapsed.bottom);
        let beside = compute_memo_rect(
            zones.calendar_month,
            Some(zones.countdown_expanded),
            work,
            500.0,
            300.0,
        );
        assert!(beside.right < zones.calendar_month.left);
        assert_eq!(beside.height(), 300.0);
    }

    #[test]
    fn oversized_memo_stays_in_work_area() {
        let work = Rect::new(100.0, 200.0, 600.0, 500.0);
        let memo = compute_memo_rect(
            Rect::new(550.0, 220.0, 1000.0, 450.0),
            None,
            work,
            900.0,
            2000.0,
        );
        assert_eq!(memo.top, 200.0);
        assert_eq!(memo.bottom, 500.0);
        assert!(memo.right <= 600.0);
        assert!(memo.left >= work.left);
    }
}

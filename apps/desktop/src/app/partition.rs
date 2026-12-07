use super::*;

const HEADER_H: f32 = 44.0;
const RESIZE_EDGE: f32 = 6.0;
const DRAG_THRESHOLD: f32 = 4.0;
const SCROLL_STEP: f32 = 48.0;
const MAX_SHELL_ICONS: usize = 256;

#[derive(Default)]
pub(super) struct PartitionUiState {
    pub(super) scroll_y: f32,
    header_alpha: f32,
    header_hovered: bool,
    scroll_alpha: f32,
    scrollbar_hovered: bool,
    last_scroll: Option<Instant>,
    last_tick: Option<Instant>,
}

pub(super) struct PartitionDrag {
    hwnd: HWND,
    pid: i64,
    start: (f32, f32),
    mode: PartitionDragMode,
}

enum PartitionDragMode {
    Layout {
        baseline: Vec<(i64, Partition, R)>,
        active_index: usize,
        resolved: Vec<(i64, R)>,
        edge: Option<layout::ResizeEdge>,
    },
    Scrollbar {
        grab_y: f32,
    },
    Control(Action),
    Files {
        anchor: String,
        items: Vec<host::ShellItem>,
        moved: bool,
        drop: Option<(i64, usize)>,
        collapse_on_click: bool,
    },
    Marquee {
        anchor: (f32, f32),
        point: (f32, f32),
        baseline: HashSet<String>,
    },
}

fn content_rect(w: f32, h: f32) -> R {
    let pad = layout::CARD_SHADOW_PAD;
    rect(
        pad + 10.0,
        pad + HEADER_H + 4.0,
        (w - pad - 10.0).max(pad + 10.0),
        (h - pad - 10.0).max(pad + HEADER_H + 4.0),
    )
}

fn grid_left(viewport: R, grid: layout::GridMetrics) -> f32 {
    viewport.left + ((viewport.width() - grid.cols as f32 * grid.cell_w) / 2.0).max(0.0)
}

fn item_rect(viewport: R, grid: layout::GridMetrics, index: usize, scroll_y: f32) -> R {
    let left = grid_left(viewport, grid) + (index % grid.cols) as f32 * grid.cell_w;
    let top = viewport.top + (index / grid.cols) as f32 * grid.cell_h - scroll_y;
    rect(
        left + 3.0,
        top + 2.0,
        left + grid.cell_w - 3.0,
        top + grid.cell_h - 2.0,
    )
}

fn intersect(a: R, b: R) -> R {
    rect(
        a.left.max(b.left),
        a.top.max(b.top),
        a.right.min(b.right),
        a.bottom.min(b.bottom),
    )
}

fn overlaps(a: R, b: R) -> bool {
    a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top
}

fn selection_rect(anchor: (f32, f32), point: (f32, f32)) -> R {
    rect(
        anchor.0.min(point.0),
        anchor.1.min(point.1),
        anchor.0.max(point.0),
        anchor.1.max(point.1),
    )
}

pub(super) fn local_partition_rect(partition: &Partition) -> R {
    rect(
        partition.x,
        partition.y,
        partition.x + partition.width,
        partition.y
            + if partition.collapsed {
                layout::COLLAPSED_H
            } else {
                partition.height
            },
    )
}

pub(super) fn apply_rect(partition: &mut Partition, bounds: R) {
    partition.x = bounds.left;
    partition.y = bounds.top;
    partition.width = bounds.width();
    if !partition.collapsed {
        partition.height = bounds.height();
    }
}

fn layout_drag_mode(
    partitions: &[Partition],
    pid: i64,
    edge: Option<layout::ResizeEdge>,
) -> Option<PartitionDragMode> {
    let baseline = partitions
        .iter()
        .filter(|partition| !partition.hidden)
        .map(|partition| {
            (
                partition.id,
                partition.clone(),
                local_partition_rect(partition),
            )
        })
        .collect::<Vec<_>>();
    let active_index = baseline.iter().position(|(id, _, _)| *id == pid)?;
    let resolved = baseline
        .iter()
        .map(|(id, _, bounds)| (*id, *bounds))
        .collect();
    Some(PartitionDragMode::Layout {
        baseline,
        active_index,
        resolved,
        edge,
    })
}

/// Resolve by stable ID; `None` restores all original rectangles without applying a solver again.
fn partitions_at_layout(
    baseline: &[(i64, Partition, R)],
    resolved: Option<&[(i64, R)]>,
) -> Vec<Partition> {
    baseline
        .iter()
        .map(|(id, partition, origin)| {
            let bounds = resolved
                .and_then(|resolved| resolved.iter().find(|(resolved_id, _)| resolved_id == id))
                .map_or(*origin, |(_, bounds)| *bounds);
            let mut partition = partition.clone();
            apply_rect(&mut partition, bounds);
            partition
        })
        .collect()
}

fn resolve_drag_layout(
    baseline: &[(i64, Partition, R)],
    active_index: usize,
    edge: Option<layout::ResizeEdge>,
    dx: f32,
    dy: f32,
    workspace: R,
) -> Vec<(i64, R)> {
    let origins = baseline
        .iter()
        .map(|(_, _, bounds)| *bounds)
        .collect::<Vec<_>>();
    let mut boxes = baseline
        .iter()
        .map(|(_, partition, bounds)| layout::PartitionBox {
            rect: *bounds,
            collapsed: partition.collapsed,
        })
        .collect::<Vec<_>>();
    if let Some((_, partition, origin)) = baseline.get(active_index) {
        boxes[active_index].rect = if let Some(edge) = edge {
            layout::apply_resize(*origin, edge, dx, dy, workspace, partition.collapsed)
        } else {
            let siblings = origins
                .iter()
                .enumerate()
                .filter_map(|(index, bounds)| (index != active_index).then_some(*bounds))
                .collect::<Vec<_>>();
            layout::snap_partition_rect(
                rect(
                    origin.left + dx,
                    origin.top + dy,
                    origin.right + dx,
                    origin.bottom + dy,
                ),
                &siblings,
                workspace,
                partition.collapsed,
            )
        };
    }
    let bounds = layout::resolve_non_overlapping_layout(
        &boxes,
        Some(active_index),
        edge,
        Some(&origins),
        workspace,
    );
    baseline
        .iter()
        .enumerate()
        .map(|(index, (id, _, origin))| (*id, bounds.get(index).copied().unwrap_or(*origin)))
        .collect()
}

fn resize_cursor(edge: layout::ResizeEdge) -> CursorKind {
    use layout::ResizeEdge::*;
    match edge {
        N | S => CursorKind::SizeNS,
        E | W => CursorKind::SizeWE,
        NW | SE => CursorKind::SizeNWSE,
        NE | SW => CursorKind::SizeNESW,
    }
}

impl App {
    pub(super) fn draw_partition(
        &mut self,
        c: &mut Canvas,
        i: usize,
        pid: i64,
        w: f32,
        h: f32,
    ) -> Result<()> {
        let Some(partition) = self.partitions_cache.iter().find(|p| p.id == pid).cloned() else {
            return Ok(());
        };
        let theme = self.theme();
        let hwnd = self.panes[i].hwnd;
        self.draw_frosted(c, hwnd, w, h);
        let pad = layout::CARD_SHADOW_PAD;
        let card = rect(pad, pad, w - pad, h - pad);
        let count = self.files.get(&pid).map_or(0, Vec::len);
        let state = self.partition_ui.entry(pid).or_default();
        let controls_alpha = state.header_alpha;
        let controls_visible = controls_alpha > 0.15 || state.header_hovered;
        let title_right = (card.right - 100.0).max(card.left + 54.0);
        c.text_styled(
            &partition.title,
            rect(card.left + 18.0, card.top, title_right, card.top + HEADER_H),
            TextStyle {
                size: 18.0,
                weight: FontWeight::SemiBold,
                valign: VAlign::Center,
                ..TextStyle::default()
            },
            theme.ink,
        );
        let collapse = rect(
            card.right - 66.0,
            card.top + 8.0,
            card.right - 38.0,
            card.top + 36.0,
        );
        let menu = rect(
            card.right - 36.0,
            card.top + 8.0,
            card.right - 8.0,
            card.top + 36.0,
        );
        c.text_styled(
            &count.to_string(),
            rect(
                card.right - 102.0,
                card.top,
                card.right - 72.0,
                card.top + HEADER_H,
            ),
            TextStyle {
                size: 12.0,
                align: TextAlign::Right,
                valign: VAlign::Center,
                ..TextStyle::default()
            },
            alpha(theme.muted, controls_alpha),
        );
        for (bounds, action, glyph) in [
            (
                collapse,
                Action::PartitionCollapse(pid),
                if partition.collapsed {
                    Glyph::ChevronDown
                } else {
                    Glyph::ChevronUp
                },
            ),
            (menu, Action::PartitionMenu(pid), Glyph::MoreDots),
        ] {
            let hovered = self.panes[i].hovered.as_ref() == Some(&action);
            let focused = self.panes[i].focused.as_ref() == Some(&action);
            let pressed = self.partition_drag.as_ref().is_some_and(|drag| matches!(&drag.mode, PartitionDragMode::Control(pressed) if pressed == &action));
            if hovered || pressed {
                c.round_rect(
                    bounds,
                    7.0,
                    alpha(theme.hover_fill, if pressed { 0.16 } else { 0.09 }),
                );
            }
            if focused {
                c.stroke_round_rect(bounds, 7.0, 1.0, theme.accent_border);
            }
            c.glyph(
                glyph,
                bounds.inset(6.0),
                alpha(
                    theme.muted,
                    if hovered || focused || pressed {
                        1.0
                    } else {
                        controls_alpha
                    },
                ),
                1.5,
            );
            if controls_visible {
                self.panes[i].hits.push(Hit {
                    rect: bounds,
                    action,
                });
            }
        }
        if partition.collapsed {
            return Ok(());
        }
        c.line(
            card.left + 12.0,
            card.top + HEADER_H,
            card.right - 12.0,
            card.top + HEADER_H,
            1.0,
            theme.divider,
        );
        let viewport = content_rect(w, h);
        let grid = layout::icon_grid_metrics(viewport, count);
        let state = self.partition_ui.entry(pid).or_default();
        state.scroll_y = state.scroll_y.clamp(0.0, grid.max_scroll);
        let scroll_y = state.scroll_y;
        let scroll_alpha = state.scroll_alpha;
        let scrollbar_hovered = state.scrollbar_hovered;
        if count == 0 {
            c.glyph(
                if partition.kind == PartitionKind::Folder {
                    Glyph::Folder
                } else {
                    Glyph::Grid4
                },
                rect(
                    viewport.left + viewport.width() / 2.0 - 15.0,
                    viewport.top + 14.0,
                    viewport.left + viewport.width() / 2.0 + 15.0,
                    viewport.top + 44.0,
                ),
                theme.dimmed,
                1.5,
            );
            c.text_styled(
                "拖入文件以整理",
                rect(
                    viewport.left + 4.0,
                    viewport.top + 52.0,
                    viewport.right - 4.0,
                    viewport.top + 76.0,
                ),
                TextStyle {
                    size: 12.0,
                    align: TextAlign::Center,
                    ..TextStyle::default()
                },
                theme.muted,
            );
        }
        c.push_clip(viewport);
        let first_row = (scroll_y / grid.cell_h).floor() as usize;
        let last_row = ((scroll_y + viewport.height()) / grid.cell_h).ceil() as usize;
        let start = first_row.saturating_mul(grid.cols).min(count);
        let end = last_row.saturating_mul(grid.cols).min(count);
        let visible_items = self
            .files
            .get(&pid)
            .and_then(|items| items.get(start..end))
            .unwrap_or_default()
            .to_vec();
        for (offset, item) in visible_items.iter().enumerate() {
            let index = start + offset;
            let cell = item_rect(viewport, grid, index, scroll_y);
            let selected = self.selected.contains(&item.parsing_name);
            let hovered = self.panes[i].hovered == Some(Action::File(pid, index));
            let focused = self.panes[i].focused == Some(Action::File(pid, index));
            if selected || hovered {
                c.round_rect(
                    cell,
                    8.0,
                    if selected {
                        theme.selected_fill
                    } else {
                        theme.hover_fill
                    },
                );
            }
            if selected || focused {
                c.stroke_round_rect(
                    cell.inset(0.5),
                    8.0,
                    1.0,
                    if focused {
                        theme.accent
                    } else {
                        theme.selected_border
                    },
                );
            }
            if !self.icons.contains_key(&item.parsing_name) {
                if self.icons.len() >= MAX_SHELL_ICONS {
                    c.clear_icon_cache();
                    self.clear_icons();
                }
                if let Ok(icon) = host::shell_icon(item, (44.0 * self.dpi).round() as u32) {
                    self.icons.insert(item.parsing_name.clone(), icon);
                }
            }
            let center = (cell.left + cell.right) / 2.0;
            let icon = rect(
                center - 22.0,
                cell.top + 6.0,
                center + 22.0,
                cell.top + 50.0,
            );
            if let Some(shell_icon) = self.icons.get(&item.parsing_name) {
                c.icon(shell_icon.handle(), icon);
            } else {
                c.glyph(Glyph::Folder, icon.inset(4.0), theme.muted, 1.5);
            }
            c.text_styled(
                &item.display_name,
                rect(
                    cell.left + 2.0,
                    cell.top + 55.0,
                    cell.right - 2.0,
                    (cell.top + 87.0).min(cell.bottom),
                ),
                TextStyle {
                    size: 11.5,
                    align: TextAlign::Center,
                    wrap: true,
                    ..TextStyle::default()
                },
                theme.ink,
            );
            self.panes[i].hits.push(Hit {
                rect: intersect(cell, viewport),
                action: Action::File(pid, index),
            });
        }
        if let Some(drag) = &self.partition_drag {
            match &drag.mode {
                PartitionDragMode::Marquee { anchor, point, .. } if drag.pid == pid => {
                    let area = selection_rect(*anchor, *point);
                    let area = rect(
                        area.left,
                        area.top - scroll_y,
                        area.right,
                        area.bottom - scroll_y,
                    );
                    c.round_rect(area, 2.0, theme.accent_soft);
                    c.stroke_round_rect(area, 2.0, 1.0, theme.selected_border);
                }
                PartitionDragMode::Files {
                    moved: true,
                    drop: Some((target, insertion)),
                    ..
                } if *target == pid && partition.kind == PartitionKind::Virtual => {
                    let insertion = (*insertion).min(count);
                    let (column, row) = if insertion > 0 && insertion % grid.cols == 0 {
                        (grid.cols, insertion / grid.cols - 1)
                    } else {
                        (insertion % grid.cols, insertion / grid.cols)
                    };
                    let x = grid_left(viewport, grid) + column as f32 * grid.cell_w;
                    let top = viewport.top + row as f32 * grid.cell_h - scroll_y + 6.0;
                    c.round_rect(
                        rect(x - 1.5, top, x + 1.5, top + grid.cell_h - 12.0),
                        1.5,
                        theme.accent,
                    );
                    c.fill_circle(x, top, 3.0, theme.accent);
                    c.fill_circle(x, top + grid.cell_h - 12.0, 3.0, theme.accent);
                }
                _ => {}
            }
        }
        c.pop_clip();
        let _ = widgets::draw_scrollbar(
            c,
            &theme,
            Self::partition_scroll_track(viewport),
            grid.content_h,
            scroll_y,
            scrollbar_hovered,
            scroll_alpha,
        );
        if self.partition_drag.as_ref().is_some_and(|drag| matches!(&drag.mode, PartitionDragMode::Files { moved: true, drop: Some((target, _)), .. } if *target == pid && drag.pid != pid)) {
            c.stroke_round_rect(card.inset(1.5), 12.0, 2.0, theme.accent);
        }
        Ok(())
    }

    fn partition_geometry(&self, hwnd: HWND, pid: i64) -> (R, layout::GridMetrics) {
        let bounds = client(hwnd);
        let viewport = content_rect(
            (bounds.right - bounds.left) as f32 / self.dpi,
            (bounds.bottom - bounds.top) as f32 / self.dpi,
        );
        let grid = layout::icon_grid_metrics(viewport, self.files.get(&pid).map_or(0, Vec::len));
        (viewport, grid)
    }

    fn partition_scroll_track(viewport: R) -> R {
        rect(
            viewport.right - 4.0,
            viewport.top,
            viewport.right,
            viewport.bottom,
        )
    }

    fn wake_partition_scroll(&mut self, pid: i64) {
        let state = self.partition_ui.entry(pid).or_default();
        state.last_scroll = Some(Instant::now());
        state.scroll_alpha = 1.0;
        self.ensure_ui_timer();
    }

    fn partition_id(&self, hwnd: HWND) -> Option<i64> {
        self.panes
            .iter()
            .find(|pane| pane.hwnd == hwnd && pane.kind >= PART)
            .map(|pane| pane.kind as i64 - PART as i64)
    }

    pub(super) fn partition_down(
        &mut self,
        hwnd: HWND,
        x: f32,
        y: f32,
        double: bool,
    ) -> Result<()> {
        self.cancel_partition_drag();
        let Some(i) = self.pane_index(hwnd) else {
            return Ok(());
        };
        let Some(pid) = self.partition_id(hwnd) else {
            return Ok(());
        };
        let Some(partition) = self.partitions_cache.iter().find(|p| p.id == pid).cloned() else {
            return Ok(());
        };
        let bounds = client(hwnd);
        let w = (bounds.right - bounds.left) as f32 / self.dpi;
        let h = (bounds.bottom - bounds.top) as f32 / self.dpi;
        let mut screen = POINT::default();
        unsafe {
            GetCursorPos(&mut screen)?;
        }
        let start = (screen.x as f32 / self.dpi, screen.y as f32 / self.dpi);
        let action = self.panes[i]
            .hits
            .iter()
            .find(|hit| contains(hit.rect, x, y))
            .map(|hit| hit.action.clone());
        self.panes[i].focused = action.clone();
        let pad = layout::CARD_SHADOW_PAD;
        let edge = if self.config.layout_locked {
            None
        } else {
            layout::hit_resize_edge(
                x - pad,
                y - pad,
                w - pad * 2.0,
                h - pad * 2.0,
                RESIZE_EDGE,
                partition.collapsed,
            )
        };
        let mode = if let Some(edge) = edge {
            layout_drag_mode(&self.partitions_cache, pid, Some(edge))
        } else if matches!(
            &action,
            Some(Action::PartitionMenu(_) | Action::PartitionCollapse(_))
        ) {
            Some(PartitionDragMode::Control(action.unwrap()))
        } else if y >= pad && y < pad + HEADER_H && x >= pad && x < w - pad {
            if double {
                self.toggle_partition(pid)?;
                None
            } else if !self.config.layout_locked {
                layout_drag_mode(&self.partitions_cache, pid, None)
            } else {
                None
            }
        } else if partition.collapsed {
            None
        } else {
            let (viewport, grid) = self.partition_geometry(hwnd, pid);
            let scroll_y = self.partition_ui.entry(pid).or_default().scroll_y;
            let track = Self::partition_scroll_track(viewport);
            let thumb = layout::scrollbar_thumb(track, scroll_y, grid.viewport_h, grid.content_h);
            if grid.max_scroll > 0.0
                && x >= track.left - 6.0
                && x <= track.right + 6.0
                && y >= track.top
                && y <= track.bottom
            {
                let thumb = thumb.unwrap();
                let grab_y = if contains(thumb, x.clamp(track.left, track.right - 0.1), y) {
                    y - thumb.top
                } else {
                    thumb.height() / 2.0
                };
                if y < thumb.top || y >= thumb.bottom {
                    self.partition_ui.entry(pid).or_default().scroll_y =
                        layout::scroll_from_thumb_y(
                            track,
                            thumb.height(),
                            y - grab_y,
                            grid.max_scroll,
                        );
                }
                self.wake_partition_scroll(pid);
                Some(PartitionDragMode::Scrollbar { grab_y })
            } else if let Some(Action::File(_, index)) = action {
                let Some(item) = self
                    .files
                    .get(&pid)
                    .and_then(|items| items.get(index))
                    .cloned()
                else {
                    return Ok(());
                };
                if double {
                    hr(host::shell_open(&item))?;
                    None
                } else {
                    let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) < 0 };
                    let already_selected = self.selected.contains(&item.parsing_name);
                    if ctrl && already_selected {
                        self.selected.remove(&item.parsing_name);
                        None
                    } else {
                        if !ctrl && !already_selected {
                            self.selected.clear();
                        }
                        self.selected.insert(item.parsing_name.clone());
                        let items = self
                            .files
                            .get(&pid)
                            .into_iter()
                            .flatten()
                            .filter(|item| self.selected.contains(&item.parsing_name))
                            .cloned()
                            .collect();
                        Some(PartitionDragMode::Files {
                            anchor: item.parsing_name,
                            items,
                            moved: false,
                            drop: None,
                            collapse_on_click: !ctrl && already_selected,
                        })
                    }
                }
            } else if contains(viewport, x, y) {
                let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) < 0 };
                if !ctrl {
                    self.selected.clear();
                }
                Some(PartitionDragMode::Marquee {
                    anchor: (x, y + scroll_y),
                    point: (x, y + scroll_y),
                    baseline: self.selected.clone(),
                })
            } else {
                None
            }
        };
        let global_redraw = matches!(
            &mode,
            Some(PartitionDragMode::Layout { .. } | PartitionDragMode::Files { .. })
        );
        self.partition_drag = mode.map(|mode| PartitionDrag {
            hwnd,
            pid,
            start,
            mode,
        });
        if global_redraw {
            self.invalidate();
        } else {
            self.invalidate_hwnd(hwnd);
        }
        Ok(())
    }

    pub(super) fn partition_move(&mut self, hwnd: HWND, x: f32, y: f32) -> Result<()> {
        if let Some(i) = self.pane_index(hwnd) {
            self.panes[i].mouse = (x, y);
            self.panes[i].hovered = self.panes[i]
                .hits
                .iter()
                .find(|hit| contains(hit.rect, x, y))
                .map(|hit| hit.action.clone());
            if let Some(pid) = self.partition_id(hwnd) {
                let bounds = client(hwnd);
                let w = (bounds.right - bounds.left) as f32 / self.dpi;
                let header = contains(
                    rect(
                        layout::CARD_SHADOW_PAD,
                        layout::CARD_SHADOW_PAD,
                        w - layout::CARD_SHADOW_PAD,
                        layout::CARD_SHADOW_PAD + HEADER_H,
                    ),
                    x,
                    y,
                );
                let state = self.partition_ui.entry(pid).or_default();
                if state.header_hovered != header {
                    state.header_hovered = header;
                    state.last_tick = Some(Instant::now());
                    self.ensure_ui_timer();
                }
                let (viewport, grid) = self.partition_geometry(hwnd, pid);
                let state = self.partition_ui.entry(pid).or_default();
                let track = Self::partition_scroll_track(viewport);
                let scrollbar_hovered = grid.max_scroll > 0.0
                    && contains(
                        rect(track.left - 6.0, track.top, track.right + 6.0, track.bottom),
                        x,
                        y,
                    );
                if state.scrollbar_hovered != scrollbar_hovered {
                    state.scrollbar_hovered = scrollbar_hovered;
                    if scrollbar_hovered {
                        self.wake_partition_scroll(pid);
                    } else if state.scroll_alpha > 0.0 {
                        state.last_scroll = Some(Instant::now());
                        state.last_tick = Some(Instant::now());
                        self.ensure_ui_timer();
                    }
                }
            }
        }
        let Some(mut drag) = self.partition_drag.take() else {
            self.invalidate_hwnd(hwnd);
            return Ok(());
        };
        let global_redraw = matches!(
            &drag.mode,
            PartitionDragMode::Layout { .. } | PartitionDragMode::Files { .. }
        );
        let drag_hwnd = drag.hwnd;
        let result = self.track_partition_drag(&mut drag);
        if self.pending_export.is_none() {
            self.partition_drag = Some(drag);
        }
        if global_redraw {
            self.invalidate();
        } else {
            self.invalidate_hwnd(drag_hwnd);
        }
        result
    }

    fn track_partition_drag(&mut self, drag: &mut PartitionDrag) -> Result<()> {
        let mut cursor = POINT::default();
        unsafe {
            GetCursorPos(&mut cursor)?;
        }
        let current = (cursor.x as f32 / self.dpi, cursor.y as f32 / self.dpi);
        let dx = current.0 - drag.start.0;
        let dy = current.1 - drag.start.1;
        let mut local = cursor;
        unsafe {
            let _ = ScreenToClient(drag.hwnd, &mut local);
        }
        let (x, y) = (local.x as f32 / self.dpi, local.y as f32 / self.dpi);
        match &mut drag.mode {
            PartitionDragMode::Layout {
                baseline,
                active_index,
                resolved,
                edge,
            } => {
                if self.config.layout_locked {
                    return Ok(());
                }
                let next =
                    resolve_drag_layout(baseline, *active_index, *edge, dx, dy, self.workspace());
                let previous = std::mem::replace(resolved, next);
                for partition in partitions_at_layout(baseline, Some(resolved)) {
                    let bounds = local_partition_rect(&partition);
                    if previous
                        .iter()
                        .any(|(id, previous)| *id == partition.id && *previous == bounds)
                    {
                        continue;
                    }
                    if let Some(hwnd) = self.window(PART + partition.id as isize) {
                        self.reposition_pane(hwnd, self.partition_screen_rect(&partition))?;
                    }
                }
            }
            PartitionDragMode::Scrollbar { grab_y } => {
                let (viewport, grid) = self.partition_geometry(drag.hwnd, drag.pid);
                let track = Self::partition_scroll_track(viewport);
                let state = self.partition_ui.entry(drag.pid).or_default();
                if let Some(thumb) =
                    layout::scrollbar_thumb(track, state.scroll_y, grid.viewport_h, grid.content_h)
                {
                    state.scroll_y = layout::scroll_from_thumb_y(
                        track,
                        thumb.height(),
                        y - *grab_y,
                        grid.max_scroll,
                    );
                }
                self.wake_partition_scroll(drag.pid);
            }
            PartitionDragMode::Marquee {
                anchor,
                point,
                baseline,
            } => {
                let (viewport, grid) = self.partition_geometry(drag.hwnd, drag.pid);
                let state = self.partition_ui.entry(drag.pid).or_default();
                if y < viewport.top {
                    state.scroll_y = (state.scroll_y - 12.0).max(0.0);
                }
                if y > viewport.bottom {
                    state.scroll_y = (state.scroll_y + 12.0).min(grid.max_scroll);
                }
                *point = (
                    x.clamp(viewport.left, viewport.right),
                    y.clamp(viewport.top, viewport.bottom) + state.scroll_y,
                );
                let area = selection_rect(*anchor, *point);
                self.selected = baseline.clone();
                for (index, item) in self.files.get(&drag.pid).into_iter().flatten().enumerate() {
                    if overlaps(area, item_rect(viewport, grid, index, 0.0)) {
                        self.selected.insert(item.parsing_name.clone());
                    }
                }
                if y < viewport.top || y > viewport.bottom {
                    self.wake_partition_scroll(drag.pid);
                }
            }
            PartitionDragMode::Files {
                items, moved, drop, ..
            } => {
                *moved |= dx.abs().max(dy.abs()) >= DRAG_THRESHOLD;
                if !*moved {
                    return Ok(());
                }
                *drop = self.partition_drop_at(cursor)?;
                if let Some((target, insertion)) = drop {
                    if let Some(target_hwnd) = self.window(PART + *target as isize) {
                        let mut target_point = cursor;
                        unsafe {
                            let _ = ScreenToClient(target_hwnd, &mut target_point);
                        }
                        let (viewport, grid) = self.partition_geometry(target_hwnd, *target);
                        let y = target_point.y as f32 / self.dpi;
                        let state = self.partition_ui.entry(*target).or_default();
                        if y < viewport.top + 18.0 {
                            state.scroll_y = (state.scroll_y - 12.0).max(0.0);
                        }
                        if y > viewport.bottom - 18.0 {
                            state.scroll_y = (state.scroll_y + 12.0).min(grid.max_scroll);
                        }
                        if y < viewport.top + 18.0 || y > viewport.bottom - 18.0 {
                            self.wake_partition_scroll(*target);
                            if let Some((_, new_insertion)) = self.partition_drop_at(cursor)? {
                                *insertion = new_insertion;
                            }
                        }
                    }
                } else if self.partition_export_target(cursor) {
                    self.pending_export = Some((drag.hwnd, items.clone()));
                    unsafe {
                        let _ = ReleaseCapture();
                        PostMessageW(Some(self.controller), EXPORT_DRAG, WPARAM(0), LPARAM(0))?;
                    }
                }
            }
            PartitionDragMode::Control(_) => {}
        }
        Ok(())
    }

    fn partition_drop_at(&self, point: POINT) -> Result<Option<(i64, usize)>> {
        if self.partition_export_target(point) {
            return Ok(None);
        }
        for pane in self.panes.iter().rev().filter(|pane| pane.kind >= PART) {
            let mut bounds = RECT::default();
            unsafe {
                GetWindowRect(pane.hwnd, &mut bounds)?;
            }
            let pad = (layout::CARD_SHADOW_PAD * self.dpi).round() as i32;
            if point.x < bounds.left + pad
                || point.x >= bounds.right - pad
                || point.y < bounds.top + pad
                || point.y >= bounds.bottom - pad
            {
                continue;
            }
            let pid = pane.kind as i64 - PART as i64;
            let (viewport, grid) = self.partition_geometry(pane.hwnd, pid);
            let scroll_y = self
                .partition_ui
                .get(&pid)
                .map_or(0.0, |state| state.scroll_y);
            let mut local = point;
            unsafe {
                let _ = ScreenToClient(pane.hwnd, &mut local);
            }
            let x = local.x as f32 / self.dpi;
            let y = local.y as f32 / self.dpi;
            let count = self.files.get(&pid).map_or(0, Vec::len);
            let column = (((x - grid_left(viewport, grid)) / grid.cell_w) + 0.5)
                .floor()
                .clamp(0.0, grid.cols as f32) as usize;
            let row = ((y - viewport.top + scroll_y).max(0.0) / grid.cell_h).floor() as usize;
            let insertion = if y < viewport.top {
                0
            } else {
                row.saturating_mul(grid.cols)
                    .saturating_add(column)
                    .min(count)
            };
            return Ok(Some((pid, insertion)));
        }
        Ok(None)
    }

    fn partition_export_target(&self, point: POINT) -> bool {
        unsafe {
            let target = WindowFromPoint(point);
            if target.is_invalid() {
                return false;
            }
            let root = GetAncestor(target, GA_ROOT);
            if root == self.controller
                || self.panes.iter().any(|pane| {
                    pane.hwnd == target || pane.hwnd == root || IsChild(pane.hwnd, target).as_bool()
                })
            {
                return false;
            }
            for hwnd in [target, root] {
                let mut class = [0u16; 128];
                let length = GetClassNameW(hwnd, &mut class);
                let class = String::from_utf16_lossy(&class[..length.max(0) as usize]);
                if ["Progman", "WorkerW"].contains(&class.as_str()) {
                    return false;
                }
            }
            true
        }
    }

    pub(super) fn partition_up(&mut self) -> Result<()> {
        let Some(drag) = self.partition_drag.take() else {
            return Ok(());
        };
        let global_redraw = matches!(
            &drag.mode,
            PartitionDragMode::Layout { .. } | PartitionDragMode::Files { .. }
        );
        unsafe {
            let _ = ReleaseCapture();
        }
        match drag.mode {
            PartitionDragMode::Layout {
                baseline, resolved, ..
            } => {
                if !self.config.layout_locked {
                    let partitions = partitions_at_layout(&baseline, Some(&resolved));
                    for partition in &partitions {
                        self.store.save_partition(partition)?;
                    }
                    self.refresh_partitions_cache()?;
                    for partition in partitions {
                        if let Some(hwnd) = self.window(PART + partition.id as isize) {
                            self.reposition_pane(hwnd, self.partition_screen_rect(&partition))?;
                        }
                    }
                } else {
                    for partition in partitions_at_layout(&baseline, None) {
                        if let Some(hwnd) = self.window(PART + partition.id as isize) {
                            self.reposition_pane(hwnd, self.partition_screen_rect(&partition))?;
                        }
                    }
                }
            }
            PartitionDragMode::Control(action) => {
                let mut point = POINT::default();
                unsafe {
                    GetCursorPos(&mut point)?;
                    let _ = ScreenToClient(drag.hwnd, &mut point);
                }
                let x = point.x as f32 / self.dpi;
                let y = point.y as f32 / self.dpi;
                let inside = self.pane_index(drag.hwnd).is_some_and(|i| {
                    self.panes[i]
                        .hits
                        .iter()
                        .any(|hit| hit.action == action && contains(hit.rect, x, y))
                });
                if inside {
                    match action {
                        Action::PartitionCollapse(pid) => self.toggle_partition(pid)?,
                        Action::PartitionMenu(pid) => self.partition_menu(pid)?,
                        _ => {}
                    }
                }
            }
            PartitionDragMode::Files {
                anchor,
                items,
                moved,
                drop,
                collapse_on_click,
            } => {
                if moved {
                    if let Some((target, insertion)) = drop {
                        if target == drag.pid {
                            self.reorder_partition_files(drag.pid, &items, insertion)?;
                        } else {
                            self.selected
                                .extend(items.iter().map(|item| item.parsing_name.clone()));
                            let source_index = self.files.get(&drag.pid).and_then(|files| {
                                files.iter().position(|item| item.parsing_name == anchor)
                            });
                            if let Some(index) = source_index {
                                self.move_file(drag.pid, index, target)?;
                            } else {
                                self.transfer_partition_files(items.clone(), target)?;
                            }
                            let moved_names = items
                                .iter()
                                .map(|item| item.parsing_name.as_str())
                                .collect::<HashSet<_>>();
                            let target_items = self
                                .files
                                .get(&target)
                                .into_iter()
                                .flatten()
                                .filter(|item| moved_names.contains(item.parsing_name.as_str()))
                                .cloned()
                                .collect::<Vec<_>>();
                            self.reorder_partition_files(target, &target_items, insertion)?;
                        }
                    }
                } else if collapse_on_click {
                    self.selected.clear();
                    self.selected.insert(anchor);
                }
            }
            PartitionDragMode::Scrollbar { .. } => self.wake_partition_scroll(drag.pid),
            PartitionDragMode::Marquee { .. } => {}
        }
        if global_redraw {
            self.invalidate();
        } else {
            self.invalidate_hwnd(drag.hwnd);
        }
        Ok(())
    }

    fn reorder_partition_files(
        &mut self,
        pid: i64,
        moving: &[host::ShellItem],
        insertion: usize,
    ) -> Result<()> {
        if moving.is_empty() {
            return Ok(());
        }
        let Some(partition) = self.partitions_cache.iter().find(|p| p.id == pid).cloned() else {
            return Ok(());
        };
        if partition.kind != PartitionKind::Virtual {
            return Ok(());
        }
        let items = self.files.get(&pid).cloned().unwrap_or_default();
        let names = moving
            .iter()
            .map(|item| item.parsing_name.as_str())
            .collect::<HashSet<_>>();
        let before = items
            .iter()
            .take(insertion)
            .filter(|item| names.contains(item.parsing_name.as_str()))
            .count();
        let mut reordered = items
            .into_iter()
            .filter(|item| !names.contains(item.parsing_name.as_str()))
            .collect::<Vec<_>>();
        let insertion = insertion.saturating_sub(before).min(reordered.len());
        reordered.splice(insertion..insertion, moving.iter().cloned());
        let pairs = reordered
            .iter()
            .map(|item| (item.parsing_name.clone(), item.display_name.clone()))
            .collect::<Vec<_>>();
        self.store.reorder_items(pid, &pairs)?;
        self.refresh_files()?;
        Ok(())
    }

    pub(super) fn move_file(&mut self, source: i64, index: usize, target: i64) -> Result<()> {
        if source == target {
            return Ok(());
        }
        let Some(clicked) = self
            .files
            .get(&source)
            .and_then(|items| items.get(index))
            .cloned()
        else {
            return Ok(());
        };
        let items = if self.selected.contains(&clicked.parsing_name) {
            self.files
                .get(&source)
                .into_iter()
                .flatten()
                .filter(|item| self.selected.contains(&item.parsing_name))
                .cloned()
                .collect::<Vec<_>>()
        } else {
            vec![clicked]
        };
        self.transfer_partition_files(items, target)
    }

    fn transfer_partition_files(&mut self, items: Vec<host::ShellItem>, target: i64) -> Result<()> {
        let partition = self
            .partitions_cache
            .iter()
            .find(|p| p.id == target)
            .cloned()
            .context("目标分区已删除")?;
        if partition.kind == PartitionKind::Virtual {
            self.classify_items(items, target)?;
        } else {
            let paths = items
                .iter()
                .map(|item| {
                    item.file_path
                        .clone()
                        .context("该 Shell 项目无法移入映射目录")
                })
                .collect::<Result<Vec<_>>>()?;
            let destination = PathBuf::from(partition.target_path.context("映射目录没有路径")?);
            let mut point = POINT::default();
            unsafe {
                GetCursorPos(&mut point)?;
            }
            let operation = hr(host::show_menu(
                self.controller,
                point.x,
                point.y,
                &[(1, "移动到此目录"), (2, "复制到此目录"), (3, "取消")],
            ))?;
            if let Some(operation @ (1 | 2)) = operation {
                hr(host::shell_transfer_files(
                    self.controller,
                    &paths,
                    &destination,
                    operation == 1,
                ))?;
                self.queue_refresh();
            }
        }
        self.invalidate();
        Ok(())
    }

    pub(super) fn partition_leave(&mut self, hwnd: HWND) {
        if let Some(i) = self.pane_index(hwnd) {
            self.panes[i].mouse = (-1.0, -1.0);
            self.panes[i].hovered = None;
        }
        if let Some(pid) = self.partition_id(hwnd) {
            let state = self.partition_ui.entry(pid).or_default();
            state.header_hovered = false;
            state.last_tick = Some(Instant::now());
            let wake_scroll = state.scrollbar_hovered;
            state.scrollbar_hovered = false;
            if wake_scroll {
                state.last_scroll = Some(Instant::now());
            }
            self.ensure_ui_timer();
        }
        self.invalidate_hwnd(hwnd);
    }

    pub(super) fn partition_wheel(&mut self, hwnd: HWND, delta: f32) -> Result<()> {
        let Some(pid) = self.partition_id(hwnd) else {
            return Ok(());
        };
        if self
            .partitions_cache
            .iter()
            .any(|p| p.id == pid && p.collapsed)
        {
            return Ok(());
        }
        let (_, grid) = self.partition_geometry(hwnd, pid);
        if !delta.is_finite() || grid.max_scroll <= 0.0 {
            return Ok(());
        }
        let state = self.partition_ui.entry(pid).or_default();
        state.scroll_y = (state.scroll_y - delta / 120.0 * SCROLL_STEP).clamp(0.0, grid.max_scroll);
        self.wake_partition_scroll(pid);
        if let Some(i) = self.pane_index(hwnd) {
            self.panes[i].hovered = None;
        }
        self.invalidate_hwnd(hwnd);
        Ok(())
    }

    pub(super) fn partition_cursor(&self, hwnd: HWND, x: f32, y: f32) -> CursorKind {
        if let Some(drag) = &self.partition_drag {
            match &drag.mode {
                PartitionDragMode::Layout {
                    edge: Some(edge), ..
                } => return resize_cursor(*edge),
                PartitionDragMode::Layout { edge: None, .. } => return CursorKind::Move,
                PartitionDragMode::Scrollbar { .. } => return CursorKind::Hand,
                _ => {}
            }
        }
        let Some(pid) = self.partition_id(hwnd) else {
            return CursorKind::Arrow;
        };
        let Some(partition) = self.partitions_cache.iter().find(|p| p.id == pid) else {
            return CursorKind::Arrow;
        };
        let bounds = client(hwnd);
        let w = (bounds.right - bounds.left) as f32 / self.dpi;
        let h = (bounds.bottom - bounds.top) as f32 / self.dpi;
        let pad = layout::CARD_SHADOW_PAD;
        if !self.config.layout_locked
            && let Some(edge) = layout::hit_resize_edge(
                x - pad,
                y - pad,
                w - pad * 2.0,
                h - pad * 2.0,
                RESIZE_EDGE,
                partition.collapsed,
            )
        {
            return resize_cursor(edge);
        }
        if let Some(i) = self.pane_index(hwnd)
            && self.panes[i]
                .hits
                .iter()
                .any(|hit| contains(hit.rect, x, y))
        {
            return CursorKind::Hand;
        }
        if !self.config.layout_locked && y >= pad && y < pad + HEADER_H && x >= pad && x < w - pad {
            CursorKind::Move
        } else {
            CursorKind::Arrow
        }
    }

    pub(super) fn partition_tick(&mut self) -> bool {
        let now = Instant::now();
        let active_scroll = self.partition_drag.as_ref().and_then(|drag| {
            matches!(&drag.mode, PartitionDragMode::Scrollbar { .. }).then_some(drag.pid)
        });
        let mut running = false;
        let mut changed = Vec::new();
        for (&pid, state) in &mut self.partition_ui {
            let dt = state
                .last_tick
                .replace(now)
                .map_or(0.016, |previous| now.duration_since(previous).as_secs_f32())
                .min(0.1);
            let target = if state.header_hovered { 1.0 } else { 0.0 };
            let before = state.header_alpha;
            let step = dt / 0.120;
            state.header_alpha = if before < target {
                (before + step).min(target)
            } else {
                (before - step).max(target)
            };
            let header_changed = (before - state.header_alpha).abs() > 0.001;
            running |= (state.header_alpha - target).abs() > 0.001;
            let age = state
                .last_scroll
                .map_or(2.0, |last| now.duration_since(last).as_secs_f32());
            let alpha = if state.scrollbar_hovered || active_scroll == Some(pid) || age <= 1.0 {
                1.0
            } else {
                (1.0 - (age - 1.0) / 0.250).clamp(0.0, 1.0)
            };
            if header_changed || (alpha - state.scroll_alpha).abs() > 0.001 {
                changed.push(pid);
            }
            state.scroll_alpha = alpha;
            running |= state.last_scroll.is_some() && age < 1.250 && !state.scrollbar_hovered;
        }
        for pid in changed {
            if let Some(hwnd) = self.window(PART + pid as isize) {
                self.invalidate_hwnd(hwnd);
            }
        }
        if !running {
            for state in self.partition_ui.values_mut() {
                state.last_tick = None;
            }
        }
        running
    }

    pub(super) fn partition_dragging(&self) -> bool {
        self.partition_drag.is_some()
    }

    pub(super) fn cancel_partition_drag(&mut self) {
        if let Some(drag) = self.partition_drag.take() {
            let global_redraw = matches!(
                &drag.mode,
                PartitionDragMode::Layout { .. } | PartitionDragMode::Files { .. }
            );
            match drag.mode {
                PartitionDragMode::Layout { baseline, .. } => {
                    for partition in partitions_at_layout(&baseline, None) {
                        if let Some(hwnd) = self.window(PART + partition.id as isize) {
                            let _ =
                                self.reposition_pane(hwnd, self.partition_screen_rect(&partition));
                        }
                    }
                }
                PartitionDragMode::Marquee { baseline, .. } => self.selected = baseline,
                _ => {}
            }
            if global_redraw {
                self.invalidate();
            } else {
                self.invalidate_hwnd(drag.hwnd);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn partition(id: i64, bounds: R, collapsed: bool) -> Partition {
        Partition {
            id,
            title: format!("分区 {id}"),
            kind: PartitionKind::Virtual,
            target_path: None,
            x: bounds.left,
            y: bounds.top,
            width: bounds.width(),
            height: bounds.height(),
            opacity: 0.78,
            collapsed,
            hidden: false,
            sort_order: id as i32,
        }
    }

    fn baseline(partitions: &[Partition]) -> Vec<(i64, Partition, R)> {
        partitions
            .iter()
            .map(|partition| {
                (
                    partition.id,
                    partition.clone(),
                    local_partition_rect(partition),
                )
            })
            .collect()
    }

    #[test]
    fn cancel_restores_every_baseline_partition_after_neighbor_resize() {
        let partitions = vec![
            partition(3, rect(0.0, 0.0, 300.0, 240.0), false),
            partition(7, rect(316.0, 0.0, 616.0, 240.0), false),
            partition(12, rect(0.0, 256.0, 300.0, 516.0), true),
        ];
        let baseline = baseline(&partitions);
        // Results can be mapped by ID even when the solver's caller reorders them.
        let resolved = vec![
            (12, rect(20.0, 260.0, 240.0, 306.0)),
            (3, rect(0.0, 0.0, 220.0, 240.0)),
            (7, rect(236.0, 0.0, 536.0, 240.0)),
        ];
        let changed = partitions_at_layout(&baseline, Some(&resolved));
        assert_eq!(changed[0].width, 220.0);
        assert_eq!(changed[1].x, 236.0);
        assert_eq!(changed[2].height, partitions[2].height);
        assert_eq!(
            local_partition_rect(&changed[2]).height(),
            layout::COLLAPSED_H
        );

        let restored = partitions_at_layout(&baseline, None);
        assert_eq!(restored.len(), partitions.len());
        for (restored, original) in restored.iter().zip(&partitions) {
            assert_eq!(restored.id, original.id);
            assert_eq!(
                local_partition_rect(restored),
                local_partition_rect(original)
            );
            assert_eq!(restored.height, original.height);
        }
    }

    #[test]
    fn layout_drag_baseline_excludes_hidden_partitions_and_tracks_active_id() {
        let mut partitions = vec![
            partition(1, rect(0.0, 0.0, 300.0, 240.0), false),
            partition(2, rect(316.0, 0.0, 616.0, 240.0), false),
            partition(3, rect(0.0, 256.0, 300.0, 496.0), false),
        ];
        partitions[1].hidden = true;
        let Some(PartitionDragMode::Layout {
            baseline,
            active_index,
            resolved,
            edge,
        }) = layout_drag_mode(&partitions, 3, Some(layout::ResizeEdge::SE))
        else {
            panic!("visible partition should start a layout drag");
        };
        assert_eq!(baseline.len(), 2);
        assert_eq!(active_index, 1);
        assert_eq!(baseline[active_index].0, 3);
        assert_eq!(edge, Some(layout::ResizeEdge::SE));
        assert_eq!(resolved, vec![(1, baseline[0].2), (3, baseline[1].2)]);
        assert!(layout_drag_mode(&partitions, 2, None).is_none());
    }

    #[test]
    fn dragging_back_to_origin_uses_initial_rectangles_for_all_partitions() {
        let partitions = vec![
            partition(1, rect(0.0, 0.0, 280.0, 240.0), false),
            partition(2, rect(296.0, 0.0, 576.0, 240.0), false),
        ];
        let baseline = baseline(&partitions);
        let workspace = rect(32.0, 32.0, 832.0, 632.0);
        let _outward = resolve_drag_layout(
            &baseline,
            0,
            Some(layout::ResizeEdge::E),
            100.0,
            0.0,
            workspace,
        );
        let returned = resolve_drag_layout(
            &baseline,
            0,
            Some(layout::ResizeEdge::E),
            0.0,
            0.0,
            workspace,
        );
        assert_eq!(
            returned,
            baseline
                .iter()
                .map(|(id, _, bounds)| (*id, *bounds))
                .collect::<Vec<_>>()
        );
    }
}

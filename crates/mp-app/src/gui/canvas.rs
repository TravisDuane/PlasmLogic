//! Job/bed view: grid, bed outline, toolpaths, rapids, torch position.
//! Wheel = zoom at cursor, drag a part = move it, drag elsewhere = pan,
//! double-click = fit, right-click = menu.

use super::{theme, Anchor, App};
use crate::machine::{Link, RunState};
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Sense, Shape, Stroke, Vec2};
use mp_core::geom::{bounds, PathKind, Point};


struct Xf {
    rect: Rect,
    center: Point,
    scale: f32,
}

impl Xf {
    fn to_screen(&self, p: Point) -> Pos2 {
        let c = self.rect.center();
        Pos2::new(
            c.x + ((p.x - self.center.x) as f32) * self.scale,
            c.y - ((p.y - self.center.y) as f32) * self.scale,
        )
    }
    fn to_mm(&self, s: Pos2) -> Point {
        let c = self.rect.center();
        Point::new(
            self.center.x + ((s.x - c.x) / self.scale) as f64,
            self.center.y - ((s.y - c.y) / self.scale) as f64,
        )
    }
}

fn nice_step(min_mm: f64) -> f64 {
    let p = 10f64.powf(min_mm.log10().floor());
    for m in [1.0, 2.0, 5.0, 10.0] {
        if p * m >= min_mm {
            return p * m;
        }
    }
    p * 10.0
}

impl App {
    /// Fit the view to the whole work area (bed), plus the job and torch if
    /// they stick out of it.
    fn fit_view(&mut self, rect: Rect) {
        let [ox, oy, _] = self.work_offset;
        let (bx, by) = (self.cfg.x.soft_min, self.cfg.y.soft_min);
        let (bw, bh) = self.cfg.bed();
        let mut pts = vec![Point::new(bx, by), Point::new(bx + bw, by + bh), Point::new(self.st.pos[0], self.st.pos[1])];
        if let Some(j) = &self.job {
            pts.extend(j.job.paths.iter().flat_map(|p| p.pts.iter().map(|q| Point::new(q.x + ox, q.y + oy))));
            pts.push(Point::new(ox, oy));
        }
        if let Some((lo, hi)) = bounds(pts) {
            let w = (hi.x - lo.x).max(10.0) as f32;
            let h = (hi.y - lo.y).max(10.0) as f32;
            self.view.center = Point::new((lo.x + hi.x) / 2.0, (lo.y + hi.y) / 2.0);
            self.view.scale = ((rect.width() - 80.0) / w).min((rect.height() - 80.0) / h).clamp(0.01, 200.0);
        }
    }

    fn nearest_path(&self, p: Point) -> Option<usize> {
        let [ox, oy, _] = self.work_offset;
        let j = self.job.as_ref()?;
        j.job
            .paths
            .iter()
            .enumerate()
            .map(|(i, path)| {
                let d = path
                    .pts
                    .windows(2)
                    .map(|w| seg_dist(p, Point::new(w[0].x + ox, w[0].y + oy), Point::new(w[1].x + ox, w[1].y + oy)))
                    .fold(f64::MAX, f64::min);
                (i, d)
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    }
}

fn seg_dist(p: Point, a: Point, b: Point) -> f64 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let l2 = dx * dx + dy * dy;
    let t = if l2 < 1e-12 { 0.0 } else { (((p.x - a.x) * dx + (p.y - a.y) * dy) / l2).clamp(0.0, 1.0) };
    p.dist(Point::new(a.x + t * dx, a.y + t * dy))
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let (resp, painter) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
    let rect = resp.rect;
    let resized = app.view.auto_fit && (rect.size() - app.view.last_size).length() > 1.0;
    app.view.last_size = rect.size();
    if app.view.needs_fit || resp.double_clicked() || resized {
        app.fit_view(rect);
        app.view.needs_fit = false;
        app.view.auto_fit = true;
    }

    // Zoom at cursor & pan.
    if let Some(hover) = resp.hover_pos() {
        let (scroll, zoom) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
        let f = (scroll * 0.0018).exp() * zoom;
        if (f - 1.0).abs() > 1e-4 {
            app.view.auto_fit = false;
            let xf = Xf { rect, center: app.view.center, scale: app.view.scale };
            let before = xf.to_mm(hover);
            app.view.scale = (app.view.scale * f).clamp(0.01, 400.0);
            let xf = Xf { rect, center: app.view.center, scale: app.view.scale };
            let after = xf.to_mm(hover);
            app.view.center.x += before.x - after.x;
            app.view.center.y += before.y - after.y;
        }
    }
    // Primary drag on a part moves it (inside the soft limits); any other
    // drag pans the view.
    let [ox0, oy0, _] = app.work_offset;
    if resp.drag_started_by(egui::PointerButton::Primary) && !app.busy() && !app.pick_pierce {
        // Where the button went down, not where the pointer is once the drag
        // is recognised (a quick flick would otherwise miss the part).
        if let Some(p) = ui.input(|i| i.pointer.press_origin()).or(resp.interact_pointer_pos()) {
            let xf = Xf { rect, center: app.view.center, scale: app.view.scale };
            let m = xf.to_mm(p);
            if ui.input(|i| i.modifiers.shift) {
                // Shift+drag: draw a box; the parts wholly inside it are selected.
                app.box_from = Some(m);
            } else if let Some(k) = app.part_at(Point::new(m.x - ox0, m.y - oy0)) {
                app.drag_part = Some((k, Point::new(0.0, 0.0)));
                // Dragging a selected part moves the whole selection;
                // Shift/Ctrl adds an unselected one to it.
                let add = ui.input(|i| i.modifiers.shift || i.modifiers.command);
                if app.is_sel(k) || add {
                    app.select_add(k);
                } else {
                    app.select_only(k);
                }
            }
        }
    }
    if resp.dragged() {
        let d = resp.drag_delta();
        if let Some((_, off)) = &mut app.drag_part {
            off.x += (d.x / app.view.scale) as f64;
            off.y -= (d.y / app.view.scale) as f64;
        } else if app.box_from.is_some() {
            // Selection box: drawn below.
        } else {
            app.view.auto_fit = false;
            app.view.center.x -= (d.x / app.view.scale) as f64;
            app.view.center.y += (d.y / app.view.scale) as f64;
        }
    }
    // A dragged part snaps onto the torch / laser point (Shift: no snapping).
    let snap_r = if ui.input(|i| i.modifiers.shift) { 0.0 } else { 14.0 / app.view.scale as f64 };
    if let Some(a) = app.box_from {
        let xf = Xf { rect, center: app.view.center, scale: app.view.scale };
        if let Some(h) = ui.input(|i| i.pointer.latest_pos()) {
            let b = xf.to_mm(h);
            let r = Rect::from_two_pos(xf.to_screen(a), h);
            painter.rect_filled(r, 0.0, theme::ACCENT().gamma_multiply(0.08));
            painter.rect_stroke(r, 0.0, Stroke::new(1.0, theme::ACCENT()), egui::StrokeKind::Middle);
            if resp.drag_stopped() || !ui.input(|i| i.pointer.any_down()) {
                app.box_from = None;
                let add = ui.input(|i| i.modifiers.command);
                app.select_box(Point::new(a.x - ox0, a.y - oy0), Point::new(b.x - ox0, b.y - oy0), add);
            }
        } else {
            app.box_from = None;
        }
    }
    if resp.drag_stopped() || (app.drag_part.is_some() && !ui.input(|i| i.pointer.any_down())) {
        if let Some((k, off)) = app.drag_part.take() {
            let ks = app.selection();
            let (off, hit) = app.drag_snap(k, off, snap_r);
            let d = if hit.is_some() { off } else { app.clamp_group_move(&ks, off) };
            app.move_parts(&ks, d);
            if let Some((_, t)) = hit {
                app.toast(format!("Snapped to the {}", t.label().to_lowercase()));
            }
        }
    }
    // Live offset of the part being dragged (snapped, else clamped).
    let mut snap_mark = None;
    let drag_sel = app.selection();
    let drag = app.drag_part.map(|(k, off)| {
        let (off, hit) = app.drag_snap(k, off, snap_r);
        snap_mark = hit;
        if hit.is_some() { off } else { app.clamp_group_move(&drag_sel, off) }
    });
    let doff = |k: usize| -> (f64, f64) {
        match drag {
            Some(d) if drag_sel.contains(&k) => (d.x, d.y),
            _ => (0.0, 0.0),
        }
    };
    let xf = Xf { rect, center: app.view.center, scale: app.view.scale };
    let painter = painter.with_clip_rect(rect);

    // Grid.
    let minor = nice_step(14.0 / xf.scale as f64);
    let major = minor * 5.0;
    let lo = xf.to_mm(rect.left_bottom());
    let hi = xf.to_mm(rect.right_top());
    for (step, col) in [(minor, theme::GRID_MINOR()), (major, theme::GRID_MAJOR())] {
        let mut x = (lo.x / step).floor() * step;
        while x <= hi.x {
            let sx = xf.to_screen(Point::new(x, 0.0)).x;
            painter.line_segment([Pos2::new(sx, rect.top()), Pos2::new(sx, rect.bottom())], Stroke::new(1.0, col));
            x += step;
        }
        let mut y = (lo.y / step).floor() * step;
        while y <= hi.y {
            let sy = xf.to_screen(Point::new(0.0, y)).y;
            painter.line_segment([Pos2::new(rect.left(), sy), Pos2::new(rect.right(), sy)], Stroke::new(1.0, col));
            y += step;
        }
    }

    // Bed (soft limits) and machine zero.
    let c = &app.cfg;
    let bed = Rect::from_two_pos(
        xf.to_screen(Point::new(c.x.soft_min, c.y.soft_min)),
        xf.to_screen(Point::new(c.x.soft_max, c.y.soft_max)),
    );
    painter.rect_filled(bed, 2.0, theme::BED());
    painter.rect_stroke(bed, 2.0, Stroke::new(1.5, theme::BORDER()), egui::StrokeKind::Inside);
    painter.text(
        bed.left_top() + Vec2::new(6.0, 4.0),
        Align2::LEFT_TOP,
        format!("Bed {:.0} × {:.0} mm", c.bed().0, c.bed().1),
        FontId::proportional(11.0),
        theme::MUTED(),
    );
    let mz = xf.to_screen(Point::new(0.0, 0.0));
    painter.circle_stroke(mz, 4.0, Stroke::new(1.0, theme::MUTED()));

    // Height map: its grids and each point's height from the average (live
    // while probing: grey rings until touched off).
    if let (true, Some(d)) = (app.cfg.height_map.show || app.hmap_run.is_some(), app.hmap_dots()) {
        let col = if d.live || app.cfg.height_map.follow { theme::ACCENT() } else { theme::MUTED() };
        for b in &d.boxes {
            let r = Rect::from_two_pos(xf.to_screen(b.0), xf.to_screen(b.1)).expand(4.0);
            painter.rect_stroke(r, 2.0, Stroke::new(1.0, col.gamma_multiply(0.6)), egui::StrokeKind::Middle);
        }
        let label = xf.scale > 0.15;
        for (q, z) in &d.pts {
            let s = xf.to_screen(*q);
            match z {
                Some(z) => {
                    let dz = z - d.mean;
                    painter.circle_filled(s, 4.0, super::heightmap::dev_color(dz, d.span));
                    painter.circle_stroke(s, 4.0, Stroke::new(1.0, Color32::BLACK.gamma_multiply(0.5)));
                    if label {
                        painter.text(s + Vec2::new(6.0, -2.0), Align2::LEFT_BOTTOM, app.fmt_dev(dz), FontId::proportional(10.0), theme::MUTED());
                    }
                }
                None => {
                    painter.circle_stroke(s, 3.5, Stroke::new(1.0, theme::MUTED()));
                }
            }
        }
    }

    // Job.
    let [ox, oy, _] = app.work_offset;
    let st = app.st.clone();
    let st = &st;
    if let Some(j) = &app.job {
        // Only for a run of this job: a trace, macro or probe has its own op
        // numbers, which would light paths up at random.
        // A go-to, park or probe after a stop is a program of its own: its
        // op count differs from the job's, so it must not light paths up.
        let job_running = matches!(st.run, RunState::Running | RunState::Paused);
        let progress_live = app.run_is_job
            && st.op_total == app.run_total
            && (job_running || (st.run == RunState::Idle && st.op_index > 0 && st.op_index < st.op_total));
        let n = j.job.paths.len();
        // End of the previous path (none before the first: the torch does not
        // start from W0, so no rapid is drawn to the first path).
        let mut prev: Option<Point> = None;
        // The drawing itself, faint, under the (kerf-offset) toolpath.
        if app.params.kerf_comp {
            for (di, d) in j.drawn.iter().enumerate() {
                let (ddx, ddy) = doff(j.drawn_owner.get(di).copied().unwrap_or(usize::MAX));
                let pts: Vec<Pos2> = d.pts.iter().map(|q| xf.to_screen(Point::new(q.x + ox + ddx, q.y + oy + ddy))).collect();
                painter.add(Shape::line(pts, Stroke::new(1.0, theme::MUTED().gamma_multiply(0.45))));
            }
        }
        // Paths on Off layers: plain grey.
        for (k, _, pl) in &j.off {
            let (ddx, ddy) = doff(*k);
            let pts: Vec<Pos2> = pl.pts.iter().map(|q| xf.to_screen(Point::new(q.x + ox + ddx, q.y + oy + ddy))).collect();
            painter.add(Shape::line(pts, Stroke::new(1.0, theme::MUTED().gamma_multiply(0.55))));
        }
        // Ignored paths: dashed and faint (right-click → Enable path).
        for (k, _, pl) in &j.ignored {
            let (ddx, ddy) = doff(*k);
            let pts: Vec<Pos2> = pl.pts.iter().map(|q| xf.to_screen(Point::new(q.x + ox + ddx, q.y + oy + ddy))).collect();
            painter.extend(Shape::dashed_line(&pts, Stroke::new(1.2, theme::MUTED().gamma_multiply(0.8)), 6.0, 5.0));
        }
        for (i, path) in j.job.paths.iter().enumerate() {
            let k = j.owner.get(i).copied().unwrap_or(usize::MAX);
            let (ddx, ddy) = doff(k);
            let (ox, oy) = (ox + ddx, oy + ddy);
            // Ops of this path in the job running now (a "Paths" range or
            // "cut this path only" runs fewer ops than the whole job).
            let span = match &app.run_spans {
                Some(s) => s.get(i).copied().flatten(),
                None => Some((j.path_op_start.get(i).copied().unwrap_or(0), j.path_op_start.get(i + 1).copied().unwrap_or(j.ops.len()))),
            };
            let (done, current) = match span {
                Some((start_op, end_op)) => (progress_live && st.op_index >= end_op, progress_live && job_running && st.op_index > start_op && st.op_index < end_op),
                None => (false, false),
            };
            let skipped = if progress_live { span.is_none() || (app.run_spans.is_none() && i < app.start_path) } else { !app.path_will_cut(i) };
            let pts: Vec<Pos2> = path.pts.iter().map(|q| xf.to_screen(Point::new(q.x + ox, q.y + oy))).collect();
            let Some(&first) = pts.first() else { continue };

            // Rapid from the previous path.
            if let Some(prev) = prev {
                let a = xf.to_screen(prev);
                painter.extend(Shape::dashed_line(&[a, first], Stroke::new(1.0, theme::MUTED().gamma_multiply(0.55)), 5.0, 4.0));
            }

            let base = match path.kind {
                PathKind::Cut => theme::CUT(),
                PathKind::Mark => theme::MARK(),
                PathKind::Peck => theme::TORCH(),
                PathKind::Pen => theme::PEN(),
            };
            let kerf_bad = j.cam.get(i).is_some_and(|p| p.kerf_failed);
            let tight = j.cam.get(i).is_some_and(|p| p.tight);
            let color = if done {
                theme::DONE()
            } else if kerf_bad && !current {
                theme::DANGER()
            } else if tight && !current {
                theme::WARN()
            } else if current {
                theme::CURRENT_PATH()
            } else if skipped {
                base.gamma_multiply(0.3)
            } else {
                base
            };
            let w = if current { 2.5 } else { 1.6 };
            painter.add(Shape::line(pts.clone(), Stroke::new(w, color)));
            // Out of its head's reach (with the safety margin): red there.
            if !done && !skipped {
                let head = match path.kind {
                    PathKind::Mark => super::Tool::Scribe,
                    PathKind::Pen => super::Tool::Marker,
                    _ => super::Tool::Torch,
                };
                let (lo, hi) = app.head_area(head);
                let out = |q: &Point| {
                    let (x, y) = (q.x + ox, q.y + oy);
                    x < lo.x - 1e-6 || x > hi.x + 1e-6 || y < lo.y - 1e-6 || y > hi.y + 1e-6
                };
                for (s, seg) in path.pts.windows(2).enumerate() {
                    if out(&seg[0]) || out(&seg[1]) {
                        painter.add(Shape::line_segment([pts[s], pts[s + 1]], Stroke::new(w + 0.6, theme::DANGER())));
                    }
                }
            }
            // Cut so far on the path being cut: up to the point nearest the
            // torch (marks: the scribe), glowing while the torch fires.
            if current && pts.len() >= 2 && st.run != RunState::Idle {
                let o = match path.kind {
                    PathKind::Mark => app.offset_of(super::Tool::Scribe),
                    PathKind::Pen => app.offset_of(super::Tool::Marker),
                    _ => [0.0, 0.0],
                };
                let head = xf.to_screen(Point::new(st.pos[0] + o[0], st.pos[1] + o[1]));
                let mut best = (f32::INFINITY, 0usize, first);
                for k in 0..pts.len() - 1 {
                    let (a, b) = (pts[k], pts[k + 1]);
                    let ab = b - a;
                    let t = if ab.length_sq() < 1e-6 { 0.0 } else { ((head - a).dot(ab) / ab.length_sq()).clamp(0.0, 1.0) };
                    let q = a + ab * t;
                    let dd = (head - q).length_sq();
                    if dd < best.0 {
                        best = (dd, k, q);
                    }
                }
                // Only when the head is on the path (not still travelling to it).
                if best.0 < 400.0 {
                    let mut trail: Vec<Pos2> = pts[..=best.1].to_vec();
                    trail.push(best.2);
                    let col = match path.kind {
                        PathKind::Mark => theme::MARK(),
                        PathKind::Pen => theme::PEN(),
                        _ => theme::TORCH(),
                    };
                    if st.torch || path.kind.is_mark() {
                        painter.add(Shape::line(trail.clone(), Stroke::new(w + 5.0, col.gamma_multiply(0.25))));
                    }
                    painter.add(Shape::line(trail, Stroke::new(w + 0.8, col)));
                }
            }
            if path.kind == PathKind::Peck {
                // Single pierce: a filled dot in a ring.
                painter.circle_stroke(first, 6.0, Stroke::new(w, color));
                painter.circle_filled(first, 2.5, color);
            }
            if let Some(pl) = j.cam.get(i) {
                let to_s = |q: &Point| xf.to_screen(Point::new(q.x + ox, q.y + oy));
                let lead_col = if done { theme::DONE() } else if skipped { theme::LEAD().gamma_multiply(0.3) } else { theme::LEAD() };
                for lead in [&pl.lead_in, &pl.lead_out] {
                    if lead.len() >= 2 {
                        painter.add(Shape::line(lead.iter().map(to_s).collect(), Stroke::new(w + 0.4, lead_col)));
                    }
                }
                // Direction of travel at the start.
                if pl.contour.pts.len() >= 2 && !skipped && app.view.scale > 0.15 {
                    let a = to_s(&pl.contour.pts[0]);
                    let b = to_s(&pl.contour.pts[1]);
                    let d = (b - a).normalized();
                    if d.length() > 0.5 {
                        let tip = a + d * 14.0;
                        let n = Vec2::new(-d.y, d.x);
                        painter.add(Shape::convex_polygon(
                            vec![tip, tip - d * 7.0 + n * 3.5, tip - d * 7.0 - n * 3.5],
                            lead_col,
                            Stroke::NONE,
                        ));
                    }
                }
                if app.parts.get(k).is_some_and(|part| part.edits.get(&pl.src).is_some_and(|e| e.start.is_some())) {
                    painter.circle_stroke(to_s(&pl.contour.pts[0]), 5.0, Stroke::new(1.5, theme::LEAD()));
                }
            }
            if path.kind == PathKind::Cut {
                painter.circle_filled(first, 3.0, if done { theme::DONE() } else { theme::TORCH().gamma_multiply(0.9) });
            }
            if i == app.start_path && app.start_path > 0 {
                painter.circle_stroke(first, 8.0, Stroke::new(2.0, theme::OK()));
                painter.text(first + Vec2::new(10.0, -10.0), Align2::LEFT_BOTTOM, "start", FontId::proportional(11.0), theme::OK());
            }
            // Path numbers (for the "Paths" range): when zoomed in, or always
            // while a range is typed.
            if (app.view.scale > 1.2 || !app.path_range.is_empty()) && n < 400 {
                painter.text(first + Vec2::new(5.0, 3.0), Align2::LEFT_TOP, format!("{}", i + 1), FontId::proportional(10.0), theme::MUTED());
            }
            prev = Some(Point::new(path.pts.last().unwrap().x + ox, path.pts.last().unwrap().y + oy));
        }
    }

    // Part bounding box with the 9 handles: click one to snap that point of\n    // the part to the torch / laser.
    let busy = app.busy();
    let mut handle_hit: Option<Anchor> = None;
    let hover = resp.hover_pos();
    let multi = app.parts.len() > 1;
    let hover_part = hover.and_then(|h| {
        let m = xf.to_mm(h);
        app.part_at(Point::new(m.x - ox, m.y - oy))
    });
    for (k, part) in app.parts.iter().enumerate() {
        let (ddx, ddy) = doff(k);
        let (lo, hi) = part.bbox;
        let r = Rect::from_two_pos(
            xf.to_screen(Point::new(lo.x + ox + ddx, lo.y + oy + ddy)),
            xf.to_screen(Point::new(hi.x + ox + ddx, hi.y + oy + ddy)),
        );
        let selected = k == app.sel && app.is_sel(k);
        let in_sel = app.is_sel(k);
        let outline = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
        let col = if in_sel && multi {
            theme::ACCENT().gamma_multiply(0.8)
        } else if hover_part == Some(k) && !busy {
            theme::ACCENT().gamma_multiply(0.45)
        } else {
            theme::MUTED().gamma_multiply(0.5)
        };
        if in_sel && !app.picked.is_empty() {
            // Several selected: solid outline so the group stands out.
            painter.add(Shape::line(outline.to_vec(), Stroke::new(1.5, theme::ACCENT().gamma_multiply(0.8))));
        } else {
            painter.extend(Shape::dashed_line(&outline, Stroke::new(1.0, col), 4.0, 4.0));
        }
        if multi {
            painter.text(
                r.left_top() + Vec2::new(0.0, -3.0),
                Align2::LEFT_BOTTOM,
                format!("{}. {}", k + 1, part.name),
                FontId::proportional(11.0),
                if in_sel { theme::ACCENT() } else { theme::MUTED() },
            );
        }
        if !selected || app.drag_part.is_some() {
            continue;
        }
        for row in 0..3u8 {
            for col in 0..3u8 {
                let p = Pos2::new(
                    r.left() + r.width() * col as f32 / 2.0,
                    r.bottom() - r.height() * row as f32 / 2.0,
                );
                let a = Anchor::Grid(col, row);
                let sel = part.anchor == a;
                let hot = !busy && hover.is_some_and(|h| h.distance(p) < 9.0);
                if hot {
                    handle_hit = Some(a);
                }
                let fill = if sel { theme::ACCENT() } else if hot { theme::ACCENT().gamma_multiply(0.5) } else { theme::BG() };
                painter.rect_filled(Rect::from_center_size(p, Vec2::splat(9.0)), 1.5, fill);
                painter.rect_stroke(
                    Rect::from_center_size(p, Vec2::splat(9.0)),
                    1.5,
                    Stroke::new(1.0, if sel || hot { theme::ACCENT() } else { theme::MUTED() }),
                    egui::StrokeKind::Middle,
                );
                if hot {
                    painter.text(p + Vec2::new(8.0, -8.0), Align2::LEFT_BOTTOM, format!("{} to the {}", super::panels::anchor_name(a), app.snap_head.label().to_lowercase()), FontId::proportional(11.0), theme::ACCENT());
                }
            }
        }
    }

    // Pierce-point picking: highlight the contour under the cursor.
    let mut pick_target: Option<Point> = None;
    if app.pick_pierce && !busy && handle_hit.is_none() {
        if let (Some(h), Some(j)) = (hover, &app.job) {
            let p = xf.to_mm(h);
            let pj = Point::new(p.x - ox, p.y - oy);
            if let Some((i, d)) = app.nearest_planned(pj) {
                if (d as f32) * xf.scale < 24.0 {
                    let pl = &j.cam[i];
                    let pts: Vec<Pos2> = pl.contour.pts.iter().map(|q| xf.to_screen(Point::new(q.x + ox, q.y + oy))).collect();
                    painter.add(Shape::line(pts, Stroke::new(3.0, theme::LEAD().gamma_multiply(0.6))));
                    if let Some((_, _, q, _)) = mp_core::cam::nearest_on(&pl.contour.pts, pj) {
                        let s = xf.to_screen(Point::new(q.x + ox, q.y + oy));
                        painter.circle_filled(s, 4.5, theme::LEAD());
                        painter.text(s + Vec2::new(8.0, -8.0), Align2::LEFT_BOTTOM, format!("pierce here ({})", pl.role.label()), FontId::proportional(11.0), theme::LEAD());
                    }
                    pick_target = Some(pj);
                }
            }
        }
        ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
    } else if handle_hit.is_some() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    } else if app.drag_part.is_some() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    } else if hover_part.is_some() && !busy {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
    }
    if resp.clicked() {
        if let Some(a) = handle_hit {
            // That point of the selected part goes to the torch / laser.
            app.snap_part(app.sel, a);
        } else if let Some(p) = pick_target {
            app.set_pierce_point(p);
        } else if let Some(k) = hover_part {
            if ui.input(|i| i.modifiers.shift || i.modifiers.command) {
                app.select_toggle(k);
            } else {
                app.select_only(k);
            }
        } else if !ui.input(|i| i.modifiers.shift || i.modifiers.command) {
            // Click on empty sheet: nothing selected.
            app.picked.clear();
            app.desel = true;
        }
    }

    // Snap target while dragging a part.
    if let Some((h, t)) = snap_mark {
        let s = xf.to_screen(Point::new(h.x + ox, h.y + oy));
        painter.circle_stroke(s, 13.0, Stroke::new(2.5, theme::OK()));
        painter.text(s + Vec2::new(-16.0, 16.0), Align2::RIGHT_TOP, format!("snap to {}", t.label().to_lowercase()), FontId::proportional(12.0), theme::OK());
    }

    // Material outline marked with M (machine coordinates).
    if !app.material_pts.is_empty() {
        let col = theme::MATERIAL();
        let pts: Vec<Pos2> = app.material_pts.iter().map(|q| xf.to_screen(*q)).collect();
        if pts.len() >= 3 {
            let mut ring = pts.clone();
            ring.push(pts[0]);
            painter.add(Shape::line(ring, Stroke::new(2.0, col)));
        } else if pts.len() == 2 {
            painter.add(Shape::line(pts.clone(), Stroke::new(2.0, col)));
        }
        for (i, s) in pts.iter().enumerate() {
            painter.circle_filled(*s, 4.0, col);
            painter.text(*s + Vec2::new(6.0, -6.0), Align2::LEFT_BOTTOM, format!("{}", i + 1), FontId::proportional(11.0), col);
        }
        if let Some((w, h)) = app.material_size() {
            let top = pts.iter().fold(pts[0], |a, b| if b.y < a.y { *b } else { a });
            painter.text(
                top + Vec2::new(0.0, -14.0),
                Align2::CENTER_BOTTOM,
                format!("material {} × {}", app.fmt_len(w), app.fmt_len(h)),
                FontId::proportional(12.0),
                col,
            );
        }
    }

    // Torch.
    let tp = xf.to_screen(Point::new(st.pos[0], st.pos[1]));
    let lit = app.arc_lit();
    if lit {
        for (r, a) in [(26.0, 0.10), (16.0, 0.22), (9.0, 0.5)] {
            painter.circle_filled(tp, r, theme::TORCH().gamma_multiply(a));
        }
    }
    let tc = if lit { theme::TORCH() } else if st.torch { theme::WARN() } else { theme::ACCENT() };
    painter.circle_stroke(tp, 7.0, Stroke::new(2.0, tc));
    for d in [Vec2::new(1.0, 0.0), Vec2::new(-1.0, 0.0), Vec2::new(0.0, 1.0), Vec2::new(0.0, -1.0)] {
        painter.line_segment([tp + d * 10.0, tp + d * 18.0], Stroke::new(1.5, tc));
    }

    // Where each head can reach, and the area all of them can.
    if app.cfg.ui.show_head_areas {
        let heads = app.work_heads();
        for t in &heads {
            if *t == super::Tool::Torch {
                continue;
            }
            let col = if *t == super::Tool::Marker { theme::PEN() } else { theme::MARK() };
            let (lo, hi) = app.head_area(*t);
            let r = Rect::from_two_pos(xf.to_screen(lo), xf.to_screen(hi));
            let s = Stroke::new(1.2, col.gamma_multiply(0.8));
            let c = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
            painter.extend(Shape::dashed_line(&c, s, 8.0, 6.0));
            painter.text(r.left_bottom() + Vec2::new(6.0, -4.0), Align2::LEFT_BOTTOM, format!("{} reach", t.label()), FontId::proportional(11.0), col);
        }
        if heads.len() > 1 {
            match app.safe_area() {
                Some((lo, hi)) => {
                    let r = Rect::from_two_pos(xf.to_screen(lo), xf.to_screen(hi));
                    painter.rect_filled(r, 0.0, theme::OK().gamma_multiply(0.06));
                    painter.rect_stroke(r, 0.0, Stroke::new(1.8, theme::OK()), egui::StrokeKind::Inside);
                    painter.text(r.right_top() + Vec2::new(-6.0, 4.0), Align2::RIGHT_TOP, "Safe for every head", FontId::proportional(11.5), theme::OK());
                }
                None => {
                    painter.text(rect.center_top() + Vec2::new(0.0, 40.0), Align2::CENTER_TOP, "The heads have no area in common", FontId::proportional(13.0), theme::DANGER());
                }
            }
        }
    }

    // Laser pointer, scribe and camera crosshair, at their offsets from the torch.
    for (t, col) in [
        (super::Tool::Laser, Color32::from_rgb(0xff, 0x45, 0x45)),
        (super::Tool::Scribe, theme::MARK()),
        (super::Tool::Marker, theme::PEN()),
        (super::Tool::Camera, Color32::from_rgb(0x38, 0xd5, 0xf0)),
    ] {
        let o = app.offset_of(t);
        if o == [0.0, 0.0] || !app.tool_enabled(t) {
            continue;
        }
        let p = xf.to_screen(Point::new(st.pos[0] + o[0], st.pos[1] + o[1]));
        let active = app.tool == t || app.snap_head == t;
        let w = if active { 2.0 } else { 1.2 };
        let c = if active { col } else { col.gamma_multiply(0.6) };
        if t == super::Tool::Camera {
            // A small frame with a + in it: the camera's view centre.
            painter.rect_stroke(Rect::from_center_size(p, Vec2::splat(16.0)), 2.0, Stroke::new(w, c), egui::StrokeKind::Middle);
            painter.line_segment([p - Vec2::new(5.0, 0.0), p + Vec2::new(5.0, 0.0)], Stroke::new(w, c));
            painter.line_segment([p - Vec2::new(0.0, 5.0), p + Vec2::new(0.0, 5.0)], Stroke::new(w, c));
        } else {
            painter.line_segment([p - Vec2::new(7.0, 7.0), p + Vec2::new(7.0, 7.0)], Stroke::new(w, c));
            painter.line_segment([p - Vec2::new(7.0, -7.0), p + Vec2::new(7.0, -7.0)], Stroke::new(w, c));
        }
        if active || app.view.scale > 0.6 {
            painter.text(p + Vec2::new(9.0, 6.0), Align2::LEFT_TOP, t.label(), FontId::proportional(10.5), c);
        }
    }

    // Overlays: mode badge, hover readout, zoom hint.
    let (badge, bc) = match &st.link {
        Link::Connected { .. } => ("CONNECTED", theme::OK()),
        _ => ("SIMULATION", theme::WARN()),
    };
    let br = Rect::from_min_size(rect.left_top() + Vec2::new(12.0, 12.0), Vec2::new(104.0, 22.0));
    painter.rect_filled(br, 11.0, bc.gamma_multiply(0.18));
    painter.rect_stroke(br, 11.0, Stroke::new(1.0, bc), egui::StrokeKind::Inside);
    painter.text(br.center(), Align2::CENTER_CENTER, badge, FontId::proportional(11.5), bc);

    if let Some(h) = resp.hover_pos() {
        let p = xf.to_mm(h);
        let s = format!("X {}  Y {}  (work)", app.fmt_len(app.axis_sign(0) * (p.x - ox)), app.fmt_len(app.axis_sign(1) * (p.y - oy)));
        painter.text(rect.left_bottom() + Vec2::new(12.0, -10.0), Align2::LEFT_BOTTOM, s, FontId::monospace(12.0), theme::MUTED());
    }
    painter.text(
        rect.right_bottom() + Vec2::new(-12.0, -10.0),
        Align2::RIGHT_BOTTOM,
        format!("grid {} mm · wheel zoom · drag a part to move it, elsewhere to pan · double-click fit · right-click menu", minor),
        FontId::proportional(11.0),
        theme::MUTED().gamma_multiply(0.7),
    );
    if app.job.is_none() {
        // On the bed: it moves and zooms with it.
        let size = (bed.width() * 0.032).min(bed.height() * 0.12).min(64.0);
        if size >= 6.0 {
            painter.text(bed.center(), Align2::CENTER_CENTER, "Open or drop a DXF / PLT / G-code / 2D file", FontId::proportional(size), theme::MUTED());
        }
    }

    // Context menu at the right-click point.
    let menu_id = resp.id.with("menu_pt");
    if resp.secondary_clicked() {
        if let Some(p) = resp.interact_pointer_pos() {
            let mm = xf.to_mm(p);
            ui.ctx().data_mut(|d| d.insert_temp(menu_id, mm));
        }
    }
    let busy = app.busy();
    resp.context_menu(|ui| {
        let Some(p) = ui.ctx().data(|d| d.get_temp::<Point>(menu_id)) else { return };
        ui.label(egui::RichText::new(format!("X {:.1}  Y {:.1} (machine)", app.mach_shown(0, p.x), app.mach_shown(1, p.y))).small().color(theme::MUTED()));
        // Heads: one button for the torch alone, else a submenu.
        let heads: Vec<super::Tool> = super::Tool::ALL
            .into_iter()
            .filter(|&t| t == super::Tool::Torch || (app.offset_of(t) != [0.0, 0.0] && app.tool_enabled(t)))
            .collect();
        if heads.len() == 1 {
            if ui.add_enabled(!busy, egui::Button::new(super::i18n::t("Move torch here"))).clicked() {
                app.move_head_to(super::Tool::Torch, p);
                ui.close();
            }
        } else {
            ui.add_enabled_ui(!busy, |ui| {
                ui.menu_button(super::i18n::t("Move here"), |ui| {
                    for t in heads {
                        if ui.button(t.label()).clicked() {
                            app.move_head_to(t, p);
                            ui.close();
                        }
                    }
                });
            });
        }
        let near = app.job.as_ref().and_then(|_| app.nearest_path(p));
        if let Some(i) = near {
            if ui
                .add_enabled(!busy, egui::Button::new(format!("Cut path {} only", i + 1)))
                .on_hover_text("Cut just this path now – e.g. once more after a bad cut – without going on to the others")
                .clicked()
            {
                app.cut_only(i);
                ui.close();
            }
            if ui.add_enabled(!busy, egui::Button::new(super::i18n::t("Start from this path"))).on_hover_text("The next Start begins here").clicked() {
                app.start_path = i;
                ui.close();
            }
        }
        if app.job.is_some() {
            let [ox, oy, _] = app.work_offset;
            let pj = Point::new(p.x - ox, p.y - oy);
            ui.separator();
            // ---- This path
            let near_pl = app.nearest_planned(pj);
            let near_ign = app.nearest_ignored(pj);
            let title = match near_pl {
                Some((i, _)) => format!("Path {}", i + 1),
                None => "Path".into(),
            };
            ui.add_enabled_ui(!busy, |ui| {
                ui.menu_button(title, |ui| {
                    if ui.button(super::i18n::t("Pierce here")).on_hover_text("The nearest contour starts at this point").clicked() {
                        app.set_pierce_point(pj);
                        ui.close();
                    }
                    if ui.button(super::i18n::t("Flip lead side")).on_hover_text("Inside / outside: for a contour taken for a hole but is a part, or the other way round").clicked() {
                        app.edit_nearest(pj, |e| e.flip_side = !e.flip_side);
                        ui.close();
                    }
                    let edited = near_pl.and_then(|(i, _)| {
                        let j = app.job.as_ref()?;
                        let (k, src) = (j.owner[i], j.cam[i].src);
                        app.parts.get(k)?.edits.get(&src).map(|e| e.start.is_some() || e.flip_side)
                    });
                    if edited == Some(true) && ui.button("Undo pierce / lead changes").clicked() {
                        app.snapshot();
                        app.edit_nearest(pj, |e| {
                            e.start = None;
                            e.flip_side = false;
                        });
                        ui.close();
                    }
                    match (near_pl, near_ign) {
                        (_, Some((ii, di))) if near_pl.is_none_or(|(_, d)| di < d) => {
                            if ui.button(super::i18n::t("Enable (cut it again)")).on_hover_text("This path is ignored (dashed)").clicked() {
                                app.enable_ignored(ii);
                                ui.close();
                            }
                        }
                        (Some(_), _) => {
                            if ui.button(super::i18n::t("Ignore (don't cut it)")).on_hover_text("It stays on the sheet, dashed. Right-click it again to enable it.").clicked() {
                                app.snapshot();
                                app.edit_nearest(pj, |e| e.skip = true);
                                ui.close();
                            }
                        }
                        _ => {}
                    }
                    layer_menu(app, ui, pj, busy);
                });
            });
            // ---- This part
            if let Some(k) = app.part_at(pj) {
                let name = app.parts[k].name.clone();
                ui.add_enabled_ui(!busy, |ui| {
                    ui.menu_button(format!("Part {}: {name}", k + 1), |ui| {
                        ui.horizontal(|ui| {
                            for (label, tip, deg, mirror) in [
                                ("⟲ 90°", "Rotate 90° counter-clockwise", 90.0, false),
                                ("⟳ 90°", "Rotate 90° clockwise", -90.0, false),
                                ("⇔", "Mirror left ↔ right", 0.0, true),
                                ("⇕", "Mirror top ↕ bottom", 180.0, true),
                            ] {
                                if ui.button(label).on_hover_text(tip).clicked() {
                                    app.turn_part(k, deg, mirror);
                                    ui.close();
                                }
                            }
                        });
                        let head = app.snap_head.label().to_lowercase();
                        if ui.button(format!("Corner to the {head}")).on_hover_text("Snap the part's corner to where the head is").clicked() {
                            app.snap_part(k, Anchor::Grid(0, 0));
                            ui.close();
                        }
                        if ui.button(format!("Centre to the {head}")).clicked() {
                            app.snap_part(k, Anchor::Grid(1, 1));
                            ui.close();
                        }
                        if app.parts.len() > 1 && ui.add_enabled(k > 0, egui::Button::new("Cut it first")).clicked() {
                            app.snapshot();
                            let part = app.parts.remove(k);
                            app.parts.insert(0, part);
                            app.select_only(0);
                            app.start_path = 0;
                            app.rebuild_job();
                            ui.close();
                        }
                        if ui.button(super::i18n::t("Duplicate   Ctrl+D")).clicked() {
                            if !app.is_sel(k) {
                                app.select_only(k);
                            }
                            let ctx = ui.ctx().clone();
                            app.copy_selected(&ctx);
                            app.paste();
                            ui.close();
                        }
                        let n_sel = app.selection().len();
                        if n_sel > 1 && app.is_sel(k) && ui.button(format!("Group the {n_sel} selected")).clicked() {
                            app.group_selected();
                            ui.close();
                        }
                        if app.parts[k].group.is_some() && ui.button(super::i18n::t("Ungroup")).clicked() {
                            if !app.is_sel(k) {
                                app.select_only(k);
                            }
                            app.ungroup_selected();
                            ui.close();
                        }
                        if app.parts[k].raw.len() > 1 {
                            ui.menu_button(super::i18n::t("Break apart"), |ui| {
                                let shapes = app.break_plan(k, false).len();
                                if ui
                                    .add_enabled(shapes > 1, egui::Button::new(format!("Into shapes ({shapes})")))
                                    .on_hover_text("Each outline with the holes inside it becomes its own part")
                                    .clicked()
                                {
                                    app.break_apart(k, false);
                                    ui.close();
                                }
                                let paths = app.parts[k].raw.len();
                                if ui
                                    .button(format!("Every path on its own ({paths})"))
                                    .on_hover_text("Each line its own part. Careful: a hole on its own is cut like an outline (leads outside)")
                                    .clicked()
                                {
                                    app.break_apart(k, true);
                                    ui.close();
                                }
                            });
                        }
                        ui.separator();
                        if ui.button(super::i18n::t("Remove")).clicked() {
                            app.remove_part(k);
                            ui.close();
                        }
                        let n = app.selection().len();
                        if n > 1 && app.is_sel(k) && ui.button(format!("Remove the {n} selected   Del")).clicked() {
                            app.delete_selected();
                            ui.close();
                        }
                    });
                });
            }
            // ---- Material outline
            ui.menu_button(super::i18n::t("Material corners"), |ui| {
                let oh = app.outline_head();
                if ui.button(format!("Mark a corner here (M) – {}", oh.label().to_lowercase())).on_hover_text(format!("Marks the corner where the {} points now. Move to each corner of the sheet and press M.", oh.label().to_lowercase())).clicked() {
                    app.mark_material_corner();
                    ui.close();
                }
                let heads = app.snap_heads();
                if heads.len() > 1 {
                    ui.menu_button("Mark with", |ui| {
                        for t in heads {
                            if ui.radio(oh == t, t.label()).clicked() {
                                app.cfg.ui.outline_head = t.label().into();
                                app.save_cfg();
                                ui.close();
                            }
                        }
                    });
                }
                if !app.material_pts.is_empty() {
                    if ui.button("Undo the last corner").clicked() {
                        app.material_pts.pop();
                        ui.close();
                    }
                    if ui.button("Clear the outline").clicked() {
                        app.material_pts.clear();
                        ui.close();
                    }
                    if app.material_pts.len() >= 2 && ui.add_enabled(!busy, egui::Button::new("Nest parts in it…")).clicked() {
                        app.nest.open = true;
                        ui.close();
                    }
                }
            });
            ui.add_enabled_ui(!busy, |ui| {
                ui.menu_button(super::i18n::t("Trace the outline"), |ui| {
                    for t in app.snap_heads() {
                        if ui.button(t.label()).on_hover_text(format!("Run the {} round the outline of the job (no cutting)", t.label().to_lowercase())).clicked() {
                            app.trace_outline(t);
                            ui.close();
                        }
                    }
                });
            });
        }
        if app.hmap.is_some() && app.hmap_run.is_none() && ui.add_enabled(!busy, egui::Button::new("Remove height map")).clicked() {
            app.clear_hmap();
            ui.close();
        }
        ui.separator();
        ui.menu_button(super::i18n::t("View"), |ui| {
            let mut show = app.cfg.ui.show_head_areas;
            if ui.checkbox(&mut show, "Head work areas").on_hover_text("Where the torch, scriber and marker can reach, and the area every head can").changed() {
                app.cfg.ui.show_head_areas = show;
                let _ = app.cfg.save(&app.cfg_path);
            }
            let mut hm = app.cfg.height_map.show;
            if app.hmap.is_some() && ui.checkbox(&mut hm, "Height map points").changed() {
                app.cfg.height_map.show = hm;
                app.save_cfg();
            }
            if ui.button(super::i18n::t("Fit view")).clicked() {
                app.view.needs_fit = true;
                ui.close();
            }
        });
    });
}
/// "Layer" submenu: put the nearest path, its part or the selected parts on
/// another layer. A new layer's name is typed in its own small window (a
/// text box inside a menu closes the menu on the first click).
fn layer_menu(app: &mut App, ui: &mut egui::Ui, pj: Point, busy: bool) {
    let Some((k, i, _)) = app.nearest_raw(pj) else { return };
    let Some(cur) = app.parts.get(k).and_then(|p| p.raw.get(i)).map(|p| p.layer.clone()) else { return };
    let sel = app.selection();
    let whole: Vec<usize> = if app.is_sel(k) && sel.len() > 1 { sel } else { vec![k] };
    let part_paths: Vec<(usize, usize)> = whole.iter().flat_map(|&p| (0..app.parts[p].raw.len()).map(move |r| (p, r))).collect();
    let layers = app.job.as_ref().map(|j| j.layers.clone()).unwrap_or_default();
    let what = if whole.len() > 1 { format!("The {} selected parts", whole.len()) } else { "Whole part".to_string() };
    ui.add_enabled_ui(!busy, |ui| {
        ui.menu_button(format!("Layer: {cur}"), |ui| {
            ui.label(egui::RichText::new("This path").small().color(theme::MUTED()));
            for l in &layers {
                let mark = if *l == cur { "● " } else { "" };
                if ui.button(format!("{mark}{l}")).clicked() {
                    app.set_layer(&[(k, i)], l);
                    ui.close();
                }
            }
            ui.separator();
            ui.menu_button(what.clone(), |ui| {
                for l in &layers {
                    if ui.button(l.as_str()).clicked() {
                        app.set_layer(&part_paths, l);
                        ui.close();
                    }
                }
            });
            ui.separator();
            if ui.button("New layer…").clicked() {
                app.layer_new = Some(LayerNew { path: (k, i), parts: part_paths.clone(), what: what.clone(), whole: false, name: String::new() });
                ui.close();
            }
        });
    });
}

/// The "New layer" window.
pub struct LayerNew {
    path: (usize, usize),
    parts: Vec<(usize, usize)>,
    what: String,
    whole: bool,
    name: String,
}

pub fn layer_new_window(app: &mut App, ctx: &egui::Context) {
    let Some(n) = &mut app.layer_new else { return };
    let mut go = false;
    let mut close = false;
    egui::Window::new("New layer").collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
        let r = ui.add(egui::TextEdit::singleline(&mut n.name).hint_text("Layer name").desired_width(220.0));
        if !r.has_focus() && n.name.is_empty() {
            r.request_focus();
        }
        go = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        ui.horizontal(|ui| {
            ui.radio_value(&mut n.whole, false, "This path");
            ui.radio_value(&mut n.whole, true, n.what.as_str());
        });
        ui.horizontal(|ui| {
            go |= ui.add_enabled(!n.name.trim().is_empty(), egui::Button::new("OK")).clicked();
            close = ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape));
        });
    });
    if go && !n.name.trim().is_empty() {
        let targets = if n.whole { n.parts.clone() } else { vec![n.path] };
        let name = n.name.clone();
        app.layer_new = None;
        app.set_layer(&targets, &name);
    } else if close {
        app.layer_new = None;
    }
}
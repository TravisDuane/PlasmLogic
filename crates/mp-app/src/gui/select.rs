//! Several selected parts, clipboard, undo and the canvas keyboard shortcuts.
//!
//! `sel` stays the part whose scale / anchor controls show; `picked` holds the
//! other selected parts. Anything that reorders or removes parts clears
//! `picked` (indices would shift).

use super::*;

/// Text put on the system clipboard by Copy, so Ctrl+V comes back to us as a
/// paste event (egui only reports a paste when the clipboard holds text).
const CLIP_MARK: &str = "PlasmLogic parts";
const UNDO_DEPTH: usize = 40;

impl App {
    pub fn is_sel(&self, k: usize) -> bool {
        !self.desel && k < self.parts.len() && (k == self.sel || self.picked.contains(&k))
    }

    /// Selected parts in cut order.
    pub fn selection(&self) -> Vec<usize> {
        if self.parts.is_empty() || self.desel {
            return vec![];
        }
        let mut v: Vec<usize> = self.picked.iter().copied().filter(|&k| k < self.parts.len()).collect();
        if !v.contains(&self.sel) {
            v.push(self.sel);
        }
        v.sort_unstable();
        v
    }

    pub fn select_only(&mut self, k: usize) {
        self.desel = false;
        self.sel = k;
        self.picked.clear();
        self.pick_group(k);
    }

    /// Add `k` to the selection and make it the one the controls show.
    pub fn select_add(&mut self, k: usize) {
        if std::mem::take(&mut self.desel) {
            self.picked.clear();
            self.sel = k;
        }
        if k != self.sel && !self.parts.is_empty() {
            self.picked.insert(self.sel);
        }
        self.picked.remove(&k);
        self.sel = k;
        self.pick_group(k);
    }

    /// The other parts of `k`'s group go into the selection with it.
    fn pick_group(&mut self, k: usize) {
        for o in self.group_of(k) {
            if o != self.sel {
                self.picked.insert(o);
            }
        }
    }

    /// Parts in the same group as `k` (just `k` when it has none).
    pub fn group_of(&self, k: usize) -> Vec<usize> {
        match self.parts.get(k).and_then(|p| p.group) {
            Some(g) => (0..self.parts.len()).filter(|&o| self.parts[o].group == Some(g)).collect(),
            None => vec![k],
        }
    }

    /// The selected parts become one group (selected and moved together).
    pub fn group_selected(&mut self) {
        let ks = self.selection();
        if ks.len() < 2 {
            return;
        }
        self.snapshot();
        let g = self.parts.iter().filter_map(|p| p.group).max().map_or(1, |m| m + 1);
        for &k in &ks {
            self.parts[k].group = Some(g);
        }
        self.toast(format!("Grouped {} parts", ks.len()));
    }

    /// The selected parts leave their groups.
    pub fn ungroup_selected(&mut self) {
        let ks = self.selection();
        if !ks.iter().any(|&k| self.parts[k].group.is_some()) {
            return;
        }
        self.snapshot();
        for &k in &ks {
            self.parts[k].group = None;
        }
        self.toast("Ungrouped");
    }

    /// How part `k` would break apart: lists of its raw path indices. By
    /// shape (`singles` false): each outline with the holes and marks inside
    /// it; else every path on its own.
    pub fn break_plan(&self, k: usize, singles: bool) -> Vec<Vec<usize>> {
        let Some(part) = self.parts.get(k) else { return vec![] };
        let raw = &part.raw;
        if singles {
            return (0..raw.len()).map(|i| vec![i]).collect();
        }
        let inside = |poly: &[Point], q: Point| {
            let mut c = false;
            for w in poly.windows(2) {
                let (a, b) = (w[0], w[1]);
                if (a.y > q.y) != (b.y > q.y) && q.x < (b.x - a.x) * (q.y - a.y) / (b.y - a.y) + a.x {
                    c = !c;
                }
            }
            c
        };
        let area = |p: &Polyline| p.bounds().map_or(0.0, |(lo, hi)| (hi.x - lo.x) * (hi.y - lo.y));
        // The smallest closed path around each path's first point.
        let parent: Vec<Option<usize>> = (0..raw.len())
            .map(|j| {
                let q = raw[j].pts.first().copied()?;
                (0..raw.len())
                    .filter(|&i| i != j && raw[i].is_closed(1e-6) && area(&raw[i]) > area(&raw[j]) && inside(&raw[i].pts, q))
                    .min_by(|&a, &b| area(&raw[a]).total_cmp(&area(&raw[b])))
            })
            .collect();
        let root = |mut j: usize| {
            let mut n = 0;
            while let Some(p) = parent[j] {
                j = p;
                n += 1;
                if n > raw.len() {
                    break;
                }
            }
            j
        };
        let mut out: Vec<(usize, Vec<usize>)> = vec![];
        for j in 0..raw.len() {
            let r = root(j);
            match out.iter_mut().find(|(rr, _)| *rr == r) {
                Some((_, v)) => v.push(j),
                None => out.push((r, vec![j])),
            }
        }
        out.into_iter().map(|(_, v)| v).collect()
    }

    /// Break part `k` into several parts (see `break_plan`), each staying
    /// exactly where it was.
    pub fn break_apart(&mut self, k: usize, singles: bool) {
        let plan = self.break_plan(k, singles);
        if plan.len() < 2 {
            self.toast("Nothing to break apart: it is one shape");
            return;
        }
        self.snapshot();
        let part = self.parts.remove(k);
        let origin = Point::new(part.place.x - part.shift.x, part.place.y - part.shift.y);
        let n = plan.len();
        for (m, idx) in plan.into_iter().enumerate().rev() {
            let raw: Vec<Polyline> = idx.iter().map(|&i| part.raw[i].clone()).collect();
            let mut layers: Vec<String> = vec![];
            for p in &raw {
                if !layers.contains(&p.layer) {
                    layers.push(p.layer.clone());
                }
            }
            let edits = idx.iter().enumerate().filter_map(|(new, old)| part.edits.get(old).map(|e| (new, *e))).collect();
            self.parts.insert(
                k,
                Part {
                    name: format!("{} #{}", part.name, m + 1),
                    raw,
                    layers,
                    edits,
                    anchor: Anchor::AsDrawn,
                    place: origin,
                    shift: Point::default(),
                    group: None,
                    ..part.clone()
                },
            );
        }
        self.sel = k;
        self.desel = false;
        self.picked = (k + 1..k + n).collect();
        self.start_path = 0;
        self.rebuild_job();
        self.toast(format!("Broke {} into {n} parts", part.name));
    }

    /// Head the material corners are marked with (Torch, Laser or Camera).
    pub fn outline_head(&self) -> Tool {
        Tool::from_label(&self.cfg.ui.outline_head).filter(|t| self.snap_heads().contains(t)).unwrap_or(self.snap_head)
    }

    /// "M": a corner of the material where the outline head (torch, laser or
    /// camera) points now. The corners make an outline on the sheet with its size.
    pub fn mark_material_corner(&mut self) {
        let t = self.outline_head();
        let o = self.offset_of(t);
        let p = Point::new(self.st.pos[0] + o[0], self.st.pos[1] + o[1]);
        if self.material_pts.last().is_some_and(|q| q.dist(p) < 0.5) {
            self.toast("That corner is marked already: move to the next one");
            return;
        }
        self.material_pts.push(p);
        let n = self.material_pts.len();
        let size = self.material_size().map_or(String::new(), |(w, h)| format!(" – {} × {}", self.fmt_len(w), self.fmt_len(h)));
        self.toast(format!("Material corner {n} marked ({}){size}", t.label().to_lowercase()));
    }

    /// Width and height of the marked material (its box), once there are 2+ corners.
    pub fn material_size(&self) -> Option<(f64, f64)> {
        let b = mp_core::geom::bounds(self.material_pts.iter().copied())?;
        (self.material_pts.len() >= 2).then(|| (b.1.x - b.0.x, b.1.y - b.0.y))
    }

    /// Select the parts wholly inside the rectangle `a`–`b` (work
    /// coordinates); `add` keeps the selection there is.
    pub fn select_box(&mut self, a: Point, b: Point, add: bool) {
        let (lo, hi) = (Point::new(a.x.min(b.x), a.y.min(b.y)), Point::new(a.x.max(b.x), a.y.max(b.y)));
        let hit: Vec<usize> = (0..self.parts.len())
            .filter(|&k| {
                let (plo, phi) = self.parts[k].bbox;
                plo.x >= lo.x && phi.x <= hi.x && plo.y >= lo.y && phi.y <= hi.y
            })
            .collect();
        if !add {
            self.picked.clear();
        }
        let Some(&first) = hit.first() else { return };
        if !add {
            self.sel = first;
        }
        for k in hit {
            self.select_add(k);
        }
    }

    /// Shift-click: add `k`, or take it out again if it is selected.
    pub fn select_toggle(&mut self, k: usize) {
        if !self.is_sel(k) {
            self.select_add(k);
        } else if k == self.sel {
            // Hand the controls to another selected part, if any.
            if let Some(&o) = self.picked.iter().next() {
                self.picked.remove(&o);
                self.sel = o;
            }
        } else {
            self.picked.remove(&k);
        }
    }

    /// Select parts `a..=b` (list Shift-click).
    pub fn select_range(&mut self, a: usize, b: usize) {
        self.desel = false;
        let (lo, hi) = (a.min(b), a.max(b));
        for k in lo..=hi {
            self.picked.insert(k);
        }
        self.picked.remove(&b);
        self.sel = b;
    }

    pub fn select_all(&mut self) {
        self.desel = false;
        self.picked = (0..self.parts.len()).filter(|&k| k != self.sel).collect();
    }

    /// Remember the parts as they are now, before a change (Ctrl+Z).
    pub fn snapshot(&mut self) {
        self.undo.push((self.parts.clone(), self.sel));
        if self.undo.len() > UNDO_DEPTH {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    fn restore(&mut self, from_undo: bool) {
        let (src, dst) = if from_undo { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        let Some((parts, sel)) = src.pop() else {
            self.toast(if from_undo { "Nothing to undo" } else { "Nothing to redo" });
            return;
        };
        dst.push((std::mem::replace(&mut self.parts, parts), self.sel));
        self.sel = sel;
        self.desel = false;
        self.picked.clear();
        self.drag_part = None;
        self.start_path = 0;
        self.rebuild_job();
        self.toast(if from_undo { "Undone" } else { "Redone" });
    }

    /// Union of the boxes of parts `ks` (work coordinates).
    pub fn group_bbox(&self, ks: &[usize]) -> Option<(Point, Point)> {
        let mut it = ks.iter().filter_map(|&k| self.parts.get(k)).map(|p| p.bbox);
        let first = it.next()?;
        Some(it.fold(first, |(a, b), (c, d)| {
            (Point::new(a.x.min(c.x), a.y.min(c.y)), Point::new(b.x.max(d.x), b.y.max(d.y)))
        }))
    }

    /// Clamp a move of parts `ks` by `d` [mm] so they stay inside the
    /// soft-limit area (per axis, when the group fits at all).
    pub fn clamp_group_move(&self, ks: &[usize], d: Point) -> Point {
        let Some((lo, hi)) = self.group_bbox(ks) else { return d };
        let [ox, oy, _] = self.work_offset;
        let axis = |d: f64, lo: f64, hi: f64, min: f64, max: f64| if hi - lo > max - min { d } else { d.clamp(min - lo, max - hi) };
        Point::new(
            axis(d.x, lo.x, hi.x, self.cfg.x.soft_min - ox, self.cfg.x.soft_max - ox),
            axis(d.y, lo.y, hi.y, self.cfg.y.soft_min - oy, self.cfg.y.soft_max - oy),
        )
    }

    /// Move parts `ks` by `d` [mm] (one undo step).
    pub fn move_parts(&mut self, ks: &[usize], d: Point) {
        if ks.is_empty() || (d.x.abs() < 1e-9 && d.y.abs() < 1e-9) {
            return;
        }
        self.snapshot();
        for &k in ks {
            if let Some(p) = self.parts.get_mut(k) {
                p.place.x += d.x;
                p.place.y += d.y;
            }
        }
        self.rebuild_job();
    }

    pub fn delete_selected(&mut self) {
        let ks = self.selection();
        if ks.is_empty() {
            return;
        }
        self.snapshot();
        let what = if ks.len() == 1 { self.parts[ks[0]].name.clone() } else { format!("{} parts", ks.len()) };
        for &k in ks.iter().rev() {
            self.parts.remove(k);
        }
        self.sel = ks[0].min(self.parts.len().saturating_sub(1));
        self.picked.clear();
        self.start_path = 0;
        self.rebuild_job();
        self.toast(format!("Removed {what} (Ctrl+Z brings it back)"));
    }

    pub fn copy_selected(&mut self, ctx: &egui::Context) -> usize {
        let ks = self.selection();
        self.clipboard = ks.iter().map(|&k| self.parts[k].clone()).collect();
        ctx.copy_text(format!("{CLIP_MARK}: {}", self.clipboard.len()));
        self.clipboard.len()
    }

    /// Add the clipboard's parts next to the job (right of it, else above)
    /// and select them.
    pub fn paste(&mut self) {
        if self.clipboard.is_empty() {
            return;
        }
        let mut new = self.clipboard.clone();
        let (glo, ghi) = new.iter().map(|p| p.bbox).reduce(|(a, b), (c, d)| {
            (Point::new(a.x.min(c.x), a.y.min(c.y)), Point::new(b.x.max(d.x), b.y.max(d.y)))
        }).unwrap();
        let target = match self.job.as_ref().map(|j| j.bbox) {
            None => self.snap_point(),
            Some((lo, hi)) => {
                let gap = 10.0;
                let x_max = self.cfg.x.soft_max - self.work_offset[0];
                if hi.x + gap + (ghi.x - glo.x) <= x_max { Point::new(hi.x + gap, lo.y) } else { Point::new(lo.x, hi.y + gap) }
            }
        };
        let d = Point::new(target.x - glo.x, target.y - glo.y);
        for p in &mut new {
            p.place.x += d.x;
            p.place.y += d.y;
        }
        self.snapshot();
        let first = self.parts.len();
        let n = new.len();
        self.parts.extend(new);
        self.sel = first;
        self.desel = false;
        self.picked = (first + 1..first + n).collect();
        self.start_path = 0;
        self.rebuild_job();
        self.view.needs_fit = true;
        self.toast(format!("Pasted {n} part{}", if n == 1 { "" } else { "s" }));
    }

    /// Keyboard shortcuts for the parts on the sheet (not while the machine
    /// runs a job, and not while a text field has the keyboard).
    pub fn part_shortcuts(&mut self, ctx: &egui::Context) {
        use egui::{Event, Key, Modifiers};
        if self.busy() {
            return;
        }
        let events = ctx.input(|i| i.events.clone());
        let mut copy = false;
        let mut cut = false;
        let mut paste = false;
        for e in &events {
            match e {
                Event::Copy => copy = true,
                Event::Cut => cut = true,
                Event::Paste(t) if t.starts_with(CLIP_MARK) => paste = true,
                _ => {}
            }
        }
        let k = |m: Modifiers, key: Key| ctx.input_mut(|i| i.consume_key(m, key));
        let has_parts = !self.parts.is_empty();

        if (copy || cut) && has_parts {
            let n = self.copy_selected(ctx);
            if cut {
                self.delete_selected();
            } else {
                self.toast(format!("Copied {n} part{}", if n == 1 { "" } else { "s" }));
            }
        }
        if paste {
            self.paste();
        }
        if k(Modifiers::COMMAND, Key::D) && has_parts {
            self.copy_selected(ctx);
            self.paste();
        }
        if k(Modifiers::COMMAND, Key::A) && has_parts {
            self.select_all();
            self.toast(format!("{} parts selected", self.parts.len()));
        }
        if k(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z) || k(Modifiers::COMMAND, Key::Y) {
            self.restore(false);
        } else if k(Modifiers::COMMAND, Key::Z) {
            self.restore(true);
        }
        if k(Modifiers::COMMAND | Modifiers::SHIFT, Key::G) && has_parts {
            self.ungroup_selected();
        } else if k(Modifiers::COMMAND, Key::G) && has_parts {
            self.group_selected();
        }
        if k(Modifiers::COMMAND, Key::O) {
            self.open_dialog();
        }
        if (k(Modifiers::NONE, Key::Delete) || k(Modifiers::NONE, Key::Backspace)) && has_parts {
            self.delete_selected();
        }
        if k(Modifiers::NONE, Key::F) {
            self.view.needs_fit = true;
        }
        if k(Modifiers::NONE, Key::M) {
            self.mark_material_corner();
        }
        if has_parts && !self.picked.is_empty() && ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.picked.clear();
        }
        // Ctrl+arrows nudge the selection 1 mm, Ctrl+Shift+arrows 10 mm
        // (plain arrows jog the machine).
        let nudge = ctx.input(|i| {
            if !i.modifiers.command {
                return None;
            }
            let step = if i.modifiers.shift { 10.0 } else { 1.0 };
            let p = |key: Key| i.key_pressed(key) as i8 as f64;
            let d = Point::new(
                (p(Key::ArrowRight) - p(Key::ArrowLeft)) * step,
                (p(Key::ArrowUp) - p(Key::ArrowDown)) * step,
            );
            (d.x != 0.0 || d.y != 0.0).then_some(d)
        });
        if let (Some(d), true) = (nudge, has_parts) {
            let ks = self.selection();
            let d = self.clamp_group_move(&ks, d);
            self.move_parts(&ks, d);
        }
    }
}

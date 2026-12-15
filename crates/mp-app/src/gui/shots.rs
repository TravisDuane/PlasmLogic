//! Screenshots for the manual (PLASMLOGIC_SHOTS=<folder>, simulation only).
//! Steps through the main screen, a running job and the settings pages, saves
//! each as a PNG of PlasmLogic's own window, then closes.

use super::App;
use eframe::egui;
use std::path::PathBuf;
use std::time::Instant;

pub struct Shots {
    dir: PathBuf,
    step: usize,
    since: Instant,
    /// Screenshot asked for, waiting for its picture.
    asked: Option<std::sync::mpsc::Receiver<std::sync::Arc<egui::ColorImage>>>,
}

impl Shots {
    pub fn from_env() -> Option<Shots> {
        let dir = PathBuf::from(std::env::var_os("PLASMLOGIC_SHOTS")?);
        let _ = std::fs::create_dir_all(&dir);
        Some(Shots { dir, step: 0, since: Instant::now(), asked: None })
    }
}

/// One step: what to set up, how long to wait, the picture's name.
struct Step {
    name: &'static str,
    wait: f64,
    setup: fn(&mut App),
}

fn tab(app: &mut App, t: super::settings::Tab) {
    app.cfg.ui.advanced = true;
    app.open_settings();
    if let Some(d) = app.settings.as_mut() {
        d.cfg.ui.advanced = true;
        d.tab = t;
    }
}

const STEPS: &[Step] = &[
    Step { name: "", wait: 12.0, setup: |a| a.home(&[]) },
    Step { name: "", wait: 16.0, setup: |a| {
        a.machine.send(crate::machine::Cmd::MoveTo { target: [Some(400.0), Some(350.0), None], feed: 6000.0 });
    } },
    Step { name: "01-main-screen", wait: 2.0, setup: |a| {
        if a.parts.is_empty() {
            if let Some(f) = std::env::args().nth(1) {
                a.load_file(std::path::Path::new(&f));
            }
        }
        if let Some(p) = a.parts.get_mut(0) {
            p.scale = 3.0;
        }
        a.rebuild_job();
        a.snap_part(0, super::Anchor::Grid(1, 1));
        a.rebuild_job();
    } },
    Step { name: "", wait: 0.2, setup: |a| a.start_job() },
    Step { name: "02-warning-screen", wait: 4.0, setup: |_| {} },
    // RUN on the warning screen.
    Step { name: "", wait: 0.2, setup: |a| {
        a.warn_open.clear();
        a.warn_shown = None;
        a.machine.send(crate::machine::Cmd::Resume);
    } },
    Step { name: "02-cutting", wait: 22.0, setup: |_| {} },
    Step { name: "03-settings-machine", wait: 1.5, setup: |a| {
        a.machine.send(crate::machine::Cmd::Stop);
        tab(a, super::settings::Tab::Machine)
    } },
    Step { name: "04-settings-electronics", wait: 1.0, setup: |a| tab(a, super::settings::Tab::Electronics) },
    Step { name: "05-settings-functions", wait: 1.0, setup: |a| tab(a, super::settings::Tab::Functions) },
    Step { name: "06-settings-io-macros", wait: 1.0, setup: |a| tab(a, super::settings::Tab::Io) },
    Step { name: "07-settings-logic", wait: 1.0, setup: |a| tab(a, super::settings::Tab::Logic) },
    Step { name: "08-settings-fkeys", wait: 1.0, setup: |a| tab(a, super::settings::Tab::FKeys) },
    Step { name: "09-settings-controllers", wait: 1.0, setup: |a| tab(a, super::settings::Tab::Gamepad) },
    Step { name: "10-settings-camera", wait: 1.0, setup: |a| tab(a, super::settings::Tab::Camera) },
    Step { name: "11-settings-limits", wait: 1.0, setup: |a| tab(a, super::settings::Tab::Limits) },
    Step { name: "12-settings-expander", wait: 1.0, setup: |a| tab(a, super::settings::Tab::Expander) },
    Step { name: "13-settings-software", wait: 1.0, setup: |a| tab(a, super::settings::Tab::Software) },
    Step { name: "14-height-map", wait: 1.5, setup: |a| {
        a.settings = None;
        a.cfg.height_map.enabled = true;
        a.hmap_open = true;
    } },
    Step { name: "15-debug", wait: 1.5, setup: |a| {
        a.hmap_open = false;
        a.cfg.ui.advanced = true;
        a.cfg.ui.debug = true;
    } },
    Step { name: "16-first-run-setup", wait: 1.5, setup: |a| {
        a.cfg.ui.debug = false;
        a.setup = Some(super::setup::Setup::new(&a.cfg));
    } },
];

impl App {
    /// Run once per frame while taking screenshots.
    pub(super) fn shots_tick(&mut self, ctx: &egui::Context) {
        let Some(mut s) = self.shots.take() else { return };
        ctx.request_repaint();
        // A picture came back: save it.
        if let Some(rx) = &s.asked {
            let name = STEPS[s.step].name;
            if let Ok(img) = rx.try_recv() {
                let [w, h] = img.resolution();
                let bytes: Vec<u8> = img.pixels().iter().flat_map(|c| [c.r(), c.g(), c.b(), 255]).collect();
                if let Some(buf) = image::RgbaImage::from_raw(w as u32, h as u32, bytes) {
                    let _ = buf.save(s.dir.join(format!("{name}.png")));
                }
                s.asked = None;
                s.step += 1;
                s.since = Instant::now();
            }
            self.shots = Some(s);
            return;
        }
        let Some(step) = STEPS.get(s.step) else {
            self.machine.send(crate::machine::Cmd::Stop);
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        };
        // Set the step up on its first frame.
        if s.since.elapsed().as_secs_f64() < 0.0001 || self.shots_setup != s.step {
            self.shots_setup = s.step;
            (step.setup)(self);
            s.since = Instant::now();
        }
        if s.since.elapsed().as_secs_f64() >= step.wait {
            if step.name.is_empty() {
                s.step += 1;
                s.since = Instant::now();
            } else {
                let (tx, rx) = std::sync::mpsc::channel();
                s.asked = Some(rx);
                ctx.request_screenshot(move |img| {
                    let _ = tx.send(img);
                });
            }
        }
        self.shots = Some(s);
    }
}

//! Nothing is drawn without a reason: not while nobody does anything, and not the scene when only the chrome changes.

use egui::pos2;
use rslicer_app::state::printer::camera_wait;
use rslicer_app::state::stage::Side;

use super::late::{click, is_online, until, with_printer};
use super::*;

/// How long until the next frame, if nobody does anything.
fn wait(harness: &Harness<'static, App>) -> Duration {
    harness.output().viewport_output[&egui::ViewportId::ROOT].repaint_delay
}

/// Draws until nothing asks for another frame at all. Messages leave after some seconds, and changed preferences are
/// written after one.
fn comes_to_rest(harness: &mut Harness<'static, App>, what: &str) {
    frames(harness, what, 2);
}

/// Draws until nothing moves, and returns how many frames it took. Something may still be due later.
fn frames_to_rest(harness: &mut Harness<'static, App>, what: &str) -> usize {
    frames(harness, what, 0)
}

fn frames(harness: &mut Harness<'static, App>, what: &str, mut late: u32) -> usize {
    for frame in 0..1200 {
        harness.step();
        match wait(harness) {
            wait if wait > Duration::from_secs(60) => return frame,
            wait if wait > Duration::from_millis(500) => {
                if late == 0 {
                    return frame;
                }
                late -= 1;
                std::thread::sleep(wait);
            }
            _ => {}
        }
    }
    panic!("{what}: {:?} causes {:?}", wait(harness), harness.ctx.repaint_causes());
}

fn redraws(harness: &mut Harness<'static, App>) -> u64 {
    harness.state_mut().shell.viewport().redraws()
}

/// A plate with something on it, and the pointer where it changes nothing.
fn calm(width: f32, height: f32) -> Harness<'static, App> {
    let mut harness = window(width, height);
    workspace(&mut harness).run(Command::AddCube);
    settle(&mut harness);
    comes_to_rest(&mut harness, "at first");
    harness
}

#[test]
fn every_place_comes_to_rest() {
    let mut harness = window(1300.0, 800.0);
    comes_to_rest(&mut harness, "an empty project");
    workspace(&mut harness).run(Command::AddCube);
    settle(&mut harness);
    comes_to_rest(&mut harness, "Prepare");
    let mut places = vec![Surface::Place(Place::Printers)];
    places.extend(
        [
            Sheet::Calibrate,
            Sheet::Preferences,
            Sheet::Library(LibraryTab::Printers),
            Sheet::Library(LibraryTab::Filaments),
            Sheet::Library(LibraryTab::Libraries),
        ]
        .map(Surface::Sheet),
    );
    for surface in places {
        let name = format!("{surface:?}");
        workspace(&mut harness).show(surface);
        comes_to_rest(&mut harness, &name);
        let before = redraws(&mut harness);
        harness.run_steps(5);
        assert_eq!(redraws(&mut harness), before, "{name}");
    }
    press(&mut harness, Modifiers::NONE, Key::Escape);
    workspace(&mut harness).show(Surface::Place(Place::Preview));
    settle(&mut harness);
    assert!(workspace(&mut harness).shows_toolpaths());
    comes_to_rest(&mut harness, "Preview");
}

#[test]
fn using_the_chrome_does_not_draw_the_scene_again() {
    let mut harness = calm(1300.0, 800.0);
    // Lists that open and close, a switch of tabs, and menus.
    let before = redraws(&mut harness);
    for (role, name) in [
        (Role::RadioButton, "All"),
        (Role::RadioButton, "Filament"),
        (Role::RadioButton, "Quality"),
        (Role::RadioButton, "Essentials"),
        (Role::Button, "Strength"),
        (Role::Button, "Strength"),
    ] {
        let at = harness.get_by_role_and_label(role, name).rect().center();
        harness.hover_at(at);
        harness.run_steps(3);
        harness.drag_at(at);
        harness.drop_at(at);
        harness.run_steps(3);
        frames_to_rest(&mut harness, name);
        assert_eq!(redraws(&mut harness), before, "{name}");
    }
    click(&mut harness, "Project menu");
    frames_to_rest(&mut harness, "a menu");
    press(&mut harness, Modifiers::NONE, Key::Escape);
    press(&mut harness, Modifiers::COMMAND, Key::K);
    harness.event(egui::Event::Text("wall".into()));
    harness.run_steps(3);
    press(&mut harness, Modifiers::NONE, Key::Escape);
    assert_eq!(redraws(&mut harness), before, "menus and the palette");
}

#[test]
fn what_moves_arrives() {
    let mut harness = calm(1300.0, 800.0);
    // A segment that slides, a dial that opens, and a panel that folds with the plate moving over: 170 and 250 ms at the
    // 60 frames a second of the tests, and a little for the frames that notice it.
    harness.get_by_role_and_label(Role::RadioButton, "All").click();
    assert!(frames_to_rest(&mut harness, "a segment") < 25);
    harness.get_by_role_and_label(Role::RadioButton, "Essentials").click();
    assert!(frames_to_rest(&mut harness, "a segment") < 25);
    harness.get_by_role_and_label(Role::Button, "Strength").click();
    assert!(frames_to_rest(&mut harness, "a dial") < 25);
    for side in [Side::Left, Side::Inspector] {
        let command = if side == Side::Left { Command::LeftPanel } else { Command::RightPanel };
        for _ in 0..2 {
            workspace(&mut harness).run(command);
            assert!(frames_to_rest(&mut harness, "a panel") < 40, "{side:?}");
        }
    }
}

#[test]
fn a_printer_that_reports_nothing_new_costs_no_frames() {
    let mut harness = with_printer("idle");
    until(&mut harness, "a connection", |app| is_online(app, "idle"));
    comes_to_rest(&mut harness, "a printer that is free");
    // Real time passes, in which only a report could ask for a frame.
    let frame = harness.ctx.cumulative_pass_nr();
    let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = asked.clone();
    harness.ctx.set_request_repaint_callback(move |_| {
        count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    });
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(harness.ctx.cumulative_pass_nr(), frame);
    let asked = asked.load(std::sync::atomic::Ordering::Relaxed);
    assert!(asked <= 1, "{asked} frames for a printer that does nothing");
}

#[test]
fn nothing_plays_and_no_camera_is_watched_in_a_window_that_nobody_sees() {
    let mut harness = calm(1300.0, 800.0);
    workspace(&mut harness).run(Command::Slice);
    settle(&mut harness);
    let is_playing = |harness: &mut Harness<'static, App>| {
        workspace(harness).layers_on_show().is_some_and(|shown| shown.is_playing)
    };
    workspace(&mut harness).show(Surface::Place(Place::Preview));
    settle(&mut harness);
    workspace(&mut harness).toggle_playing();
    harness.step();
    assert!(is_playing(&mut harness) && wait(&harness) == Duration::ZERO);
    let root = egui::ViewportId::ROOT;
    harness.input_mut().viewports.entry(root).or_default().minimized = Some(true);
    harness.step();
    assert!(!is_playing(&mut harness));
    frames_to_rest(&mut harness, "a print that does not play any more");

    let mut harness = with_printer("camera");
    until(&mut harness, "a connection", |app| is_online(app, "camera"));
    until(&mut harness, "a camera", |app| app.shell.printers.is_watching());
    let ctx = harness.ctx.clone();
    for _ in 0..60 {
        harness.state_mut().shell.work_unseen(&ctx);
        if !harness.state().shell.printers.is_watching() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("the camera is still watched");
}

#[test]
fn a_fresh_picture_needs_no_clock() {
    use rslicer_app::printers::Picture;
    let picture = |age: u64| Picture {
        image: Arc::new(egui::ColorImage::default()),
        taken: std::time::Instant::now() - Duration::from_secs(age),
        number: 1,
    };
    assert!(camera_wait(&picture(0)) > Duration::from_secs(4), "its age is not told yet");
    assert_eq!(camera_wait(&picture(9)), Duration::from_secs(1), "seconds are counted");
}

/// The pointer over the scene lights nothing up that is not there.
#[test]
fn pointing_at_nothing_draws_nothing() {
    let mut harness = calm(1300.0, 800.0);
    let before = redraws(&mut harness);
    for x in [420.0, 440.0, 460.0] {
        harness.hover_at(pos2(x, 640.0));
        harness.run_steps(3);
    }
    frames_to_rest(&mut harness, "the pointer beside the object");
    assert_eq!(redraws(&mut harness), before);
}

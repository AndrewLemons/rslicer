//! The window around the [`Shell`]: start-up, dialogs, the menu bar, and saving preferences.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use egui::ViewportCommand;
use rslicer_device::SecretStore;
use rslicer_presets::{Export, Kind, PresetKey};
use rslicer_ui::theme::{self, Mode, Theme};

use crate::engine;
use crate::printers::{Network, Printers};
use crate::state::customizing::{Accent, Contrast, Density, SystemTaste};
use crate::state::prefs::{Prefs, ThemeChoice, Window};
use crate::state::shelf::{Shelf, Task};
use crate::state::workspace::{Finished, Moment, Workspace};
use crate::view::{Shell, SystemRequest};

const MIN_SIZE: [f32; 2] = [900.0, 600.0];
const SAVE_DELAY: Duration = Duration::from_secs(1);
/// For this long after the start, changes of the layout are the system's and our own, not the user's.
const SETTLING: Duration = Duration::from_secs(2);

/// What the application is built from. Tests pass printers that exist only in memory.
pub struct Services {
    /// The presets.
    pub shelf: Shelf,
    pub network: Arc<dyn Network>,
    pub secrets: Arc<dyn SecretStore>,
}

pub struct App {
    pub shell: Shell,
    /// `None` keeps preferences in memory only.
    prefs_path: Option<PathBuf>,
    saved_prefs: Prefs,
    unsaved_since: Option<Instant>,
    /// When the window was first shown.
    shown_since: Option<Instant>,
    picked: (Sender<Picked>, Receiver<Picked>),
    quitting: bool,
    was_focused: bool,
    title: String,
    /// The scale of the interface that the smallest size of the window was set for.
    smallest_for: f32,
    #[cfg(target_os = "macos")]
    menu: Option<crate::mac::MenuBar>,
}

/// The answer to a file dialog.
enum Picked {
    Files(Vec<PathBuf>),
    Models(Vec<PathBuf>),
    /// To be printed.
    Print(PathBuf),
    Project(Moment, PathBuf),
    Gcode(Finished, PathBuf),
    Drawing(PathBuf),
    PresetFile(Kind, PresetKey, bool, PathBuf),
    Presets(Vec<PathBuf>),
    Installation(PathBuf),
    Libraries(Task),
}

/// The smallest size of the window in points of the interface as it is scaled now, but never more than fits on the screen.
fn smallest(screen: Option<egui::Vec2>) -> egui::Vec2 {
    let wanted = egui::Vec2::from(MIN_SIZE);
    // Leaves room for the menu bar and the Dock.
    screen.map_or(wanted, |screen| wanted.min(screen * 0.9))
}

/// Window options that match the last session.
pub fn window(prefs: &Prefs) -> egui::ViewportBuilder {
    let place = prefs.window;
    let mut window = egui::ViewportBuilder::default()
        .with_title("rslicer")
        .with_app_id("rslicer")
        .with_icon(icon())
        .with_min_inner_size(MIN_SIZE)
        .with_inner_size(place.map_or([1440.0, 900.0], |w| w.size))
        .with_drag_and_drop(true)
        // The top bar doubles as the title bar.
        .with_fullsize_content_view(true)
        .with_titlebar_shown(false)
        .with_title_shown(false);
    if let Some(place) = place {
        window = window.with_maximized(place.maximized);
        if let Some(position) = place.position {
            window = window.with_position(position);
        }
    }
    window
}

/// For the title bar and the task bar. Windows on macOS have none, and the Dock shows that of the bundle.
fn icon() -> egui::IconData {
    if cfg!(target_os = "macos") {
        return egui::IconData::default();
    }
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../../../assets/icon.png"));
    icon.unwrap_or_else(|error| {
        tracing::warn!(%error, "the icon is broken");
        egui::IconData::default()
    })
}

impl App {
    pub fn new(
        cc: &eframe::CreationContext,
        services: Services,
        prefs: Prefs,
        prefs_path: Option<PathBuf>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let render = cc
            .wgpu_render_state
            .clone()
            .ok_or("rslicer needs a graphics card with Metal, Vulkan or DirectX 12")?;
        theme::install(&cc.egui_ctx);
        apply_theme(&cc.egui_ctx, &prefs, &SystemTaste::default());
        let wake = cc.egui_ctx.clone();
        let workspace = Workspace::new(services.shelf, prefs.clone(), move || wake.request_repaint());
        let wake = cc.egui_ctx.clone();
        let printers = Printers::new(services.network, services.secrets, move || wake.request_repaint());
        let mut shell = Shell::new(workspace, printers, render);
        shell.viewport().warm_up(&cc.egui_ctx);
        Ok(Self {
            shell,
            prefs_path,
            saved_prefs: prefs,
            unsaved_since: None,
            shown_since: None,
            picked: channel(),
            quitting: false,
            was_focused: true,
            title: String::new(),
            smallest_for: 1.0,
            #[cfg(target_os = "macos")]
            menu: None,
        })
    }

    /// Connects to the parts of the system that tests have no use for.
    pub fn attach_to_system(&mut self, ctx: &egui::Context) {
        #[cfg(target_os = "macos")]
        {
            self.shell.menu_button = false;
            self.shell.taste = crate::mac::taste();
            match crate::mac::MenuBar::install(&self.shell.workspace.shortcuts, ctx) {
                Ok(menu) => self.menu = Some(menu),
                Err(error) => {
                    tracing::warn!(%error, "no menu bar; showing the menu button instead");
                    self.shell.menu_button = true;
                }
            }
        }
        #[cfg(not(target_os = "macos"))]
        let _ = ctx;
    }

    /// Opens a native dialog without blocking the interface.
    fn dialog(&self, ctx: &egui::Context, frame: &eframe::Frame, request: &SystemRequest) {
        let workspace = &self.shell.workspace;
        let project = engine::PROJECT;
        let mut dialog = rfd::AsyncFileDialog::new().set_parent(frame);
        if let Some(folder) =
            workspace.file.as_deref().or(workspace.prefs.recent.first().map(PathBuf::as_path))
        {
            dialog = dialog.set_directory(folder.parent().unwrap_or(Path::new("/")));
        }
        let (sender, ctx) = (self.picked.0.clone(), ctx.clone());
        let answer = move |picked: Option<Picked>| {
            if let Some(picked) = picked {
                _ = sender.send(picked);
                ctx.request_repaint();
            }
        };
        let models = engine::open::extensions();
        // The dialog itself must be created here, on the main thread. Only the waiting happens elsewhere.
        match request {
            SystemRequest::Open => {
                let drawings = engine::open::DRAWINGS;
                let all: Vec<&str> = models.into_iter().chain(engine::open::GCODE).chain(drawings).collect();
                let files = dialog.add_filter("Projects, models, drawings and G-code", &all).pick_files();
                std::thread::spawn(move || answer(paths(pollster::block_on(files)).map(Picked::Files)));
            }
            SystemRequest::PickPrint => {
                let kinds: Vec<&str> = engine::open::GCODE.into_iter().chain(["3mf"]).collect();
                let file = dialog.add_filter("Files for printers", &kinds).pick_file();
                std::thread::spawn(move || {
                    answer(pollster::block_on(file).map(|f| Picked::Print(f.path().into())))
                });
            }
            SystemRequest::Import => {
                let files = dialog.add_filter("Models", &models).pick_files();
                std::thread::spawn(move || answer(paths(pollster::block_on(files)).map(Picked::Models)));
            }
            SystemRequest::SaveProject => {
                let moment = workspace.moment();
                let name = format!("{}.{project}", workspace.project_name());
                let file = dialog.add_filter("Project", &[project]).set_file_name(name).save_file();
                std::thread::spawn(move || {
                    answer(pollster::block_on(file).map(|f| Picked::Project(moment, f.path().into())))
                });
            }
            SystemRequest::SaveGcode => {
                // The project may change while the user looks for a place.
                let Some(finished) = workspace.finished() else { return };
                let name = workspace.gcode_name().replace(['/', ':'], "-");
                let file = dialog.add_filter("G-code", &["gcode"]).set_file_name(name).save_file();
                std::thread::spawn(move || {
                    answer(pollster::block_on(file).map(|f| Picked::Gcode(finished, f.path().into())))
                });
            }
            SystemRequest::Drawing => {
                let file = dialog.add_filter("Drawings", &engine::open::DRAWINGS).pick_file();
                std::thread::spawn(move || {
                    answer(pollster::block_on(file).map(|f| Picked::Drawing(f.path().into())))
                });
            }
            SystemRequest::ExportPreset(kind, key, is_whole) => {
                let (kind, key, is_whole) = (*kind, key.clone(), *is_whole);
                let name = workspace.presets().name_of(kind, &key).replace(['/', ':'], "-");
                let dialog = dialog.add_filter("Preset", &["toml"]).set_file_name(format!("{name}.toml"));
                let file = dialog.save_file();
                std::thread::spawn(move || {
                    let picked = pollster::block_on(file);
                    answer(picked.map(|file| Picked::PresetFile(kind, key, is_whole, file.path().into())))
                });
            }
            SystemRequest::ImportPresets => {
                let kinds = ["toml", "json", "zip", "orca_printer", "orca_filament", "bbscfg", "bbsflmt"];
                let files = dialog.add_filter("Presets", &kinds).pick_files();
                std::thread::spawn(move || answer(paths(pollster::block_on(files)).map(Picked::Presets)));
            }
            SystemRequest::ImportInstallation(Some(name)) => {
                // Read only now that the user asked for it.
                answer(directories::BaseDirs::new().map(|d| Picked::Installation(d.config_dir().join(name))));
            }
            SystemRequest::ImportInstallation(None) => {
                let folder = dialog.set_title("The data folder of OrcaSlicer or Bambu Studio").pick_folder();
                std::thread::spawn(move || {
                    answer(pollster::block_on(folder).map(|f| Picked::Installation(f.path().into())))
                });
            }
            SystemRequest::AddLibrary => {
                let folder = dialog.set_title("The folder of the library").pick_folder();
                std::thread::spawn(move || {
                    let picked = pollster::block_on(folder);
                    let task = |folder: rfd::FileHandle| Task::Add(folder.path().display().to_string());
                    answer(picked.map(task).map(Picked::Libraries))
                });
            }
            SystemRequest::CreateLibrary(new) => {
                let (new, title) = (new.clone(), "Where to put the folder of the library");
                let folder = dialog.set_title(title).pick_folder();
                std::thread::spawn(move || {
                    let picked = pollster::block_on(folder);
                    let task =
                        |folder: rfd::FileHandle| Task::Create(folder.path().join(new.id.as_str()), new);
                    answer(picked.map(task).map(Picked::Libraries))
                });
            }
            SystemRequest::PublishLibrary(library, id) => {
                let (library, id) = (library.clone(), id.clone());
                let folder = dialog.set_title("Where to put the files to upload").pick_folder();
                std::thread::spawn(move || {
                    let picked = pollster::block_on(folder);
                    let task = |out: rfd::FileHandle| Task::Publish {
                        folder: library,
                        out: out.path().to_owned(),
                        id,
                    };
                    answer(picked.map(task).map(Picked::Libraries))
                });
            }
            // Not for a dialog.
            SystemRequest::Minimize | SystemRequest::FullScreen | SystemRequest::Quit => {}
        }
    }

    /// Whether the window is about to close for good.
    pub fn is_quitting(&self) -> bool {
        self.quitting
    }

    fn save_prefs(&mut self) {
        self.unsaved_since = None;
        if self.shell.workspace.prefs == self.saved_prefs {
            return;
        }
        self.saved_prefs = self.shell.workspace.prefs.clone();
        if let Some(path) = &self.prefs_path
            && let Err(error) = self.saved_prefs.save(path)
        {
            tracing::warn!(%error, "could not save preferences");
        }
    }

    /// Presets may have been edited while another program was in front.
    fn watch_focus(&mut self, ctx: &egui::Context) {
        let is_focused = ctx.input(|i| i.focused);
        if is_focused && !std::mem::replace(&mut self.was_focused, is_focused) {
            self.shell.workspace.look_at_disk();
            #[cfg(target_os = "macos")]
            if self.menu.is_some() {
                self.shell.taste = crate::mac::taste();
            }
        }
        self.was_focused = is_focused;
    }

    /// Notes changed preferences and writes them once they have been stable for a moment.
    fn watch_prefs(&mut self, ctx: &egui::Context) {
        ctx.input(|i| {
            let v = i.viewport();
            if let (Some(inner), false) = (v.inner_rect, v.minimized.unwrap_or(false)) {
                let maximized = v.maximized.unwrap_or(false) || v.fullscreen.unwrap_or(false);
                let old = self.shell.workspace.prefs.window;
                // A maximized window keeps the size to return to.
                let place = match (maximized, old) {
                    (true, Some(old)) => Window { maximized, ..old },
                    // Stored in points of an unscaled interface, which is what the window is created with.
                    _ => Window {
                        position: v.outer_rect.map(|r| {
                            (r.min * i.pixels_per_point / v.native_pixels_per_point.unwrap_or(1.0)).into()
                        }),
                        size: (inner.size() * i.pixels_per_point / v.native_pixels_per_point.unwrap_or(1.0))
                            .into(),
                        maximized,
                    },
                };
                self.shell.workspace.prefs.window = Some(place);
            }
        });
        let prefs = &self.shell.workspace.prefs;
        if self.shown_since.get_or_insert_with(Instant::now).elapsed() < SETTLING {
            let saved = &mut self.saved_prefs;
            saved.window = prefs.window;
            saved.layout = prefs.layout;
        }
        if *prefs == self.saved_prefs {
            return;
        }
        // Setting up a printer is work that a crash must not undo.
        let connections_changed = self.shell.workspace.prefs.connections != self.saved_prefs.connections;
        let shortcuts_changed = self.shell.workspace.prefs.shortcuts != self.saved_prefs.shortcuts;
        let since = *self.unsaved_since.get_or_insert_with(Instant::now);
        #[cfg(target_os = "macos")]
        if shortcuts_changed && let Some(menu) = &self.menu {
            menu.rebind(&self.shell.workspace.shortcuts);
        }
        if since.elapsed() >= SAVE_DELAY || shortcuts_changed || connections_changed {
            self.save_prefs();
        } else {
            ctx.request_repaint_after(SAVE_DELAY);
        }
    }
}

fn paths(files: Option<Vec<rfd::FileHandle>>) -> Option<Vec<PathBuf>> {
    files.map(|files| files.iter().map(|file| file.path().to_owned()).collect())
}

/// The accent that a choice stands for.
pub(crate) fn accent(choice: Accent, system: &SystemTaste) -> theme::Accent {
    match choice {
        Accent::Cobalt => theme::Accent::Cobalt,
        Accent::Teal => theme::Accent::Teal,
        Accent::Violet => theme::Accent::Violet,
        Accent::Magenta => theme::Accent::Magenta,
        Accent::Orange => theme::Accent::Orange,
        Accent::Green => theme::Accent::Green,
        Accent::Graphite => theme::Accent::Graphite,
        Accent::System => {
            let of = |[r, g, b]: [u8; 3]| theme::Accent::System(egui::Color32::from_rgb(r, g, b));
            system.accent.map_or(theme::Accent::Cobalt, of)
        }
    }
}

fn apply_theme(ctx: &egui::Context, prefs: &Prefs, system: &SystemTaste) {
    let accent = accent(prefs.accent, system);
    let look = Theme {
        mode: if prefs.theme == ThemeChoice::Dark { Mode::Dark } else { Mode::Light },
        accent,
        contrast: match prefs.contrast(system) {
            Contrast::Increased => theme::Contrast::Increased,
            Contrast::Standard => theme::Contrast::Standard,
        },
        density: match prefs.density {
            Density::Comfortable => theme::Density::Comfortable,
            Density::Compact => theme::Density::Compact,
        },
        reduce_transparency: prefs.reduces_transparency(system),
    };
    look.apply(ctx);
    if prefs.theme == ThemeChoice::System {
        ctx.set_theme(egui::ThemePreference::System);
    }
    if (ctx.zoom_factor() - prefs.scale).abs() > 1e-3 {
        ctx.set_zoom_factor(prefs.scale);
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // `ui` is not called then.
        if ctx.input(|i| i.viewport().visible()) == Some(false) {
            self.shell.work_unseen(ctx);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        #[cfg(target_os = "macos")]
        if let Some(menu) = &mut self.menu {
            for chosen in menu.poll() {
                match chosen {
                    crate::mac::Chosen::Command(command) => self.shell.command(command),
                    crate::mac::Chosen::Offer(choice) => self.shell.workspace.choose(choice),
                }
            }
            self.shell.wants_quit |= menu.wants_quit();
            menu.update(&self.shell);
            menu.hold_shortcuts(self.shell.is_recording(), &self.shell.workspace.shortcuts);

            // The system draws its buttons at one size, whatever the scale of the interface.
            let zoom = ctx.zoom_factor();
            let fullscreen = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
            self.shell.title_inset = if fullscreen { 0.0 } else { 74.0 / zoom };
            let at = crate::view::WINDOW_BUTTONS * zoom;
            crate::mac::place_window_buttons(f64::from(at.x), f64::from(at.y));
        }
        #[cfg(target_os = "macos")]
        {
            self.shell.open_files(crate::mac::take_files(&ctx));
            self.shell.wants_quit |= crate::mac::wants_quit(!self.shell.is_safe_to_quit());
        }
        for picked in self.picked.1.try_iter().collect::<Vec<_>>() {
            match picked {
                Picked::Files(files) => self.shell.open_files(files),
                Picked::Models(files) => {
                    files.iter().for_each(|path| self.shell.workspace.import(path));
                }
                Picked::Print(path) => self.shell.workspace.open_to_print(&path),
                Picked::Project(moment, path) => self.shell.workspace.save_as(&path, moment),
                Picked::Gcode(finished, path) => self.shell.workspace.export_gcode(finished, &path),
                Picked::Drawing(path) => self.shell.draw(&path),
                Picked::PresetFile(kind, key, is_whole, path) => {
                    let how = if is_whole { Export::Standalone } else { Export::Linked };
                    self.shell.workspace.export_preset(kind, &key, how, &path);
                }
                Picked::Presets(files) => {
                    files.iter().for_each(|path| self.shell.workspace.import_presets(path));
                }
                Picked::Libraries(task) => self.shell.workspace.arrange_libraries(task),
                Picked::Installation(folder) => self.shell.workspace.import_installation(&folder),
            }
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.shell.wants_quit = true;
        }

        self.shell.ui(ui);

        for request in std::mem::take(&mut self.shell.system) {
            match request {
                SystemRequest::Quit => {
                    self.quitting = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
                SystemRequest::Minimize => ctx.send_viewport_cmd(ViewportCommand::Minimized(true)),
                SystemRequest::FullScreen => {
                    let is_full = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                    ctx.send_viewport_cmd(ViewportCommand::Fullscreen(!is_full));
                }
                request => self.dialog(&ctx, frame, &request),
            }
        }
        apply_theme(&ctx, &self.shell.workspace.prefs, &self.shell.taste);
        let title = format!("{} - rslicer", self.shell.workspace.name());
        if title != self.title {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.title = title;
        }
        let scale = ctx.zoom_factor();
        if (scale - self.smallest_for).abs() > 1e-3 {
            self.smallest_for = scale;
            let screen = ctx.input(|i| i.viewport().monitor_size);
            ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(smallest(screen)));
        }
        self.watch_prefs(&ctx);
        self.watch_focus(&ctx);
    }

    fn on_exit(&mut self) {
        // The system may end the application without asking anybody. The copy is all that is left then.
        if self.quitting || !self.shell.workspace.has_unsaved_work() {
            self.shell.workspace.end();
        } else {
            self.shell.workspace.keep_at_the_end();
        }
        self.save_prefs();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_smallest_window_fits_on_the_screen() {
        assert_eq!(smallest(None), MIN_SIZE.into());
        assert_eq!(smallest(Some(egui::vec2(1512.0, 982.0))), MIN_SIZE.into());
        // The same screen while everything is twice as large.
        assert_eq!(smallest(Some(egui::vec2(800.0, 500.0))), egui::vec2(720.0, 450.0));
    }
}

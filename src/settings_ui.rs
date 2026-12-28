//! The settings window. Every change is saved and takes effect at once, except those to the items of the desktop menu, which wait
//! for "Apply".

use std::sync::mpsc;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, FontData, FontDefinitions, FontFamily, FontId, Frame, Key, Layout, Margin,
    Modifiers, PointerButton, Pos2, Rect, RichText, Sense, Slider, Stroke, StrokeKind, Ui, Vec2,
    scroll_area::{DragScroll, ScrollSource},
    vec2,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{IsIconic, SW_RESTORE, SetForegroundWindow, ShowWindow, WM_CLOSE};

use crate::config::{Config, DARKNESS, DISTANCE, FADE_MS, MenuItem, SuspendKey};
use crate::menu_edit::{self, Direction, Draft};
use crate::tab::Tab;
use crate::win::picker::Picker;
use crate::win::{self, admin, autostart, windows};

pub const TITLE: &str = "kamoi 設定";
const ICON_PNG: &[u8] = include_bytes!("../assets/icon-256.png");
const ACCENT: Color32 = Color32::from_rgb(0x2F, 0x7D, 0xE1);
const TABS_WIDTH: f32 = 156.0;
/// How high the list of menu items grows before it scrolls, to leave the fields of the selected one in sight.
const MENU_LIST_HEIGHT: f32 = 240.0;
/// The height of the window that the list leaves to the rest, so that a low window keeps fields in sight under it.
const MENU_ROOM_BESIDE_LIST: f32 = 264.0;
/// Deeper items are not set further in, so that their names can still be read.
const MENU_INDENT_LEVELS: usize = 12;
/// How far to the left or the right of the list a dragged item can be let go and still move. Further out, it is left where it was.
const MENU_DROP_REACH: f32 = 48.0;
/// How near the top or the bottom of the list the pointer makes it scroll during a drag, and how fast it then does, per second.
const MENU_SCROLL_ZONE: f32 = 24.0;
const MENU_SCROLL_SPEED: f32 = 400.0;
const FIELD_LABEL_WIDTH: f32 = 100.0;

/// How long a change waits for further ones, so that dragging a slider shows its effect without writing at every step.
const SAVE_AFTER: Duration = Duration::from_millis(120);

/// How long the resident process may take to come up. A start through the Task Scheduler goes through several hands.
const STARTS_WITHIN: Duration = Duration::from_secs(10);

pub fn run() -> Result<(), String> {
    let starting = if win::engine_runs() { None } else { Some(Starting::now()?) };
    if bring_open_window_to_front() {
        return Ok(());
    }
    let icon = eframe::icon_data::from_png_bytes(ICON_PNG).map_err(|e| e.to_string())?;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(TITLE)
            .with_icon(icon)
            .with_inner_size([720.0, 600.0])
            .with_min_inner_size([640.0, 360.0]),
        ..Default::default()
    };
    eframe::run_native("kamoi", options, Box::new(|cc| Ok(Box::new(App::new(&cc.egui_ctx, starting))))).map_err(|e| e.to_string())
}

fn bring_open_window_to_front() -> bool {
    let Some(hwnd) = win::settings_window() else { return false };
    unsafe {
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        }
        SetForegroundWindow(hwnd);
        true
    }
}

/// The resident process on its way up.
struct Starting {
    process: std::process::Child,
    since: Instant,
}

impl Starting {
    fn now() -> Result<Self, String> {
        Ok(Self { process: win::spawn_self(&[crate::BACKGROUND_ARG])?, since: Instant::now() })
    }
}

/// A question in a window of its own, over the settings.
#[derive(Clone, Copy)]
enum Prompt {
    /// Whether to remove the selected submenu with what is in it.
    Delete,
    /// What to do with the changes to the desktop menu before the window closes.
    Close,
}

/// A drag of the selected menu item in the list.
#[derive(Clone, Copy)]
struct MenuDrag {
    /// `App::menu_serial` when it began. Another one means that the selected item is not the dragged one any more.
    serial: u64,
    /// Where the pointer was seen last: it may not be known for a while outside the window.
    pointer: Pos2,
    /// Where the list is to scroll to in the next frame, as the pointer is near one of its ends.
    scroll_to: Option<f32>,
}

/// One row of the list of menu items, as drawn.
struct MenuRow {
    place: Vec<usize>,
    rect: Rect,
    is_submenu: bool,
}

struct App {
    tab: Tab,
    config: Config,
    saved: Config,
    changed_at: Option<Instant>,
    autostart: bool,
    admin: admin::State,
    /// The change of `admin` under way, and where its outcome will arrive.
    admin_change: Option<(bool, mpsc::Receiver<Result<(), admin::Error>>)>,
    error: Option<String>,
    /// What the last try to add an application came to.
    note: Option<String>,
    running: Option<Vec<windows::App>>,
    filter: String,
    picker: Option<Picker>,
    picked: Option<String>,
    /// Or is about to.
    engine_runs: bool,
    starting: Option<Starting>,
    engine_is_elevated: bool,
    /// Whether `win::accept` has been called for the window, which exists only after `new`.
    accepts_close: bool,
    engine_checked: Instant,
    /// The items of the desktop menu as edited, which the settings get only by "Apply".
    menu: Draft,
    /// Counts the changes of which item the fields edit, so that the cursor and the undo history of one item do not pass on to
    /// another.
    menu_serial: u64,
    /// Whether the list has to scroll to the selected item.
    menu_reveal: bool,
    menu_drag: Option<MenuDrag>,
    prompt: Option<Prompt>,
}

impl App {
    fn new(ctx: &egui::Context, starting: Option<Starting>) -> Self {
        set_fonts(ctx);
        ctx.all_styles_mut(|style| {
            style.spacing.item_spacing = vec2(8.0, 8.0);
            style.spacing.button_padding = vec2(10.0, 5.0);
            // (as high as a button, so that labels, sliders and buttons of a row share one centre line)
            style.spacing.interact_size.y = 28.0;
            style.spacing.slider_width = 200.0;
            style.visuals.widgets.inactive.bg_stroke = style.visuals.widgets.noninteractive.bg_stroke;
            style.visuals.selection.bg_fill = ACCENT;
            style.visuals.selection.stroke.color = Color32::WHITE;
            style.visuals.slider_trailing_fill = true;
        });
        let (config, error) = match Config::load(&crate::config_path()) {
            Ok(c) => (c, None),
            Err(e) => (Config::default(), Some(format!("設定ファイルを読めませんでした。ここで設定を変えると上書きされます。\n{e}"))),
        };
        let (admin, admin_error) = admin_state();
        Self {
            menu: Draft::of(&config.desktop_menu),
            menu_serial: 0,
            menu_reveal: false,
            menu_drag: None,
            prompt: None,
            tab: Tab::General,
            saved: config.clone(),
            config,
            changed_at: None,
            autostart: autostart::is_on(),
            admin,
            admin_change: None,
            error: error.or(admin_error),
            note: None,
            running: None,
            filter: String::new(),
            picker: None,
            picked: None,
            engine_runs: true,
            starting,
            engine_is_elevated: win::engine_is_elevated() == Some(true),
            accepts_close: false,
            engine_checked: Instant::now(),
        }
    }

    fn save_changes(&mut self, ctx: &egui::Context) {
        if self.config == self.saved {
            self.changed_at = None;
            return;
        }
        let since = *self.changed_at.get_or_insert_with(Instant::now);
        if since.elapsed() >= SAVE_AFTER {
            self.save();
        } else {
            ctx.request_repaint_after(SAVE_AFTER);
        }
    }

    fn save(&mut self) {
        self.saved = self.config.clone();
        let result = self.config.save(&crate::config_path());
        self.finish_save(result);
    }

    /// Saves the settings with the items of the desktop menu as edited; tells whether that worked.
    fn apply_menu(&mut self) -> bool {
        let result = self.menu.apply(&mut self.config, |config| config.save(&crate::config_path()));
        let applied = result.is_ok();
        if applied {
            self.saved = self.config.clone();
        }
        self.finish_save(result);
        applied
    }

    fn finish_save(&mut self, result: Result<(), String>) {
        self.changed_at = None;
        match result {
            Ok(()) => {
                self.error = None;
                win::tell_engine_to_reload();
            }
            Err(e) => self.error = Some(format!("設定を保存できませんでした。\n{e}")),
        }
    }

    fn exclude(&mut self, exe: String) {
        let name = crate::config::file_name(&exe).to_owned();
        self.note = Some(if self.config.add_exclusion(exe) {
            format!("{name} を追加しました")
        } else {
            format!("{name} はすでに対象外です")
        });
    }
}

impl eframe::App for App {
    // (not in `ui`, which is not called while the window is minimized)
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if ctx.input(|i| i.viewport().close_requested()) {
            self.ask_before_closing(ctx);
        }
        // (winit reports no release of a button let go while the window has no focus, and egui keeps it held. A press that has
        // not become a drag yet is dropped too)
        if self.tab == Tab::DesktopMenu && !ctx.input(|i| i.raw.focused) {
            self.menu_drag = None;
            ctx.stop_dragging();
        }
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.engine_checked.elapsed() > Duration::from_secs(1) {
            self.check_engine();
        }
        if !self.accepts_close
            && let Some(hwnd) = win::settings_window()
        {
            // (for `--quit` without administrator rights while this window has them)
            win::accept(hwnd, WM_CLOSE);
            self.accepts_close = true;
        }
        self.finish_admin_change();
        ctx.request_repaint_after(Duration::from_secs(1));

        let switched = self.switch_tab(&ctx);
        egui::Panel::left("tabs")
            .resizable(false)
            .exact_size(TABS_WIDTH)
            .frame(Frame::side_top_panel(ui.style()).inner_margin(Margin::symmetric(8, 12)))
            .show(ui, |ui| self.tab_list(ui, switched));
        egui::CentralPanel::default().show(ui, |ui| self.content(ui, frame));
        self.running_apps_window(&ctx);
        self.prompt_window(&ctx);
        self.save_changes(&ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if self.config != self.saved {
            self.save();
        }
    }
}

impl App {
    fn check_engine(&mut self) {
        self.engine_checked = Instant::now();
        let elevated = win::engine_is_elevated();
        self.engine_is_elevated = elevated == Some(true);
        if elevated.is_some() {
            self.starting = None;
        }
        let coming = self.starting.as_mut().is_some_and(|s| match s.process.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    let code = status.code().unwrap_or_default();
                    self.error = Some(format!("常駐プロセスが異常終了しました (0x{code:08X})"));
                }
                false
            }
            _ => s.since.elapsed() < STARTS_WITHIN,
        });
        if !coming {
            self.starting = None;
        }
        // (while it is being restarted with other rights it is missing for a moment)
        self.engine_runs = elevated.is_some() || coming || self.admin_change.is_some();
    }

    /// Ctrl+Tab goes to the tab below and Ctrl+Shift+Tab to the one above. Called before any widget, so that the keys work
    /// whatever has the focus. Tells whether the tab changed.
    fn switch_tab(&mut self, ctx: &egui::Context) -> bool {
        // (the crosshair is tracked and dropped by the code that draws it, and the list of applications adds to its tab)
        // (and a question in a window of its own is about what is behind it)
        if self.picker.is_some() || self.running.is_some() || self.prompt.is_some() {
            return false;
        }
        // (the pattern without Shift matches with it too, so the one with it comes first)
        if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::Tab)) {
            self.tab = self.tab.previous();
        } else if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::Tab)) {
            self.tab = self.tab.next();
        } else {
            return false;
        }
        true
    }

    /// `switched` tells that a key has just changed the tab; the focus, if a button of the list has it, goes along.
    fn tab_list(&mut self, ui: &mut Ui, switched: bool) {
        ui.with_layout(Layout::top_down_justified(Align::Min), |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            let mut focused = false;
            let mut selected = None;
            for tab in Tab::ALL {
                let button = egui::Button::selectable(self.tab == tab, tab.label()).corner_radius(6).min_size(vec2(0.0, 32.0));
                let response = ui.add(button);
                // (not while the crosshair is dragged, for the reason in `switch_tab`)
                if response.clicked() && self.picker.is_none() {
                    self.tab = tab;
                }
                focused |= response.has_focus();
                if self.tab == tab {
                    selected = Some(response);
                }
            }
            // (left behind, the focus would show a second tab as selected, and Space would go back to it)
            if switched
                && focused
                && let Some(selected) = selected
            {
                selected.request_focus();
            }
        });
    }

    /// The notices and the selected tab, beside the list of tabs.
    fn content(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        // (outside the scroll area of the tab, to stay in sight, and no higher than half of the space, to leave the settings
        // within reach; the side margins are those of the cards below)
        if !self.engine_runs || self.error.is_some() {
            let height = ui.available_height() / 2.0;
            egui::ScrollArea::vertical().id_salt("banners").max_height(height).auto_shrink([false, true]).show(ui, |ui| {
                Frame::new().inner_margin(Margin { left: 6, right: 12, top: 4, bottom: 0 }).show(ui, |ui| self.banners(ui));
            });
        }
        // (outside the scroll area too)
        if self.tab == Tab::DesktopMenu {
            self.apply_bar(ui);
        } else if self.menu_drag.take().is_some() {
            // (the list that would end the drag is not drawn on another tab)
            ui.ctx().stop_dragging();
        }
        // (each tab keeps its own scroll position)
        egui::ScrollArea::vertical().id_salt(self.tab).auto_shrink(false).show(ui, |ui| {
            // (room for the scroll bar, which floats over the content)
            Frame::new().inner_margin(Margin { left: 6, right: 12, top: 4, bottom: 8 }).show(ui, |ui| {
                // (a fixed id, not one derived from the parent, not even by `push_id`: such an id changes with the number of
                // widgets above, and a notice coming or going would end a drag; one per tab, lest the widgets of two tabs
                // share an id, and with it the focus and the animation of a switch)
                ui.scope_builder(egui::UiBuilder::new().scope_id(egui::Id::unique(("tab", self.tab))), |ui| match self.tab {
                    Tab::General => self.general_section(ui),
                    Tab::Windows => {
                        self.snap_section(ui);
                        self.size_tip_section(ui);
                        self.exclusion_section(ui, frame);
                    }
                    Tab::Dim => self.dim_section(ui),
                    Tab::DesktopMenu => self.menu_section(ui, frame),
                });
            });
        });
    }

    fn banners(&mut self, ui: &mut Ui) {
        if !self.engine_runs {
            banner(ui, |ui| {
                ui.label("常駐していないため、設定は保存されるだけで効きません。");
                if ui.button("常駐を開始").clicked() {
                    match Starting::now() {
                        Ok(starting) => {
                            self.starting = Some(starting);
                            self.engine_runs = true;
                            self.error = None;
                        }
                        Err(e) => self.error = Some(format!("常駐を開始できませんでした。\n{e}")),
                    }
                }
            });
        }
        if let Some(e) = &self.error {
            // (a fixed id, so that a selection in the error stays on its text when the notice above appears)
            ui.scope_builder(egui::UiBuilder::new().scope_id(egui::Id::unique("error")), |ui| {
                banner(ui, |ui| {
                    ui.label(e);
                });
            });
        }
    }

    fn snap_section(&mut self, ui: &mut Ui) {
        let snap = &mut self.config.snap;
        section(
            ui,
            "スナップ",
            "移動したウィンドウを離したとき、画面端や他のウィンドウにそろえます",
            &mut snap.enabled,
            Some(|ui: &mut Ui| {
                row(ui, "スナップする距離", |ui| {
                    ui.add(Slider::new(&mut snap.distance, DISTANCE).suffix(" px"));
                });
                row(ui, "押している間は無効にするキー", |ui| {
                    egui::ComboBox::from_id_salt("suspend_key").selected_text(snap.suspend_key.label()).show_ui(ui, |ui| {
                        for key in SuspendKey::ALL {
                            ui.selectable_value(&mut snap.suspend_key, key, key.label());
                        }
                    });
                });
                row(ui, "サイズ変更した縁もスナップする", |ui| switch(ui, &mut snap.on_resize));
            }),
        );
    }

    fn size_tip_section(&mut self, ui: &mut Ui) {
        let on = &mut self.config.size_tip.enabled;
        section(ui, "サイズ表示", "サイズ変更中のウィンドウの大きさを、カーソルのそばに表示します", on, None::<fn(&mut Ui)>);
    }

    fn dim_section(&mut self, ui: &mut Ui) {
        let dim = &mut self.config.dim;
        section(
            ui,
            "ディスプレイの減光",
            "アクティブなウィンドウがないディスプレイを暗くします",
            &mut dim.enabled,
            Some(|ui: &mut Ui| {
                row(ui, "暗さ", |ui| {
                    ui.add(Slider::new(&mut dim.darkness, DARKNESS).suffix(" %"));
                });
                row(ui, "フェードにかける時間", |ui| {
                    ui.add(Slider::new(&mut dim.fade_ms, FADE_MS).step_by(10.0).suffix(" ms"));
                });
            }),
        );
    }

    fn exclusion_section(&mut self, ui: &mut Ui, frame: &eframe::Frame) {
        card(ui, |ui| {
            heading(ui, "対象外のアプリケーション", "スナップとサイズ表示の対象にしません");
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                self.crosshair(ui);
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        if ui.button("起動中のアプリから…").clicked() {
                            self.running = Some(windows::running_apps());
                            self.filter.clear();
                        }
                        if ui.button("ファイルを選択…").clicked() {
                            let dialog = rfd::FileDialog::new().set_parent(frame).set_title("対象外にするアプリケーション");
                            if let Some(path) = dialog.add_filter("実行ファイル", &["exe"]).pick_file() {
                                self.exclude(path.display().to_string());
                            }
                        }
                    });
                    let text = match (&self.picker, &self.picked, &self.note) {
                        (Some(_), Some(exe), _) => exe.clone(),
                        (Some(_), None, _) => "対象外にするウィンドウの上で離してください（Esc で取り消し）".into(),
                        (None, _, Some(note)) => note.clone(),
                        _ => "照準をウィンドウまでドラッグしても指定できます".into(),
                    };
                    ui.add(egui::Label::new(RichText::new(text).weak().size(12.0)).truncate());
                });
            });
            self.exclusion_list(ui);
        });
    }

    /// The crosshair to drag onto a window.
    fn crosshair(&mut self, ui: &mut Ui) {
        let (rect, response) = ui.allocate_exact_size(Vec2::splat(48.0), Sense::drag());
        let response = response.on_hover_cursor(egui::CursorIcon::Grab);
        if response.drag_started() {
            self.picker = Some(Picker::new());
        }
        if let Some(picker) = &mut self.picker {
            self.picked = picker.track();
            ui.ctx().request_repaint();
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.picker = None;
                self.picked = None;
            } else if !response.dragged() {
                self.picker = None;
                match self.picked.take() {
                    Some(exe) => self.exclude(exe),
                    None => self.note = Some("アプリケーションを取得できませんでした".into()),
                }
            }
        }
        let visuals = ui.visuals();
        let fill = if response.hovered() { visuals.widgets.hovered.bg_fill } else { visuals.widgets.inactive.bg_fill };
        ui.painter().rect(rect, CornerRadius::same(8), fill, visuals.widgets.noninteractive.bg_stroke, StrokeKind::Inside);
        if self.picker.is_none() {
            paint_crosshair(ui, rect.center(), visuals.strong_text_color());
        }
        response.on_hover_text("対象外にするウィンドウまでドラッグ");
    }

    fn exclusion_list(&mut self, ui: &mut Ui) {
        let mut removed = None;
        for (i, entry) in self.config.exclude.iter_mut().enumerate() {
            ui.separator();
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("削除").clicked() {
                        removed = Some(i);
                    }
                    ui.checkbox(&mut entry.name_only, "名前だけで照合").on_hover_text(
                        "フォルダーを問わず、ファイル名が同じなら対象外にします。\n更新でフォルダー名が変わるアプリ向けです",
                    );
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        // (a small line of text needs less height than a button)
                        ui.spacing_mut().interact_size.y = 0.0;
                        ui.add(egui::Label::new(RichText::new(entry.file_name()).strong()).truncate());
                        ui.add(
                            egui::TextEdit::singleline(&mut entry.path)
                                .id_salt(("exclusion", i))
                                .font(FontId::proportional(12.0))
                                .margin(Margin::symmetric(6, 3))
                                .desired_width(f32::INFINITY),
                        );
                    });
                });
            });
        }
        if !self.config.exclude.is_empty() {
            ui.label(RichText::new("パスは編集可。* は任意の文字列（\\ も含む）、? は任意の 1 文字").weak().size(11.0));
        }
        if let Some(i) = removed {
            self.config.exclude.remove(i);
            self.note = None;
        }
    }

    fn running_apps_window(&mut self, ctx: &egui::Context) {
        let Some(apps) = &self.running else { return };
        let mut chosen = None;
        let modal = egui::Modal::new(egui::Id::unique("running_apps")).show(ctx, |ui| {
            ui.set_width(400.0);
            ui.add_space(4.0);
            ui.label(RichText::new("起動中のアプリケーション").size(16.0).strong());
            ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text("絞り込み").desired_width(f32::INFINITY));
            let filter = self.filter.to_lowercase();
            egui::ScrollArea::vertical().max_height(360.0).auto_shrink([false, true]).show(ui, |ui| {
                for app in apps.iter().filter(|a| a.exe.to_lowercase().contains(&filter) || a.title.to_lowercase().contains(&filter)) {
                    if app_row(ui, app, self.config.excludes(&app.exe)) {
                        chosen = Some(app.exe.clone());
                    }
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.button("閉じる").clicked()).inner
        });
        if chosen.is_some() || modal.inner || modal.should_close() {
            self.running = None;
        }
        if let Some(exe) = chosen {
            self.exclude(exe);
        }
    }

    fn general_section(&mut self, ui: &mut Ui) {
        card(ui, |ui| {
            row(ui, "Windows へのサインイン時に起動する", |ui| {
                let mut on = self.autostart;
                switch(ui, &mut on);
                if on != self.autostart {
                    match autostart::set(on) {
                        Ok(()) => self.autostart = on,
                        Err(e) => self.error = Some(format!("自動起動を変更できませんでした。\n{e}")),
                    }
                }
            });
            self.admin_rows(ui);
        });
        ui.label(RichText::new(format!("kamoi {}　設定: {}", env!("CARGO_PKG_VERSION"), crate::config_path().display())).weak().size(11.0));
    }
}

impl App {
    fn admin_rows(&mut self, ui: &mut Ui) {
        ui.separator();
        let changing = self.admin_change.as_ref().map(|(on, _)| *on);
        let is_on = changing.unwrap_or(self.admin != admin::State::Off);
        let mut on = is_on;
        ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
            ui.add_enabled_ui(changing.is_none(), |ui| switch(ui, &mut on));
            if changing.is_some() {
                ui.spinner();
            }
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label("常に管理者権限で常駐する");
                ui.label(RichText::new("管理者権限で動くアプリのウィンドウにも効くようになります").weak().size(12.0));
            });
        });
        let mut register_again = false;
        if changing.is_none() {
            let note = match &self.admin {
                admin::State::Off if self.engine_runs && self.engine_is_elevated => Some("今回は管理者権限で動いています".to_owned()),
                admin::State::Off => None,
                admin::State::On if !self.engine_runs => None,
                admin::State::On if self.engine_is_elevated => Some("管理者権限で動いています".to_owned()),
                admin::State::On => Some("通常の権限で動いています。一度終了して、起動し直してください".to_owned()),
                admin::State::Elsewhere(path) => Some(match path {
                    Some(path) => format!("別の場所の kamoi が登録されています: {path}"),
                    None => "登録されている内容を読めません".to_owned(),
                }),
            };
            if let Some(note) = note {
                ui.label(RichText::new(note).weak().size(12.0));
            }
            if matches!(self.admin, admin::State::Elsewhere(_)) {
                register_again = ui.button("この kamoi で登録し直す").clicked();
            }
        }
        if on != is_on || register_again {
            self.change_admin(on, ui.ctx());
        }
    }

    fn change_admin(&mut self, on: bool, ctx: &egui::Context) {
        let (sender, receiver) = mpsc::channel();
        let ctx = ctx.clone();
        self.error = None;
        self.admin_change = Some((on, receiver));
        std::thread::spawn(move || {
            let _ = sender.send(admin::set(on));
            ctx.request_repaint();
        });
    }

    fn finish_admin_change(&mut self) {
        let Some((_, receiver)) = &self.admin_change else { return };
        let Ok(result) = receiver.try_recv() else { return };
        self.admin_change = None;
        let (state, error) = admin_state();
        self.admin = state;
        self.error = result.err().and_then(admin::Error::message).or(error);
        self.check_engine();
    }
}

/// The desktop menu tab.
impl App {
    fn menu_section(&mut self, ui: &mut Ui, frame: &eframe::Frame) {
        let was_on = self.config.desktop_menu.enabled;
        let mut on = was_on;
        section(
            ui,
            "デスクトップメニュー",
            "デスクトップの何も無い場所をダブルクリックすると開きます",
            &mut on,
            Some(|ui: &mut Ui| {
                ui.separator();
                let focus_selected = self.menu_buttons(ui);
                self.menu_list(ui, focus_selected);
                let serial = self.menu_serial;
                if let Some(item) = self.menu.selected_item_mut() {
                    item_fields(ui, item, serial, frame);
                }
            }),
        );
        if on != was_on {
            self.menu.turn(&mut self.config.desktop_menu, on);
        }
    }

    /// Tells whether the focus has to go to the selected row, because the button that had it cannot be pressed again.
    fn menu_buttons(&mut self, ui: &mut Ui) -> bool {
        let mut added = None;
        let mut moved = None;
        let mut move_had_focus = false;
        let mut remove = false;
        ui.horizontal_wrapped(|ui| {
            ui.menu_button("追加 ▼", |ui| {
                for item in menu_edit::new_items() {
                    let button = ui.add_enabled(self.menu.can_add(&item), egui::Button::new(menu_edit::kind_label(&item)));
                    // (only the depth limit keeps an item from being added)
                    if button.on_disabled_hover_text(depth_limit()).clicked() {
                        added = Some(item);
                        ui.close();
                    }
                }
            });
            for (label, direction) in
                [("上へ", Direction::Up), ("下へ", Direction::Down), ("中へ", Direction::In), ("外へ", Direction::Out)]
            {
                let mut button = ui.add_enabled(self.menu.can_move(direction), egui::Button::new(label));
                // (not while the feature is off, which disables the button for another reason)
                if direction == Direction::In && ui.is_enabled() && self.menu.is_too_deep_to_move_in() {
                    button = button.on_disabled_hover_text(depth_limit());
                }
                if button.clicked() {
                    moved = Some(direction);
                    move_had_focus = button.has_focus();
                }
            }
            remove = ui.add_enabled(self.menu.selected_item().is_some(), egui::Button::new("削除")).clicked();
        });
        if let Some(item) = added {
            self.menu.add(item);
            self.show_other_item();
        }
        if let Some(direction) = moved {
            self.menu.move_selected(direction);
            self.menu_reveal = true;
        }
        if remove {
            if self.menu.inside_selected() > 0 {
                self.prompt = Some(Prompt::Delete);
            } else {
                self.menu.remove_selected();
                self.show_other_item();
            }
        }
        move_had_focus && moved.is_some_and(|direction| !self.menu.can_move(direction))
    }

    /// To be called when the selected place may hold another item than before.
    fn show_other_item(&mut self) {
        self.menu_serial += 1;
        self.menu_reveal = true;
    }

    fn menu_list(&mut self, ui: &mut Ui, focus_selected: bool) {
        let mut clicked = None;
        let mut pulled = None;
        let click_reach = ui.ctx().options(|o| o.input_options.max_click_dist);
        let (mouse_press, mouse) = ui.input(|i| {
            // (a finger comes with touch events, even as it leaves. `any_touches` alone misses that frame, and stays true if the
            // lift of a finger never comes in, so it cannot tell whose a press is)
            let touch = i.events.iter().any(|event| matches!(event, egui::Event::Touch { .. }));
            (!touch && i.pointer.primary_pressed(), !touch && !i.any_touches() && (i.pointer.any_down() || i.pointer.any_released()))
        });
        // (the pressed row is dragged from the press on, so only this tells a drag from a click)
        let far = ui.input(|i| i.pointer.press_origin().zip(i.pointer.latest_pos()).is_some_and(|(a, b)| a.distance(b) > click_reach));
        let list = Frame::new()
            .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::same(4))
            .show(ui, |ui| {
                let height = MENU_LIST_HEIGHT.min(ui.ctx().content_rect().height() - MENU_ROOM_BESIDE_LIST);
                let mut list = egui::ScrollArea::vertical()
                    .id_salt("menu_list")
                    .max_height(height)
                    .auto_shrink([false, true])
                    // (a swipe scrolls, while a drag by the mouse moves an item. The area has to be there before a finger comes
                    // down, so it is left out only while a mouse button is held)
                    .scroll_source(ScrollSource { drag: if mouse { DragScroll::Never } else { DragScroll::Always }, ..Default::default() });
                if let Some(offset) = self.menu_drag.and_then(|drag| drag.scroll_to) {
                    list = list.vertical_scroll_offset(offset);
                }
                list.show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let rows = self.menu.rows();
                    if rows.is_empty() {
                        ui.label(RichText::new("（項目がありません）").weak());
                    }
                    let mut drawn = Vec::new();
                    for (place, item) in rows {
                        let selected = self.menu.selected.as_ref() == Some(&place);
                        let response = menu_row(ui, item, place.len() - 1, selected);
                        if selected && self.menu_reveal {
                            response.scroll_to_me(None);
                        }
                        if selected && focus_selected {
                            response.request_focus();
                        }
                        if response.clicked() && !selected {
                            clicked = Some(place.clone());
                        }
                        // (rows do not sense drags, which would keep a swipe from the list and the tab)
                        if mouse_press && response.is_pointer_button_down_on() {
                            ui.ctx().set_dragged_id(response.id);
                        }
                        if far && response.dragged_by(PointerButton::Primary) {
                            pulled = Some(place.clone());
                        }
                        drawn.push(MenuRow { place, rect: response.rect, is_submenu: matches!(item, MenuItem::Submenu { .. }) });
                    }
                    drawn
                })
            });
        self.menu_reveal = false;
        if clicked.is_some() {
            self.menu.selected = clicked;
            self.show_other_item();
        }
        // (a question asked since the press is about the item selected now)
        if self.menu_drag.is_none()
            && self.prompt.is_none()
            && let Some(place) = pulled
            && let Some(pointer) = ui.input(|i| i.pointer.latest_pos())
        {
            if self.menu.selected.as_ref() != Some(&place) {
                self.menu.selected = Some(place);
                self.show_other_item();
                // (the row is under the pointer; scrolling to show all of it would move the rows while they are aimed at)
                self.menu_reveal = false;
            }
            self.menu_drag = Some(MenuDrag { serial: self.menu_serial, pointer, scroll_to: None });
        }
        self.drag_menu_item(ui, list.response.rect, &list.inner);
    }

    /// Goes on with the drag of a menu item, if there is one: shows where it would go, scrolls the list, and moves the item when it
    /// is let go. `list` is the frame of the list.
    fn drag_menu_item(&mut self, ui: &mut Ui, list: Rect, scroll: &egui::scroll_area::ScrollAreaOutput<Vec<MenuRow>>) {
        let Some(mut drag) = self.menu_drag else { return };
        let (released, down, pointer, escape) =
            // (not `latest_pos`, which is unknown if the pointer left the window right after the release, in the same frame)
            ui.input(|i| (i.pointer.primary_released(), i.pointer.primary_down(), i.pointer.interact_pos(), i.key_pressed(Key::Escape)));
        if escape || self.prompt.is_some() || drag.serial != self.menu_serial || !ui.is_enabled() || !(released || down) {
            self.menu_drag = None;
            ui.ctx().stop_dragging();
            return;
        }
        drag.pointer = pointer.unwrap_or(drag.pointer);
        let at = drag.pointer;
        let view = scroll.inner_rect.intersect(ui.clip_rect());
        let rows = &scroll.inner;
        let beside = !list.x_range().expand(MENU_DROP_REACH).contains(at.x);
        let (onto, height) = row_under(rows, list, view, at);
        let onto = onto.map(|index| &rows[index]);
        let target = onto.map(|row| row.place.as_slice());
        let place = if beside { None } else { self.menu.place_to_drop(target, height) };
        if released {
            self.menu_drag = None;
            if let Some(place) = place {
                self.menu.drop_selected(&place);
                self.menu_reveal = true;
                ui.ctx().request_repaint();
            }
            return;
        }

        // (on its own row the item is merely not moved yet)
        let allowed = place.is_some() || (!beside && target == self.menu.selected.as_deref());
        ui.ctx().set_cursor_icon(if allowed { CursorIcon::Grabbing } else { CursorIcon::NotAllowed });

        if let Some(place) = place {
            // (the middle of a submenu takes the item in; all else puts it between rows)
            let into = onto.filter(|row| row.is_submenu && self.menu.place_to_drop(target, 0.5).as_ref() == Some(&place));
            show_drop_place(ui, rows, view, &place, into);
        }

        drag.scroll_to = None;
        let zone = MENU_SCROLL_ZONE.min(view.height() / 4.0);
        if !beside && zone > 0.0 {
            // (from -1 at the bottom to 1 at the top, 0 away from both)
            let up = ((view.top() + zone - at.y).max(0.0) - (at.y - view.bottom() + zone).max(0.0)) / zone;
            let end = (scroll.content_size.y - scroll.inner_rect.height()).max(0.0);
            let step = up.clamp(-1.0, 1.0) * MENU_SCROLL_SPEED * ui.input(|i| i.stable_dt).min(0.1);
            let offset = scroll.state.clamped_offset().y;
            let next = (offset - step).clamp(0.0, end);
            if next != offset {
                drag.scroll_to = Some(next);
                ui.ctx().request_repaint();
            }
        }
        self.menu_drag = Some(drag);
    }

    /// "Apply" and "Revert", at the foot of the tab.
    fn apply_bar(&mut self, ui: &mut Ui) {
        let changed = self.menu.is_changed(&self.config.desktop_menu);
        let mut apply = false;
        let mut revert = false;
        egui::Panel::bottom("menu_apply").show(ui, |ui| {
            // (a fixed id, as for the tab: a notice above must not change those of the buttons)
            ui.scope_builder(egui::UiBuilder::new().scope_id(egui::Id::unique("apply_bar")), |ui| {
                // (in one row with the buttons: a bar that grew on the first change would cut off the row just revealed in the
                // list)
                ui.horizontal_wrapped(|ui| {
                    apply = ui.add_enabled(changed, egui::Button::new("適用")).clicked();
                    revert = ui.add_enabled(changed, egui::Button::new("元に戻す")).clicked();
                    if changed {
                        ui.label(RichText::new("適用していない変更があります").color(ui.visuals().warn_fg_color));
                    }
                });
            });
        });
        if apply {
            self.apply_menu();
        }
        if revert {
            self.menu.revert(&self.config.desktop_menu);
            self.show_other_item();
        }
    }

    /// Keeps the window open while there are changes that have not been applied, and asks what to do with them.
    fn ask_before_closing(&mut self, ctx: &egui::Context) {
        // (`--quit` must not wait for an answer)
        if !self.menu.is_changed(&self.config.desktop_menu) || win::is_quitting() {
            return;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        // (closed from the taskbar, the window may be minimized)
        if ctx.input(|i| i.viewport().minimized == Some(true)) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        self.prompt = Some(Prompt::Close);
        self.running = None;
        ctx.request_repaint();
    }

    fn prompt_window(&mut self, ctx: &egui::Context) {
        match self.prompt {
            Some(Prompt::Delete) => self.delete_prompt(ctx),
            Some(Prompt::Close) => self.close_prompt(ctx),
            None => {}
        }
    }

    fn delete_prompt(&mut self, ctx: &egui::Context) {
        let name = self.menu.selected_item().map_or("", menu_edit::title);
        let question = format!("「{name}」と、中の {} 個の項目を削除しますか？", self.menu.inside_selected());
        let modal = egui::Modal::new(egui::Id::unique("delete_menu_item")).show(ctx, |ui| {
            ui.set_width(360.0);
            ui.label(question);
            ui.horizontal_wrapped(|ui| (ui.button("削除する").clicked(), ui.button("やめる").clicked())).inner
        });
        let (remove, keep) = modal.inner;
        if remove {
            self.menu.remove_selected();
            self.show_other_item();
        }
        if remove || keep || modal.should_close() {
            self.prompt = None;
        }
    }

    fn close_prompt(&mut self, ctx: &egui::Context) {
        let modal = egui::Modal::new(egui::Id::unique("unapplied_menu")).show(ctx, |ui| {
            ui.set_width(400.0);
            ui.label("デスクトップメニューの変更を適用していません。");
            ui.horizontal_wrapped(|ui| {
                (ui.button("適用して閉じる").clicked(), ui.button("破棄して閉じる").clicked(), ui.button("編集に戻る").clicked())
            })
            .inner
        });
        let (apply, discard, back) = modal.inner;
        if discard {
            self.menu.revert(&self.config.desktop_menu);
            self.show_other_item();
        }
        // (if saving fails, the window stays to show why)
        if discard || (apply && self.apply_menu()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if apply || discard || back || modal.should_close() {
            self.prompt = None;
        }
    }
}

/// Why an item cannot go deeper.
fn depth_limit() -> String {
    format!("サブメニューは {} 段までです", menu_edit::MAX_SUBMENU_DEPTH)
}

/// Marks where the dragged item would go: the submenu `into` which it would go, or else a line between the rows.
fn show_drop_place(ui: &Ui, rows: &[MenuRow], view: Rect, place: &[usize], into: Option<&MenuRow>) {
    let painter = ui.painter().with_clip_rect(view.expand(2.0));
    if let Some(submenu) = into {
        painter.rect_stroke(submenu.rect, CornerRadius::same(4), Stroke::new(2.0, ACCENT), StrokeKind::Inside);
        return;
    }
    // (the first row is in no submenu, so its left end is that of the outermost list)
    let Some(first) = rows.first() else { return };
    // (in the order of the list, the places compare as the rows follow one another)
    let next = rows.partition_point(|row| row.place.as_slice() < place);
    let above = next.checked_sub(1).map(|index| rows[index].rect.bottom());
    let below = rows.get(next).map(|row| row.rect.top());
    let y = match (above, below) {
        (Some(above), Some(below)) => (above + below) / 2.0,
        (Some(above), None) => above + 1.0,
        (None, below) => below.unwrap_or_default() - 1.0,
    };
    // (next to a row that is partly out of sight, the line would be too. Not `clamp`, which panics if nothing is in sight)
    let y = y.max(view.top()).min(view.bottom());
    let x = first.rect.left() + menu_indent(place.len() - 1)..=first.rect.right();
    // (not the accent colour, which fills the dragged row that the line may touch)
    painter.hline(x, y, Stroke::new(2.0, ui.visuals().strong_text_color()));
}

/// The row the pointer at `at` stands for during a drag, `None` below all rows, and how far down that row it is, from 0 to 1.
/// `list` is the frame of the list and `view` what can be seen of the rows.
fn row_under(rows: &[MenuRow], list: Rect, view: Rect, at: Pos2) -> (Option<usize>, f32) {
    // (below a list with rows hidden under it, the bottom of the last one in sight)
    if at.y > list.bottom() && rows.last().is_some_and(|last| last.rect.top() >= view.bottom()) {
        let seen = rows.partition_point(|row| row.rect.top() < view.bottom());
        return (Some(seen.saturating_sub(1)), 1.0);
    }
    if at.y > list.bottom() || rows.last().is_none_or(|last| at.y > last.rect.bottom()) {
        return (None, 0.0);
    }
    if at.y < view.top() {
        let first_seen = rows.partition_point(|row| row.rect.bottom() <= view.top());
        return (Some(first_seen.min(rows.len() - 1)), 0.0);
    }
    let y = at.y.min(view.bottom());
    // (a gap between two rows counts for the nearer one)
    let index = rows.windows(2).take_while(|pair| y > (pair[0].rect.bottom() + pair[1].rect.top()) / 2.0).count();
    let rect = rows[index].rect;
    (Some(index), ((y - rect.top()) / rect.height()).clamp(0.0, 1.0))
}

/// How far a row in that many submenus is set in.
fn menu_indent(depth: usize) -> f32 {
    16.0 * depth.min(MENU_INDENT_LEVELS) as f32
}

/// One line of the list of menu items, set in by the submenus it is in.
fn menu_row(ui: &mut Ui, item: &MenuItem, depth: usize, selected: bool) -> egui::Response {
    ui.horizontal(|ui| {
        ui.add_space(menu_indent(depth));
        let kind = RichText::new(menu_edit::kind_label(item));
        // (the weak colour cannot be read on the fill of the selected row)
        let kind = if selected { kind } else { kind.weak() };
        let button = egui::Button::selectable(selected, menu_edit::title(item))
            .right_text(kind)
            .truncate()
            .min_size(vec2(ui.available_width(), 0.0));
        ui.add(button)
    })
    .inner
}

/// The fields of the selected menu item.
fn item_fields(ui: &mut Ui, item: &mut MenuItem, serial: u64, frame: &eframe::Frame) {
    // (ids that change with the item being edited and with nothing else)
    let id = |field: &str| egui::Id::unique(("menu_item", field, serial));
    let dialog = || rfd::FileDialog::new().set_parent(frame);
    let text = |ui: &mut Ui, label: &str, value: &mut String| {
        text_field(ui, label, id(label), value, false);
    };
    let folder = |ui: &mut Ui, label: &str, value: &mut String| {
        if text_field(ui, label, id(label), value, true)
            && let Some(path) = dialog().pick_folder()
        {
            *value = path.display().to_string();
        }
    };
    match item {
        MenuItem::Folder { name, path } => {
            text(ui, "名前", name);
            folder(ui, "場所", path);
            hint(ui, "shell: で始まる名前や ::{CLSID} も使えます");
        }
        MenuItem::Submenu { name, .. } | MenuItem::Settings { name } => text(ui, "名前", name),
        MenuItem::Command { name, program, args, working_dir } => {
            text(ui, "名前", name);
            if text_field(ui, "ファイル", id("ファイル"), program, true)
                && let Some(path) =
                    dialog().add_filter("実行ファイル", &["exe", "com", "bat", "cmd"]).add_filter("すべてのファイル", &["*"]).pick_file()
            {
                *program = path.display().to_string();
            }
            text(ui, "引数", args);
            folder(ui, "作業フォルダー", working_dir);
            hint(ui, "作業フォルダーが空なら、実行するファイルのあるフォルダーになります");
        }
        MenuItem::Separator => {}
    }
}

/// A labelled line of text, with a button to browse if `browse`; tells whether that was clicked.
fn text_field(ui: &mut Ui, label: &str, id: egui::Id, value: &mut String, browse: bool) -> bool {
    ui.horizontal(|ui| {
        let size = vec2(FIELD_LABEL_WIDTH, ui.spacing().interact_size.y);
        let label = ui
            .allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
                ui.set_min_width(FIELD_LABEL_WIDTH);
                ui.label(label)
            })
            .inner;
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let clicked = browse && ui.button("参照…").clicked();
            ui.add(egui::TextEdit::singleline(value).id(id).desired_width(f32::INFINITY)).labelled_by(label.id);
            clicked
        })
        .inner
    })
    .inner
}

fn hint(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).weak().size(12.0));
}

fn admin_state() -> (admin::State, Option<String>) {
    match admin::state() {
        Ok(state) => (state, None),
        Err(e) => (admin::State::Off, e.message()),
    }
}

/// One application of the list; tells whether it was clicked.
fn app_row(ui: &mut Ui, app: &windows::App, listed: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), if listed { Sense::hover() } else { Sense::click() });
    let visuals = ui.visuals();
    if response.hovered() && !listed {
        ui.painter().rect_filled(rect, CornerRadius::same(6), visuals.widgets.hovered.bg_fill);
    }
    let inside = rect.shrink2(vec2(8.0, 4.0));
    let name = crate::config::file_name(&app.exe);
    let name = if listed { format!("{name}（対象外）") } else { name.to_owned() };
    let color = if listed { visuals.weak_text_color() } else { visuals.strong_text_color() };
    let painter = ui.painter().with_clip_rect(inside.intersect(ui.clip_rect()));
    painter.text(inside.left_top(), Align2::LEFT_TOP, name, FontId::proportional(14.0), color);
    painter.text(inside.left_bottom(), Align2::LEFT_BOTTOM, &app.title, FontId::proportional(11.0), visuals.weak_text_color());
    response.on_hover_text(&app.exe).clicked()
}

fn paint_crosshair(ui: &Ui, center: egui::Pos2, color: Color32) {
    let stroke = Stroke::new(2.0, color);
    let p = ui.painter();
    p.circle_stroke(center, 9.0, stroke);
    p.circle_filled(center, 2.0, color);
    for dir in [vec2(1.0, 0.0), vec2(-1.0, 0.0), vec2(0.0, 1.0), vec2(0.0, -1.0)] {
        p.line_segment([center + dir * 6.0, center + dir * 14.0], stroke);
    }
}

fn card(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    let visuals = ui.visuals();
    Frame::new()
        .fill(visuals.faint_bg_color)
        .stroke(visuals.widgets.noninteractive.bg_stroke)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(14, 12))
        .outer_margin(Margin { bottom: 4, ..Margin::ZERO })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            content(ui);
        });
}

fn banner(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(ui.visuals().warn_fg_color.gamma_multiply(0.18))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            content(ui);
        });
}

fn heading(ui: &mut Ui, title: &str, about: &str) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.label(RichText::new(title).size(16.0).strong());
        ui.label(RichText::new(about).weak().size(12.0));
    });
}

/// A card for a feature that can be switched off; its settings are greyed out then.
fn section(ui: &mut Ui, title: &str, about: &str, on: &mut bool, settings: Option<impl FnOnce(&mut Ui)>) {
    card(ui, |ui| {
        ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
            switch(ui, on);
            ui.with_layout(Layout::top_down(Align::Min), |ui| heading(ui, title, about));
        });
        if let Some(settings) = settings {
            ui.add_enabled_ui(*on, settings);
        }
    });
}

fn row(ui: &mut Ui, label: &str, control: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.with_layout(Layout::right_to_left(Align::Center), control);
    });
}

fn switch(ui: &mut Ui, on: &mut bool) {
    let (rect, response) = ui.allocate_exact_size(vec2(38.0, 20.0), Sense::click());
    if response.clicked() {
        *on = !*on;
    }
    let t = ui.ctx().animate_bool_responsive(response.id, *on);
    let off = ui.visuals().widgets.inactive.bg_fill;
    let round = CornerRadius::same(10);
    let mut track = off.lerp_to_gamma(ACCENT, t);
    let mut knob = Color32::WHITE;
    if !ui.is_enabled() {
        track = track.gamma_multiply(0.5);
        knob = knob.gamma_multiply(0.5);
    }
    ui.painter().rect(rect, round, track, Stroke::new(1.0, ui.visuals().weak_text_color().gamma_multiply(1.0 - t)), StrokeKind::Inside);
    let x = egui::lerp(rect.left() + 10.0..=rect.right() - 10.0, t);
    ui.painter().circle_filled(egui::pos2(x, rect.center().y), 7.0, if ui.visuals().dark_mode || *on { knob } else { Color32::GRAY });
}

/// egui brings no Japanese font; Windows does.
fn set_fonts(ctx: &egui::Context) {
    let dir = std::env::var_os("WINDIR").map(std::path::PathBuf::from).unwrap_or_else(|| r"C:\Windows".into()).join("Fonts");
    // (the index picks "Yu Gothic UI" and "Meiryo UI" out of the collections)
    let Some((bytes, index)) = [("YuGothM.ttc", 1), ("meiryo.ttc", 2), ("msgothic.ttc", 1)]
        .into_iter()
        .find_map(|(f, i)| Some((std::fs::read(dir.join(f)).ok()?, i)))
    else {
        return;
    };
    let mut fonts = FontDefinitions::default();
    let mut data = FontData::from_owned(bytes);
    data.index = index;
    fonts.font_data.insert("japanese".into(), data.into());
    fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "japanese".into());
    fonts.families.entry(FontFamily::Monospace).or_default().push("japanese".into());
    ctx.set_fonts(fonts);
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::accesskit::{Action, ActionRequest, Node, TreeId};
    use egui::{
        Event, FullOutput, OutputCommand, PlatformOutput, PointerButton, Pos2, RawInput, Rect, Role, TouchDeviceId, TouchId, TouchPhase,
        ViewportCommand, ViewportEvent, ViewportId, pos2,
    };
    use std::cmp::Ordering;

    fn app_on_the_dim_tab(error: Option<&str>) -> App {
        App {
            tab: Tab::Dim,
            config: Config::default(),
            saved: Config::default(),
            changed_at: None,
            autostart: false,
            admin: admin::State::Off,
            admin_change: None,
            error: error.map(str::to_owned),
            note: None,
            running: None,
            filter: String::new(),
            picker: None,
            picked: None,
            engine_runs: true,
            starting: None,
            engine_is_elevated: false,
            accepts_close: true,
            engine_checked: Instant::now(),
            menu: Draft::default(),
            menu_serial: 0,
            menu_reveal: false,
            menu_drag: None,
            prompt: None,
        }
    }

    /// The desktop menu tab with the feature on.
    fn app_on_the_menu_tab(applied: Vec<MenuItem>, draft: Draft) -> App {
        let mut app = App { tab: Tab::DesktopMenu, menu: draft, ..app_on_the_dim_tab(None) };
        app.config.desktop_menu.enabled = true;
        app.config.desktop_menu.items = Some(applied);
        app
    }

    fn submenu(items: Vec<MenuItem>) -> MenuItem {
        MenuItem::Submenu { name: "submenu".into(), items }
    }

    fn named(name: &str) -> MenuItem {
        MenuItem::Settings { name: name.into() }
    }

    /// Draws one frame.
    fn draw(ctx: &egui::Context, app: &mut App, events: Vec<Event>) -> PlatformOutput {
        run(ctx, app, RawInput { events, ..Default::default() }).platform_output
    }

    // (not through `App::ui`, which saves changes to the real settings file and looks for the resident process)
    fn run(ctx: &egui::Context, app: &mut App, input: RawInput) -> FullOutput {
        let mut frame = eframe::Frame::_new_kittest();
        let mut output = ctx.run_ui(input, |ui| {
            let ctx = ui.ctx().clone();
            eframe::App::logic(app, &ctx, &mut frame);
            app.content(ui, &mut frame);
            app.prompt_window(&ctx);
        });
        // (egui panics when it is dropped with textures nobody has taken)
        output.textures_delta.clear();
        output
    }

    /// Draws a frame in which the window is asked to close; gives what it is told to do.
    fn request_close(ctx: &egui::Context, app: &mut App) -> Vec<ViewportCommand> {
        let mut input = RawInput::default();
        input.viewports.get_mut(&ViewportId::ROOT).unwrap().events.push(ViewportEvent::Close);
        commands(run(ctx, app, input))
    }

    fn commands(mut output: FullOutput) -> Vec<ViewportCommand> {
        output.viewport_output.remove(&ViewportId::ROOT).unwrap().commands
    }

    /// Clicks the button with the label; gives the output of the frame in which it is let go.
    fn click(ctx: &egui::Context, app: &mut App, label: &str) -> FullOutput {
        click_on(ctx, app, |n| is_button(n, label))
    }

    /// Clicks the widget that `is_it` picks; gives the output of the frame in which the button is let go.
    fn click_on(ctx: &egui::Context, app: &mut App, is_it: impl Fn(&Node) -> bool) -> FullOutput {
        let at = place(draw(ctx, app, vec![]), is_it).center();
        draw(ctx, app, vec![Event::PointerMoved(at), button(at, true)]);
        run(ctx, app, RawInput { events: vec![button(at, false)], ..Default::default() })
    }

    /// Clicks into the field with the text, to edit it from the next frame on.
    fn focus_field(ctx: &egui::Context, app: &mut App, text: &str) {
        click_on(ctx, app, |n| n.role() == Role::TextInput && n.value() == Some(text));
        // (egui keeps the text to go back to only once it has drawn the field with the focus)
        draw(ctx, app, vec![]);
    }

    fn is_button(node: &Node, label: &str) -> bool {
        node.role() == Role::Button && node.label() == Some(label)
    }

    /// Whether it is the row of the menu item with the name.
    fn is_row(node: &Node, name: &str) -> bool {
        node.role() == Role::Button && node.label().and_then(|l| l.strip_prefix(name)).is_some_and(|l| l.starts_with(' '))
    }

    fn shows_button(ctx: &egui::Context, app: &mut App, label: &str) -> bool {
        draw(ctx, app, vec![]).accesskit_update.unwrap().nodes.iter().any(|(_, n)| is_button(n, label))
    }

    /// Where the widget is that `is_it` picks.
    fn place(output: PlatformOutput, is_it: impl Fn(&Node) -> bool) -> Rect {
        let nodes = output.accesskit_update.unwrap().nodes;
        let bounds = nodes.iter().find(|(_, n)| is_it(n)).unwrap().1.bounds().unwrap();
        Rect::from_min_max(pos2(bounds.x0 as f32, bounds.y0 as f32), pos2(bounds.x1 as f32, bounds.y1 as f32))
    }

    fn button(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }
    }

    /// The point in the middle of the row and that far down it, from 0 at its top to 1 at its bottom.
    fn down(row: Rect, height: f32) -> Pos2 {
        pos2(row.center().x, row.top() + row.height() * height)
    }

    /// Presses the button at `from` and moves the pointer to `to`, without letting go.
    fn drag(ctx: &egui::Context, app: &mut App, from: Pos2, to: Pos2) {
        draw(ctx, app, vec![Event::PointerMoved(from), button(from, true)]);
        draw(ctx, app, vec![Event::PointerMoved(to)]);
    }

    /// What egui-winit makes of a finger that touches the screen, moves on it, or leaves it.
    fn touch(phase: TouchPhase, pos: Pos2) -> Vec<Event> {
        let mut events = vec![Event::Touch { device_id: TouchDeviceId(0), id: TouchId(0), phase, pos, force: None }];
        events.extend(match phase {
            TouchPhase::Start => vec![Event::PointerMoved(pos), button(pos, true)],
            TouchPhase::Move => vec![Event::PointerMoved(pos)],
            TouchPhase::End => vec![button(pos, false), Event::PointerGone],
            TouchPhase::Cancel => vec![Event::PointerGone],
        });
        events
    }

    fn swipe(ctx: &egui::Context, app: &mut App, from: Pos2, to: Pos2) {
        draw(ctx, app, touch(TouchPhase::Start, from));
        draw(ctx, app, touch(TouchPhase::Move, from.lerp(to, 0.5)));
        draw(ctx, app, touch(TouchPhase::Move, to));
        draw(ctx, app, touch(TouchPhase::End, to));
    }

    /// Enough items for the list to scroll.
    fn many_items() -> Vec<MenuItem> {
        (0..40).map(|i| named(&format!("item{i}"))).collect()
    }

    /// Where the rows of the items are, those out of sight included.
    fn rows(drawn: PlatformOutput, items: &[MenuItem]) -> Vec<Rect> {
        items.iter().map(|item| place(drawn.clone(), |n| is_row(n, menu_edit::title(item)))).collect()
    }

    fn key(key: Key) -> Event {
        Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }
    }

    /// What comes in when the window loses the focus.
    fn focus_loss() -> RawInput {
        RawInput { events: vec![Event::WindowFocused(false), Event::PointerGone], focused: false, ..Default::default() }
    }

    /// Drags the slider to its left end and on to its right end, with the error changing in between.
    fn darkness_after_a_drag(before: Option<&str>, after: Option<&str>) -> u8 {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut app = app_on_the_dim_tab(before);
        let is_darkness = |n: &Node| n.role() == Role::Slider && n.max_numeric_value() == Some((*DARKNESS.end()).into());
        let slider = place(draw(&ctx, &mut app, vec![]), is_darkness);

        draw(&ctx, &mut app, vec![Event::PointerMoved(slider.center()), button(slider.center(), true)]);
        draw(&ctx, &mut app, vec![Event::PointerMoved(slider.left_center())]);
        app.error = after.map(str::to_owned);
        draw(&ctx, &mut app, vec![]);
        draw(&ctx, &mut app, vec![Event::PointerMoved(slider.right_center())]);
        app.config.dim.darkness
    }

    #[test]
    fn a_slider_follows_the_pointer_to_the_end_when_a_notice_comes_or_goes_during_the_drag() {
        let cases = [("a notice appears", None, Some("error")), ("a notice disappears", Some("error"), None)];

        let reached = cases.map(|(change, before, after)| (change, darkness_after_a_drag(before, after)));

        assert_eq!(reached, cases.map(|(change, ..)| (change, *DARKNESS.end())));
    }

    #[test]
    fn a_selected_error_stays_selected_when_the_notice_of_the_missing_process_appears() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut app = app_on_the_dim_tab(Some("some error text"));
        let error = place(draw(&ctx, &mut app, vec![]), |n| n.role() == Role::Label && n.value() == Some("some error text"));
        draw(&ctx, &mut app, vec![Event::PointerMoved(error.left_center()), button(error.left_center(), true)]);
        draw(&ctx, &mut app, vec![Event::PointerMoved(error.right_center())]);
        draw(&ctx, &mut app, vec![button(error.right_center(), false)]);

        app.engine_runs = false;
        draw(&ctx, &mut app, vec![]);
        let copied = draw(&ctx, &mut app, vec![Event::Copy]).commands;

        assert_eq!(copied, [OutputCommand::CopyText("some error text".into())]);
    }

    #[test]
    fn deleting_asks_first_only_for_a_submenu_with_items_in_it() {
        for (case, item, asks) in [("with an item", submenu(vec![MenuItem::Separator]), true), ("empty", submenu(vec![]), false)] {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let items = vec![item];
            let mut app = app_on_the_menu_tab(items.clone(), Draft { items: items.clone(), selected: Some(vec![0]) });

            click(&ctx, &mut app, "削除");

            let left = if asks { items } else { vec![] };
            assert_eq!((shows_button(&ctx, &mut app, "削除する"), app.menu.items), (asks, left), "{case}");
        }
    }

    #[test]
    fn a_submenu_with_items_in_it_is_deleted_only_if_the_answer_says_so() {
        let items = vec![submenu(vec![MenuItem::Separator])];
        for (answer, left) in [("削除する", vec![]), ("やめる", items.clone())] {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let mut app = app_on_the_menu_tab(items.clone(), Draft { items: items.clone(), selected: Some(vec![0]) });
            click(&ctx, &mut app, "削除");

            click(&ctx, &mut app, answer);

            assert_eq!((shows_button(&ctx, &mut app, answer), app.menu.items), (false, left), "{answer}");
        }
    }

    #[test]
    fn undoing_in_a_field_does_not_bring_in_the_text_of_the_item_selected_before() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let items = vec![named("first"), named("second")];
        let mut app = app_on_the_menu_tab(items.clone(), Draft { items, selected: Some(vec![0]) });
        focus_field(&ctx, &mut app, "first");
        draw(&ctx, &mut app, vec![Event::Text(" edited".into())]);
        click_on(&ctx, &mut app, |n| is_row(n, "second"));
        focus_field(&ctx, &mut app, "second");

        let undo =
            Event::Key { key: Key::Z, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::COMMAND | Modifiers::CTRL };
        draw(&ctx, &mut app, vec![undo]);

        assert_eq!(app.menu, Draft { items: vec![named("first edited"), named("second")], selected: Some(vec![1]) });
    }

    #[test]
    fn a_request_to_close_is_held_back_with_a_question_only_while_there_are_unapplied_changes() {
        for (case, draft, asks) in [("changed", vec![], true), ("unchanged", vec![MenuItem::Separator], false)] {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let mut app = app_on_the_menu_tab(vec![MenuItem::Separator], Draft { items: draft, selected: None });

            let cancelled = request_close(&ctx, &mut app).contains(&ViewportCommand::CancelClose);

            assert_eq!((cancelled, shows_button(&ctx, &mut app, "破棄して閉じる")), (asks, asks), "{case}");
        }
    }

    #[test]
    fn discarding_the_changes_reverts_them_and_closes_while_going_back_to_editing_does_neither() {
        let applied = vec![MenuItem::Separator];
        for (answer, closes, left) in [("破棄して閉じる", true, applied.clone()), ("編集に戻る", false, vec![])] {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let mut app = app_on_the_menu_tab(applied.clone(), Draft::default());
            request_close(&ctx, &mut app);

            let closed = commands(click(&ctx, &mut app, answer)).contains(&ViewportCommand::Close);

            assert_eq!((closed, shows_button(&ctx, &mut app, answer)), (closes, false), "{answer}");
            assert_eq!((app.menu.items, app.config.desktop_menu.items), (left, Some(applied.clone())), "{answer}");
        }
    }

    #[test]
    fn a_dragged_menu_item_goes_where_it_is_let_go_and_stays_selected() {
        /// The frames from the way to the point where the item is let go.
        type End = fn(Pos2) -> Vec<Vec<Event>>;
        let slow: End = |to| vec![vec![Event::PointerMoved(to)], vec![button(to, false)]];
        let at_once: End = |to| vec![vec![Event::PointerMoved(to), button(to, false), Event::PointerGone]];
        let items = vec![named("a"), submenu(vec![named("b")]), named("c")];
        let c_first = vec![named("c"), named("a"), submenu(vec![named("b")])];
        for (case, dragged, onto, height, end, after, selected) in [
            ("on another row", "c", "a", 0.1, slow, c_first.clone(), vec![0]),
            ("on another row, the pointer leaving the window in the same frame", "c", "a", 0.1, at_once, c_first, vec![0]),
            ("on the middle of a submenu", "a", "submenu", 0.5, slow, vec![submenu(vec![named("b"), named("a")]), named("c")], vec![0, 1]),
            ("below the last row", "b", "c", 3.0, slow, vec![named("a"), submenu(vec![]), named("c"), named("b")], vec![3]),
        ] {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let mut app = app_on_the_menu_tab(items.clone(), Draft { items: items.clone(), selected: None });
            let drawn = draw(&ctx, &mut app, vec![]);
            let from = place(drawn.clone(), |n| is_row(n, dragged)).center();
            let to = down(place(drawn, |n| is_row(n, onto)), height);

            drag(&ctx, &mut app, from, from.lerp(to, 0.5));
            for events in end(to) {
                draw(&ctx, &mut app, events);
            }

            assert_eq!(app.menu, Draft { items: after, selected: Some(selected) }, "{case}");
        }
    }

    #[test]
    fn a_drag_that_is_too_short_or_called_off_only_selects_the_menu_item() {
        /// Where the item is let go, from the row of the item and the one it would go to.
        type Target = fn(Rect, Rect) -> Pos2;
        /// What happens before that. It gets that point too.
        type Interruption = fn(&egui::Context, &mut App, Pos2);
        let onto: Target = |_, other| down(other, 0.1);
        // (still near enough to go there, but a click there selects no other row)
        let beside: Target = |own, other| pos2(own.left() - MENU_DROP_REACH / 2.0, down(other, 0.1).y);
        let nothing: Interruption = |_, _, _| {};
        let escape: Interruption = |ctx, app, _| {
            draw(ctx, app, vec![key(Key::Escape)]);
        };
        let question: Interruption = |ctx, app, _| {
            request_close(ctx, app);
        };
        let other_tab: Interruption = |ctx, app, _| {
            app.tab = Tab::Dim;
            draw(ctx, app, vec![]);
            app.tab = Tab::DesktopMenu;
        };
        // (in these two the button is let go unseen, and pressed again for a click once the window is back)
        let focus_lost: Interruption = |ctx, app, at| {
            run(ctx, app, focus_loss());
            draw(ctx, app, vec![Event::WindowFocused(true), Event::PointerMoved(at), button(at, true)]);
        };
        let minimized: Interruption = |ctx, app, at| {
            // (eframe then calls only `App::logic`, and keeps the events for the next frame)
            let _ = ctx.run_logic(&focus_loss(), |ctx| eframe::App::logic(app, ctx, &mut eframe::Frame::_new_kittest()));
            draw(ctx, app, focus_loss().events);
            draw(ctx, app, vec![Event::WindowFocused(true), Event::PointerMoved(at), button(at, true)]);
        };
        let cases: [(&str, Target, Interruption); 8] = [
            ("no further than a click may, but onto another row", |own, _| own.center_top() - vec2(0.0, 4.0), nothing),
            ("let go far to the left of the list", |_, other| down(other, 0.1) - vec2(other.width(), 0.0), nothing),
            ("let go far to the right of the list", |_, other| down(other, 0.1) + vec2(other.width(), 0.0), nothing),
            ("Esc", onto, escape),
            ("a question comes up", onto, question),
            ("another tab and back", onto, other_tab),
            ("the window loses the focus", beside, focus_lost),
            ("the window is minimized", beside, minimized),
        ];
        let items = vec![submenu(vec![named("a")]), named("b")];
        for (case, target, interrupt) in cases {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            // (with a change that is not applied, so that a request to close asks)
            let mut app = app_on_the_menu_tab(vec![], Draft { items: items.clone(), selected: None });
            let drawn = draw(&ctx, &mut app, vec![]);
            let own = place(drawn.clone(), |n| is_row(n, "b"));
            let to = target(own, place(drawn, |n| is_row(n, "a")));

            drag(&ctx, &mut app, own.center_top() + vec2(0.0, 1.0), to);
            interrupt(&ctx, &mut app, to);
            draw(&ctx, &mut app, vec![]);
            draw(&ctx, &mut app, vec![button(to, false)]);

            assert_eq!(app.menu, Draft { items: items.clone(), selected: Some(vec![1]) }, "{case}");
        }
    }

    #[test]
    fn deleting_the_dragged_menu_item_leaves_the_others_where_they_are() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let items = vec![named("a"), named("b"), named("c"), named("d")];
        let mut app = app_on_the_menu_tab(items.clone(), Draft { items, selected: None });
        let drawn = draw(&ctx, &mut app, vec![]);
        let from = place(drawn.clone(), |n| is_row(n, "c")).center();
        let to = down(place(drawn, |n| is_row(n, "a")), 0.1);

        drag(&ctx, &mut app, from, to);
        let nodes = draw(&ctx, &mut app, vec![]).accesskit_update.unwrap().nodes;
        let target_node = nodes.iter().find(|(_, n)| is_button(n, "削除")).unwrap().0;
        let focus = ActionRequest { action: Action::Focus, target_tree: TreeId::ROOT, target_node, data: None };
        draw(&ctx, &mut app, vec![Event::AccessKitActionRequest(focus)]);
        draw(&ctx, &mut app, vec![key(Key::Space)]);
        draw(&ctx, &mut app, vec![]);
        draw(&ctx, &mut app, vec![button(to, false)]);

        assert_eq!(app.menu, Draft { items: vec![named("a"), named("b"), named("d")], selected: Some(vec![2]) });
    }

    #[test]
    fn dragging_a_menu_item_changes_nothing_while_the_feature_is_off() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let before = Draft { items: vec![named("a"), named("b")], selected: None };
        let mut app = app_on_the_menu_tab(before.items.clone(), before.clone());
        app.config.desktop_menu.enabled = false;
        let drawn = draw(&ctx, &mut app, vec![]);
        let from = place(drawn.clone(), |n| is_row(n, "b")).center();
        let to = down(place(drawn, |n| is_row(n, "a")), 0.1);

        drag(&ctx, &mut app, from, to);
        draw(&ctx, &mut app, vec![button(to, false)]);

        assert_eq!(app.menu, before);
    }

    #[test]
    fn a_menu_item_held_near_the_top_or_the_bottom_of_a_long_list_goes_to_the_row_that_has_scrolled_there() {
        let items = many_items();
        let nearest = |rows: &[Rect], y: f32| {
            let distance = |i: &usize| (rows[*i].center().y - y).abs();
            (0..rows.len()).min_by(|a, b| distance(a).total_cmp(&distance(b))).unwrap()
        };
        // (the point is given as how far down the list it is, in rows from the end that it is near)
        for (case, dragged, height, rows_down, scrolled) in
            [("top", items.len() - 1, 0.0, 0.5, Ordering::Less), ("bottom", 0, MENU_LIST_HEIGHT, -0.5, Ordering::Greater)]
        {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let mut app = app_on_the_menu_tab(items.clone(), Draft { items: items.clone(), selected: Some(vec![dragged]) });
            let first = rows(draw(&ctx, &mut app, vec![]), &items)[0];
            let to = pos2(first.center().x, first.top() + height + first.height() * rows_down);
            app.menu_reveal = true;
            // (as many frames as it takes for the list to come to rest)
            for _ in 0..200 {
                draw(&ctx, &mut app, vec![]);
            }
            let before = rows(draw(&ctx, &mut app, vec![]), &items);

            drag(&ctx, &mut app, before[dragged].center(), to);
            for _ in 0..30 {
                draw(&ctx, &mut app, vec![]);
            }
            let after = rows(draw(&ctx, &mut app, vec![button(to, false)]), &items);

            let under = nearest(&after, to.y);
            assert_eq!(under.cmp(&nearest(&before, to.y)), scrolled, "{case}: the list has not scrolled that way");
            let next = if to.y < after[under].center().y { under } else { under + 1 };
            // (the rows below the dragged one move up by one when that is taken out)
            let at = if next > dragged { next - 1 } else { next };
            let mut expected = items.clone();
            let item = expected.remove(dragged);
            expected.insert(at, item);
            assert_eq!(app.menu, Draft { items: expected, selected: Some(vec![at]) }, "{case}");
        }
    }

    #[test]
    fn a_menu_item_let_go_far_above_or_below_a_long_list_goes_next_to_the_nearest_row_in_sight() {
        /// Which row the item goes before, from the rows and the top and the bottom of the list.
        type Next = fn(&[Rect], f32, f32) -> usize;
        let first_in_sight: Next = |rows, top, _| rows.iter().position(|row| row.bottom() > top).unwrap();
        let after_the_last_in_sight: Next = |rows, _, bottom| rows.iter().filter(|row| row.top() < bottom).count();
        // (the point is given as how far down the list it is, from 0 at its top to 1 at its bottom)
        for (case, let_go, next) in [("above", -1.0, first_in_sight), ("below", 2.0, after_the_last_in_sight)] {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let items = many_items();
            let mut app = app_on_the_menu_tab(items.clone(), Draft { items: items.clone(), selected: None });
            let first = rows(draw(&ctx, &mut app, vec![]), &items)[0];
            let down_the_list = |part: f32| pos2(first.center().x, first.top() + MENU_LIST_HEIGHT * part);
            let to = down_the_list(let_go);

            drag(&ctx, &mut app, first.center(), down_the_list(2.0));
            for _ in 0..30 {
                draw(&ctx, &mut app, vec![]);
            }
            let after = rows(draw(&ctx, &mut app, vec![Event::PointerMoved(to), button(to, false)]), &items);

            assert!(after[0].top() < first.top(), "{case}: the list has not scrolled down");
            // (the rows below the first one move up by one when that is taken out)
            let at = next(&after, first.top(), first.top() + MENU_LIST_HEIGHT) - 1;
            let mut expected = items;
            let dragged = expected.remove(0);
            expected.insert(at, dragged);
            assert_eq!(app.menu, Draft { items: expected, selected: Some(vec![at]) }, "{case}");
        }
    }

    #[test]
    fn swiping_over_the_menu_items_scrolls_the_list_and_moves_none_of_them() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let items = many_items();
        let mut app = app_on_the_menu_tab(items.clone(), Draft { items: items.clone(), selected: None });
        // (egui lets a finger scroll the list only from the frame after the one that finds it too long)
        draw(&ctx, &mut app, vec![]);
        let before = rows(draw(&ctx, &mut app, vec![]), &items);
        let (from, to) = (before[8].center(), before[2].center());

        swipe(&ctx, &mut app, from, to);

        let after = rows(draw(&ctx, &mut app, vec![]), &items);
        let scrolled = after[0].top() < before[0].top();
        assert_eq!((scrolled, app.menu.items), (true, items));
    }

    #[test]
    fn swiping_over_menu_items_that_are_all_in_sight_scrolls_the_tab_and_moves_none_of_them() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let command =
            |name: &str| MenuItem::Command { name: name.into(), program: String::new(), args: String::new(), working_dir: String::new() };
        let items = ["a", "b", "c", "d"].map(command).to_vec();
        let mut app = app_on_the_menu_tab(items.clone(), Draft { items: items.clone(), selected: None });
        // (the notice of that and the fields of an item make the tab too long for the smallest window)
        app.engine_runs = false;
        // (egui keeps the size for the frames after this one)
        let window = Rect::from_min_size(Pos2::ZERO, vec2(640.0, 360.0));
        run(&ctx, &mut app, RawInput { screen_rect: Some(window), ..Default::default() });
        let row = place(draw(&ctx, &mut app, vec![]), |n| is_row(n, "c")).center();
        // (the tab can be swiped only once egui has seen a finger)
        draw(&ctx, &mut app, touch(TouchPhase::Start, row));
        draw(&ctx, &mut app, touch(TouchPhase::End, row));
        let before = draw(&ctx, &mut app, vec![]);
        let from = place(before.clone(), |n| is_row(n, "c")).center();

        swipe(&ctx, &mut app, from, from - vec2(0.0, 40.0));

        // (a button above the list, which scrolls with the tab only)
        let top = |drawn| place(drawn, |n| is_button(n, "上へ")).top();
        let scrolled = top(draw(&ctx, &mut app, vec![])) < top(before);
        assert_eq!((scrolled, app.menu.items), (true, items));
    }

    #[test]
    fn the_mouse_moves_menu_items_and_does_not_scroll_the_list_even_after_a_swipe() {
        let items = many_items();
        // (beside a row that is set in, the pointer is on the list itself)
        for (case, on_a_row, finger_leaves) in [
            ("from a row", true, true),
            ("from beside a row", false, true),
            ("from a row, with nothing having told that a finger left", true, false),
        ] {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let menu = vec![submenu(items.clone())];
            let mut app = app_on_the_menu_tab(menu.clone(), Draft { items: menu, selected: None });
            // (as above, for the swipe to scroll the list)
            draw(&ctx, &mut app, vec![]);
            let start = rows(draw(&ctx, &mut app, vec![]), &items);
            swipe(&ctx, &mut app, start[8].center(), start[2].center());
            // (as many frames as it takes for the list to come to rest)
            for _ in 0..200 {
                draw(&ctx, &mut app, vec![]);
            }
            if !finger_leaves {
                // (the pointer is gone, or egui would take the way to the mouse for a move of the finger)
                draw(&ctx, &mut app, touch(TouchPhase::Start, start[5].center()));
                draw(&ctx, &mut app, vec![Event::PointerGone]);
            }
            let before = rows(draw(&ctx, &mut app, vec![]), &items);
            let dragged = before.iter().position(|row| row.top() > start[2].top()).unwrap();
            let onto = dragged + 3;
            let row = before[dragged];
            let from = if on_a_row { row.center() } else { row.left_center() - vec2(menu_indent(1) / 2.0, 0.0) };

            drag(&ctx, &mut app, from, down(before[onto], 0.9));
            draw(&ctx, &mut app, vec![button(down(before[onto], 0.9), false)]);

            let after = rows(draw(&ctx, &mut app, vec![]), &items);
            let mut expected = items.clone();
            if on_a_row {
                let item = expected.remove(dragged);
                expected.insert(onto, item);
            }
            assert_eq!((after[0], app.menu.items), (before[0], vec![submenu(expected)]), "{case}");
        }
    }

    #[test]
    fn pressing_a_menu_item_and_reaching_the_next_one_in_the_same_frame_drags_neither() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let before = Draft { items: vec![named("a"), named("b"), named("c")], selected: None };
        let mut app = app_on_the_menu_tab(before.items.clone(), before.clone());
        let row = rows(draw(&ctx, &mut app, vec![]), &before.items);
        let (from, next, to) = (row[0].center(), row[1].center(), down(row[2], 0.9));

        draw(&ctx, &mut app, vec![Event::PointerMoved(from), button(from, true), Event::PointerMoved(next)]);
        draw(&ctx, &mut app, vec![Event::PointerMoved(to)]);
        draw(&ctx, &mut app, vec![button(to, false)]);

        assert_eq!(app.menu, before);
    }

    #[test]
    fn a_menu_item_pressed_before_a_question_came_up_is_not_selected_by_moving_the_mouse() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let before = Draft { items: vec![submenu(vec![named("a")]), named("b")], selected: Some(vec![0]) };
        let mut app = app_on_the_menu_tab(before.items.clone(), before.clone());
        let drawn = draw(&ctx, &mut app, vec![]);
        let from = place(drawn.clone(), |n| is_row(n, "b")).center();
        let to = down(place(drawn.clone(), |n| is_row(n, "a")), 0.1);
        let target_node = drawn.accesskit_update.unwrap().nodes.iter().find(|(_, n)| is_button(n, "削除")).unwrap().0;
        let delete = ActionRequest { action: Action::Click, target_tree: TreeId::ROOT, target_node, data: None };

        draw(&ctx, &mut app, vec![Event::PointerMoved(from), button(from, true)]);
        draw(&ctx, &mut app, vec![Event::AccessKitActionRequest(delete)]);
        draw(&ctx, &mut app, vec![Event::PointerMoved(to)]);

        assert_eq!((shows_button(&ctx, &mut app, "削除する"), app.menu), (true, before));
    }

    #[test]
    fn a_menu_item_pressed_when_the_window_loses_the_focus_is_not_dragged_once_the_window_is_back() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let before = Draft { items: vec![named("a"), named("b")], selected: None };
        let mut app = app_on_the_menu_tab(before.items.clone(), before.clone());
        let drawn = draw(&ctx, &mut app, vec![]);
        let from = place(drawn.clone(), |n| is_row(n, "b")).center();
        let other = place(drawn, |n| is_row(n, "a"));
        // (near enough for a dragged item to go there, but a click there selects no row, which would end a drag)
        let to = pos2(other.left() - MENU_DROP_REACH / 2.0, down(other, 0.1).y);

        draw(&ctx, &mut app, vec![Event::PointerMoved(from), button(from, true)]);
        // (the pointer is still over the window, and the button is let go unseen)
        run(&ctx, &mut app, RawInput { events: vec![Event::WindowFocused(false)], focused: false, ..Default::default() });
        draw(&ctx, &mut app, vec![Event::WindowFocused(true), Event::PointerMoved(to)]);
        draw(&ctx, &mut app, vec![button(to, true)]);
        draw(&ctx, &mut app, vec![button(to, false)]);

        assert_eq!(app.menu, before);
    }

    #[test]
    fn tapping_a_menu_item_selects_it() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let items = vec![named("a"), named("b")];
        let mut app = app_on_the_menu_tab(items.clone(), Draft { items: items.clone(), selected: None });
        let at = place(draw(&ctx, &mut app, vec![]), |n| is_row(n, "b")).center();

        draw(&ctx, &mut app, touch(TouchPhase::Start, at));
        draw(&ctx, &mut app, touch(TouchPhase::End, at));

        assert_eq!(app.menu, Draft { items, selected: Some(vec![1]) });
    }
}

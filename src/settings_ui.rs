//! The settings window. Every change is saved and takes effect at once, except those to the items of the desktop menu, which wait
//! for "Apply".

use std::sync::mpsc;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Frame, Key, Layout, Margin, Modifiers,
    RichText, Sense, Slider, Stroke, StrokeKind, Ui, Vec2, vec2,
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
        Frame::new()
            .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::same(4))
            .show(ui, |ui| {
                let height = MENU_LIST_HEIGHT.min(ui.ctx().content_rect().height() - MENU_ROOM_BESIDE_LIST);
                let list = egui::ScrollArea::vertical().id_salt("menu_list").max_height(height).auto_shrink([false, true]);
                list.show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let rows = self.menu.rows();
                    if rows.is_empty() {
                        ui.label(RichText::new("（項目がありません）").weak());
                    }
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
                            clicked = Some(place);
                        }
                    }
                });
            });
        self.menu_reveal = false;
        if clicked.is_some() {
            self.menu.selected = clicked;
            self.show_other_item();
        }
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

/// One line of the list of menu items, set in by the submenus it is in.
fn menu_row(ui: &mut Ui, item: &MenuItem, depth: usize, selected: bool) -> egui::Response {
    ui.horizontal(|ui| {
        ui.add_space(16.0 * depth.min(MENU_INDENT_LEVELS) as f32);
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
    use egui::accesskit::Node;
    use egui::{
        Event, FullOutput, OutputCommand, PlatformOutput, PointerButton, Pos2, RawInput, Rect, Role, ViewportCommand, ViewportEvent,
        ViewportId, pos2,
    };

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
        let named = |name: &str| MenuItem::Settings { name: name.into() };
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let items = vec![named("first"), named("second")];
        let mut app = app_on_the_menu_tab(items.clone(), Draft { items, selected: Some(vec![0]) });
        focus_field(&ctx, &mut app, "first");
        draw(&ctx, &mut app, vec![Event::Text(" edited".into())]);
        click_on(&ctx, &mut app, |n| n.role() == Role::Button && n.label().is_some_and(|l| l.starts_with("second")));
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
}

//! The settings window. Every change is saved and takes effect at once; there is no "Apply".

use std::sync::mpsc;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Frame, Key, Layout, Margin, Modifiers,
    RichText, Sense, Slider, Stroke, StrokeKind, Ui, Vec2, vec2,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{IsIconic, SW_RESTORE, SetForegroundWindow, ShowWindow, WM_CLOSE};

use crate::config::{Config, DARKNESS, DISTANCE, FADE_MS, SuspendKey};
use crate::tab::Tab;
use crate::win::picker::Picker;
use crate::win::{self, admin, autostart, windows};

pub const TITLE: &str = "kamoi 設定";
const ICON_PNG: &[u8] = include_bytes!("../assets/icon-256.png");
const ACCENT: Color32 = Color32::from_rgb(0x2F, 0x7D, 0xE1);
const TABS_WIDTH: f32 = 156.0;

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
        Ok(Self { process: win::spawn_self(crate::BACKGROUND_ARG)?, since: Instant::now() })
    }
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
        self.changed_at = None;
        self.saved = self.config.clone();
        match self.config.save(&crate::config_path()) {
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
        if self.picker.is_some() || self.running.is_some() {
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
    use egui::{Event, OutputCommand, PlatformOutput, PointerButton, Pos2, RawInput, Rect, Role, pos2};

    /// Whether the resident process runs, and the error on show.
    type Notices = (bool, Option<&'static str>);

    fn app_on_the_dim_tab((engine_runs, error): Notices) -> App {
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
            engine_runs,
            starting: None,
            engine_is_elevated: false,
            accepts_close: true,
            engine_checked: Instant::now(),
        }
    }

    /// Draws one frame.
    fn draw(ctx: &egui::Context, app: &mut App, events: Vec<Event>) -> PlatformOutput {
        let mut frame = eframe::Frame::_new_kittest();
        let mut output = ctx.run_ui(RawInput { events, ..Default::default() }, |ui| app.content(ui, &mut frame));
        // (egui panics when it is dropped with textures nobody has taken)
        output.textures_delta.clear();
        output.platform_output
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

    /// Drags the slider to its left end and on to its right end, with the notices changing in between.
    fn darkness_after_a_drag(before: Notices, after: Notices) -> u8 {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut app = app_on_the_dim_tab(before);
        let is_darkness = |n: &Node| n.role() == Role::Slider && n.max_numeric_value() == Some((*DARKNESS.end()).into());
        let slider = place(draw(&ctx, &mut app, vec![]), is_darkness);

        draw(&ctx, &mut app, vec![Event::PointerMoved(slider.center()), button(slider.center(), true)]);
        draw(&ctx, &mut app, vec![Event::PointerMoved(slider.left_center())]);
        (app.engine_runs, app.error) = (after.0, after.1.map(str::to_owned));
        draw(&ctx, &mut app, vec![]);
        draw(&ctx, &mut app, vec![Event::PointerMoved(slider.right_center())]);
        app.config.dim.darkness
    }

    #[test]
    fn a_slider_follows_the_pointer_to_the_end_when_a_notice_comes_or_goes_during_the_drag() {
        let cases: [(&str, Notices, Notices); 3] = [
            ("an error appears", (true, None), (true, Some("error"))),
            ("the notice of the missing process appears", (true, None), (false, None)),
            ("an error disappears", (true, Some("error")), (true, None)),
        ];

        let reached = cases.map(|(change, before, after)| (change, darkness_after_a_drag(before, after)));

        assert_eq!(reached, cases.map(|(change, ..)| (change, *DARKNESS.end())));
    }

    #[test]
    fn a_selected_error_stays_selected_when_the_notice_of_the_missing_process_appears() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut app = app_on_the_dim_tab((true, Some("some error text")));
        let error = place(draw(&ctx, &mut app, vec![]), |n| n.role() == Role::Label && n.value() == Some("some error text"));
        draw(&ctx, &mut app, vec![Event::PointerMoved(error.left_center()), button(error.left_center(), true)]);
        draw(&ctx, &mut app, vec![Event::PointerMoved(error.right_center())]);
        draw(&ctx, &mut app, vec![button(error.right_center(), false)]);

        app.engine_runs = false;
        draw(&ctx, &mut app, vec![]);
        let copied = draw(&ctx, &mut app, vec![Event::Copy]).commands;

        assert_eq!(copied, [OutputCommand::CopyText("some error text".into())]);
    }
}

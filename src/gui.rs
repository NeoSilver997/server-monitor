//! Desktop window: service rows, settings, scan, consoles and the metrics overlay.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui;

use crate::config::{
    self, load_daily, load_dashboard, load_services_or_default, save_daily, save_dashboard,
    save_services, Daily, Dashboard, Paths, Service,
};
use crate::gputaskman;
use crate::logs::{self, append_log, service_log_path};
use crate::metrics::{self, field_title, fields_from_order, known_field, FIELD_GROUPS};
use crate::netcheck::{self, probe};
use crate::process::{self, start_service, stop_service, Candidate};
use crate::textutil::{self, arg_lines, clock, first_number, is_local, today, CONSOLE_TAIL_BYTES};

const TILE_W: f32 = 190.0;
const GPU_TILE_W: f32 = 280.0;
const GPU_TILE_VALUE_CHARS: usize = 52;
const DASH_TILE_GAP: f32 = 6.0;
const DASH_FRAME_PADDING: f32 = 16.0;
const SERVICE_GRID_FIXED_WIDTH: f32 = 210.0 + 110.0 + 80.0 + 56.0 + 4.0 * 12.0;
const SERVICE_ACTION_MIN_WIDTH: f32 = 200.0;

pub fn run() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Server Watcher")
            .with_inner_size([1000.0, 700.0])
            .with_min_inner_size([760.0, 480.0]),
        persist_window: false,
        ..Default::default()
    };
    eframe::run_native(
        "Server Watcher",
        options,
        Box::new(|cc| Ok(Box::new(WatcherApp::new(cc)))),
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Running,
    Up,
    Checking,
    Stopped,
}

impl State {
    fn text(self) -> &'static str {
        match self {
            State::Running => "▶ running",
            State::Up => "● up",
            State::Checking => "◐ checking",
            State::Stopped => "■ stopped",
        }
    }
    fn color(self) -> egui::Color32 {
        match self {
            State::Running => egui::Color32::from_rgb(0x33, 0xff, 0x33),
            State::Up => egui::Color32::from_rgb(0x33, 0xcc, 0xff),
            State::Checking => egui::Color32::from_rgb(0xff, 0xaa, 0x00),
            State::Stopped => egui::Color32::from_rgb(0xff, 0x33, 0x33),
        }
    }
}

struct Row {
    state: State,
    last: Option<String>,
    last_at: Option<Instant>,
    pid: Option<u32>,
}

struct Draft {
    name: String,
    host: String,
    port: String,
    interval: String,
    url: String,
    path: String,
    args: String,
    cwd: String,
    auto: bool,
}

struct ConsoleView {
    text: String,
    size: u64,
    read_at: Instant,
}

enum Msg {
    Probe { key: String, port_ok: bool, healthy: bool },
    Scan(Result<Vec<Candidate>, String>),
    MetricsFallbackStarted(String),
    Metrics(MetricsData),
}

enum MetricsData {
    Endpoint(Vec<(String, String)>),
    GpuTaskMan(Vec<(String, String)>),
    Unavailable(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DashboardSource {
    Endpoint,
    GpuTaskMan,
    Unavailable,
}

struct Model {
    paths: Paths,
    ctx: egui::Context,
    tx: Sender<Msg>,
    services: Vec<Service>,
    rows: HashMap<String, Row>,
    log: Vec<String>,
    summary: String,
    down_only: bool,
    log_day: String,
    last_loop: Option<Instant>,
    force: bool,
    inflight: HashSet<String>,
    error: Option<String>,
    settings_open: bool,
    settings_tab: usize,
    drafts: Vec<Draft>,
    field_order: HashMap<String, i32>,
    scan_open: bool,
    scanning: bool,
    candidates: Vec<Candidate>,
    scan_sel: HashSet<usize>,
    scan_sort: usize,
    scan_desc: bool,
    consoles: Vec<String>,
    console_cache: HashMap<String, ConsoleView>,
    dash_open: bool,
    dash_edit: bool,
    dash: Dashboard,
    dash_source: DashboardSource,
    dash_values: Vec<(String, String)>,
    dash_stamp: String,
    dash_fetching: bool,
    next_fetch: Option<Instant>,
    dash_layout: (usize, usize),
    daily: Daily,
}

struct WatcherApp {
    model: Arc<Mutex<Model>>,
    rx: Receiver<Msg>,
}

fn lock(model: &Mutex<Model>) -> MutexGuard<'_, Model> {
    model.lock().unwrap_or_else(|e| e.into_inner())
}

impl WatcherApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = egui::Color32::from_rgb(0x1e, 0x1e, 0x1e);
        visuals.window_fill = egui::Color32::from_rgb(0x1e, 0x1e, 0x1e);
        visuals.extreme_bg_color = egui::Color32::from_rgb(0x11, 0x11, 0x11);
        cc.egui_ctx.set_visuals(visuals);

        let (tx, rx) = mpsc::channel();
        let paths = Paths::cwd();
        let services = load_services_or_default(&paths.config());
        let dash = load_dashboard(&paths.dashboard());
        let mut model = Model {
            paths,
            ctx: cc.egui_ctx.clone(),
            tx,
            services,
            rows: HashMap::new(),
            log: Vec::new(),
            summary: "servers  up 0 / down 0".into(),
            down_only: false,
            log_day: today(),
            last_loop: None,
            force: false,
            inflight: HashSet::new(),
            error: None,
            settings_open: false,
            settings_tab: 0,
            drafts: Vec::new(),
            field_order: HashMap::new(),
            scan_open: false,
            scanning: false,
            candidates: Vec::new(),
            scan_sel: HashSet::new(),
            scan_sort: 0,
            scan_desc: false,
            consoles: Vec::new(),
            console_cache: HashMap::new(),
            dash_open: false,
            dash_edit: false,
            dash,
            dash_source: DashboardSource::Endpoint,
            dash_values: Vec::new(),
            dash_stamp: "updated never".into(),
            dash_fetching: false,
            next_fetch: None,
            dash_layout: (0, 0),
            daily: load_daily(&Paths::cwd().daily()),
        };
        // daily path used the cwd twice; keep the one already stored.
        model.daily = load_daily(&model.paths.daily());
        renumber(&mut model);
        sync_rows(&mut model);
        update_summary(&mut model);
        Self { model: Arc::new(Mutex::new(model)), rx }
    }
}

impl eframe::App for WatcherApp {
    fn persist_egui_memory(&self) -> bool {
        false
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        egui::Color32::TRANSPARENT.to_normalized_gamma_f32()
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain();
        let (scan, dash, consoles) = {
            let mut m = lock(&self.model);
            tick(&mut m);
            arm_metrics(&mut m);
            (m.scan_open, m.dash_open, m.consoles.clone())
        };
        // A background thread's request_repaint hits the root viewport only.
        // Child windows stay on their last frame unless the root asks them to paint.
        ctx.request_repaint_after(Duration::from_millis(400));
        if scan {
            ctx.request_repaint_of(egui::ViewportId::from_hash_of("scan"));
        }
        if dash {
            ctx.request_repaint_of(egui::ViewportId::from_hash_of("dashboard"));
        }
        for key in consoles {
            ctx.request_repaint_of(egui::ViewportId::from_hash_of(format!("console:{key}")));
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        {
            let mut m = lock(&self.model);
            draw_main(ui, &mut m);
        }
        spawn_viewports(ui.ctx(), &self.model);
    }
}

fn drain(app: &mut WatcherApp) {
    while let Ok(msg) = app.rx.try_recv() {
        let mut m = lock(&app.model);
        match msg {
            Msg::Probe { key, port_ok, healthy } => apply_probe(&mut m, key, port_ok, healthy),
            Msg::Scan(result) => {
                m.scanning = false;
                match result {
                    Ok(rows) => {
                        m.candidates = rows;
                        m.scan_sel.clear();
                    }
                    Err(e) => m.error = Some(e),
                }
            }
            Msg::MetricsFallbackStarted(error) => {
                m.dash_source = DashboardSource::GpuTaskMan;
                m.dash_edit = false;
                m.dash_values.clear();
                m.dash_layout = (0, 0);
                m.dash_stamp = "loading GpuTaskMan".into();
                logline(&mut m, format!("[{}] metrics fetch failed: {error}", clock()));
            }
            Msg::Metrics(result) => apply_metrics(&mut m, result),
        }
        update_summary(&mut m);
    }
}

fn draw_main(ui: &mut egui::Ui, m: &mut Model) {
    egui::CentralPanel::default().show(ui, |ui| {
        let (up, down) = counts(m);
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(format!("{up} up")).strong().color(State::Up.color()));
            ui.label(
                egui::RichText::new(format!("{down} down"))
                    .strong()
                    .color(if down == 0 { egui::Color32::GRAY } else { State::Stopped.color() }),
            );
            ui.add_space(8.0);
            ui.toggle_value(&mut m.down_only, "Down only");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Open Log").clicked() {
                    let path = m.paths.log();
                    if path.exists() {
                        if let Err(e) = process::open_with_shell(&path.display().to_string()) {
                            m.error = Some(e);
                        }
                    } else {
                        m.error = Some("No log yet".into());
                    }
                }
                if ui.button("Export Config").clicked() {
                    export_config(m);
                }
                if ui.button("Dashboard").clicked() {
                    m.dash_open = true;
                    m.next_fetch = Some(Instant::now());
                }
                if ui.button("Scan").clicked() {
                    m.scan_open = true;
                    begin_scan(m);
                }
                if ui.button("Settings").clicked() {
                    m.drafts = m.services.iter().map(draft_from).collect();
                    renumber(m);
                    m.settings_open = true;
                }
                let check = egui::Button::new(egui::RichText::new("Check now").strong())
                    .fill(egui::Color32::from_rgb(0x2a, 0x4a, 0x6a));
                if ui.add(check).clicked() {
                    m.force = true;
                }
            });
        });
        ui.add_space(6.0);
        let rows_h = (ui.available_height() - 168.0).max(120.0);
        egui::ScrollArea::vertical()
            .id_salt("rows")
            .max_height(rows_h)
            .auto_shrink(false)
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
            .show(ui, |ui| {
            let action_col_width =
                (ui.available_width() - SERVICE_GRID_FIXED_WIDTH).max(SERVICE_ACTION_MIN_WIDTH);
            egui::Grid::new("svc-rows")
                .num_columns(5)
                .striped(true)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    header(ui, 210.0, "Name");
                    header(ui, 110.0, "Status");
                    header(ui, 80.0, "Last check");
                    header(ui, 56.0, "Port");
                    header(ui, action_col_width, "");
                    ui.end_row();
                    let n = m.services.len();
                    let mut shown = 0;
                    for i in 0..n {
                        let name = m.services[i].name.clone();
                        let host = m.services[i].host.clone();
                        let port = m.services[i].port;
                        let key = m.services[i].key();
                        let state = m.rows.get(&key).map(|r| r.state).unwrap_or(State::Checking);
                        if m.down_only && state != State::Stopped {
                            continue;
                        }
                        shown += 1;
                        let last = m.rows.get(&key).and_then(|r| r.last.clone()).unwrap_or_else(|| "never".into());
                        let dup = m.services.iter().filter(|s| s.name == name).count() > 1;
                        let title = if dup { format!("{name}  :{port}") } else { name };
                        ui.horizontal(|ui| {
                            let (rect, _) = ui.allocate_exact_size(egui::vec2(4.0, 16.0), egui::Sense::hover());
                            ui.painter().rect_filled(rect, 1.0, state.color());
                            ui.add_sized([196.0, 18.0], egui::Label::new(&title).truncate());
                        });
                        ui.add_sized(
                            [110.0, 18.0],
                            egui::Label::new(egui::RichText::new(state.text()).strong().color(state.color())),
                        );
                        ui.add_sized(
                            [80.0, 18.0],
                            egui::Label::new(egui::RichText::new(last).color(egui::Color32::from_rgb(0xaa, 0xaa, 0xaa))),
                        );
                        if ui.link(port.to_string()).clicked() {
                            open_service(m, i);
                        }
                        ui.push_id(i, |ui| {
                            let local = is_local(&host);
                            let (can_start, start_why) = match state {
                                State::Stopped if local => (true, ""),
                                State::Stopped => (false, "Remote host"),
                                State::Checking => (false, "Still checking"),
                                _ => (false, "Already up"),
                            };
                            let can_stop = matches!(state, State::Running | State::Up);
                            ui.horizontal(|ui| {
                                if ui
                                    .add_enabled(can_start, egui::Button::new("Start"))
                                    .on_disabled_hover_text(start_why)
                                    .clicked()
                                {
                                    start_now(m, i);
                                }
                                if ui
                                    .add_enabled(can_stop, egui::Button::new("Stop"))
                                    .on_disabled_hover_text("Nothing is listening")
                                    .clicked()
                                {
                                    stop_now(m, i);
                                }
                                if ui.button("Console").clicked() {
                                    let key = m.services[i].key();
                                    if !m.consoles.contains(&key) {
                                        m.consoles.push(key);
                                    }
                                }
                            });
                        });
                        ui.end_row();
                    }
                    if shown == 0 {
                        ui.label(if m.down_only { "Nothing is down." } else { "No services." });
                        ui.end_row();
                    }
                });
        });
        ui.add_space(8.0);
        ui.label(egui::RichText::new("log").small().color(egui::Color32::GRAY));
        egui::ScrollArea::vertical()
            .id_salt("log")
            .stick_to_bottom(true)
            .max_height(140.0)
            .auto_shrink(false)
            .show(ui, |ui| {
            if m.log.is_empty() {
                ui.label(egui::RichText::new("No events yet.").color(egui::Color32::GRAY));
            }
            for line in &m.log {
                ui.label(egui::RichText::new(line).monospace().color(log_color(line)));
            }
        });
        if m.error.is_some() {
            let text = m.error.clone().unwrap_or_default();
            let mut close = false;
            egui::Window::new("Notice").collapsible(false).resizable(false).show(ui.ctx(), |ui| {
                ui.label(&text);
                if ui.button("OK").clicked() {
                    close = true;
                }
            });
            if close {
                m.error = None;
            }
        }
    });
}

fn header(ui: &mut egui::Ui, w: f32, text: &str) {
    ui.add_sized(
        [w, 16.0],
        egui::Label::new(egui::RichText::new(text).small().strong().color(egui::Color32::GRAY)),
    );
}

fn log_color(line: &str) -> egui::Color32 {
    if line.contains("FAILED") {
        egui::Color32::from_rgb(0xff, 0x66, 0x66)
    } else if line.contains("started") || line.contains("daily max") {
        egui::Color32::from_rgb(0x66, 0xff, 0x99)
    } else if line.contains("auto-restart off") || line.contains("not startable") {
        egui::Color32::from_rgb(0x88, 0x88, 0x88)
    } else {
        egui::Color32::from_rgb(0x00, 0xff, 0x66)
    }
}

fn spawn_viewports(ctx: &egui::Context, model: &Arc<Mutex<Model>>) {
    let (settings, scan, dash, consoles) = {
        let m = lock(model);
        (m.settings_open, m.scan_open, m.dash_open, m.consoles.clone())
    };
    if settings {
        let model = model.clone();
        ctx.show_viewport_deferred(
            egui::ViewportId::from_hash_of("settings"),
            egui::ViewportBuilder::default()
                .with_title("Settings")
                .with_inner_size([1100.0, 720.0]),
            move |ui, _class| settings_viewport(&model, ui),
        );
    }
    if scan {
        let model = model.clone();
        ctx.show_viewport_deferred(
            egui::ViewportId::from_hash_of("scan"),
            egui::ViewportBuilder::default()
                .with_title("Scan running services")
                .with_inner_size([1100.0, 460.0]),
            move |ui, _class| scan_viewport(&model, ui),
        );
    }
    if dash {
        let model = model.clone();
        ctx.show_viewport_deferred(
            egui::ViewportId::from_hash_of("dashboard"),
            egui::ViewportBuilder::default()
                .with_title("Monitor dashboard")
                .with_decorations(false)
                .with_transparent(true)
                .with_taskbar(true)
                .with_resizable(true)
                .with_window_level(egui::viewport::WindowLevel::AlwaysOnTop)
                .with_inner_size([420.0, 320.0]),
            move |ui, _class| dash_viewport(&model, ui),
        );
    }
    for key in consoles {
        let model = model.clone();
        let title = format!("{key} console");
        ctx.show_viewport_deferred(
            egui::ViewportId::from_hash_of(format!("console:{key}")),
            egui::ViewportBuilder::default()
                .with_title(title)
                .with_inner_size([860.0, 440.0]),
            move |ui, _class| console_viewport(&model, ui, &key),
        );
    }
}

fn viewport_panel(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::CentralPanel::default().show(ui, |ui| add(ui));
}

fn settings_viewport(model: &Mutex<Model>, ui: &mut egui::Ui) {
    if ui.ctx().input(|i| i.viewport().close_requested()) {
        lock(model).settings_open = false;
        return;
    }
    viewport_panel(ui, |ui| {
        let mut m = lock(model);
        ui.horizontal(|ui| {
            for (i, name) in ["Services", "Dashboard"].iter().enumerate() {
                let selected = m.settings_tab == i;
                let text = if selected {
                    egui::RichText::new(*name).strong()
                } else {
                    egui::RichText::new(*name)
                };
                if ui.selectable_label(selected, text).clicked() {
                    m.settings_tab = i;
                }
            }
        });
        ui.separator();
        if m.settings_tab == 0 {
            services_tab(ui, &mut m);
        } else {
            dashboard_tab(ui, &mut m);
        }
    });
}

fn services_tab(ui: &mut egui::Ui, m: &mut Model) {
    ui.horizontal(|ui| {
        if ui.button("Save").clicked() {
            if let Err(e) = save_drafts(m) {
                m.error = Some(e);
            } else {
                m.settings_open = false;
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        if ui.button("Add Row").clicked() {
            m.drafts.push(Draft {
                name: String::new(),
                host: "127.0.0.1".into(),
                port: String::new(),
                interval: "60".into(),
                url: String::new(),
                path: String::new(),
                args: String::new(),
                cwd: String::new(),
                auto: true,
            });
        }
        ui.label(egui::RichText::new("dashboard changes apply without Save").small().color(egui::Color32::GRAY));
    });
    egui::ScrollArea::vertical().id_salt("settings-services").show(ui, |ui| {
        let mut remove: Option<usize> = None;
        for (i, d) in m.drafts.iter_mut().enumerate() {
            ui.push_id(i, |ui| {
            egui::Frame::new()
                .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(0x33, 0x33, 0x33)))
                .inner_margin(8.0)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(format!("row {}", i + 1));
                        if ui.small_button("remove").clicked() {
                            remove = Some(i);
                        }
                    });
                    egui::Grid::new(("svc", i)).num_columns(2).show(ui, |ui| {
                        ui.label("Name");
                        ui.add(egui::TextEdit::singleline(&mut d.name).desired_width(280.0));
                        ui.end_row();
                        ui.label("Host");
                        ui.add(egui::TextEdit::singleline(&mut d.host).desired_width(180.0));
                        ui.end_row();
                        ui.label("Port");
                        ui.add(egui::TextEdit::singleline(&mut d.port).desired_width(80.0));
                        ui.end_row();
                        ui.label("Interval");
                        ui.add(egui::TextEdit::singleline(&mut d.interval).desired_width(80.0));
                        ui.end_row();
                        ui.label("URL");
                        ui.add(egui::TextEdit::singleline(&mut d.url).desired_width(360.0));
                        ui.end_row();
                        ui.label("Call path");
                        ui.add(egui::TextEdit::multiline(&mut d.path).desired_width(420.0).desired_rows(2));
                        ui.end_row();
                        ui.label("Args (one per line)");
                        ui.add(egui::TextEdit::multiline(&mut d.args).desired_width(420.0).desired_rows(3));
                        ui.end_row();
                        ui.label("Working dir");
                        ui.add(egui::TextEdit::multiline(&mut d.cwd).desired_width(420.0).desired_rows(2));
                        ui.end_row();
                        ui.label("Auto restart");
                        ui.checkbox(&mut d.auto, "");
                        ui.end_row();
                    });
                });
            });
            ui.add_space(4.0);
        }
        if let Some(i) = remove {
            m.drafts.remove(i);
        }
    });
}

fn dashboard_tab(ui: &mut egui::Ui, m: &mut Model) {
    let mut url = m.dash.url.clone();
    ui.horizontal(|ui| {
        ui.label("Metrics URL");
        let resp = ui.add(egui::TextEdit::singleline(&mut url).desired_width(420.0));
        if resp.changed() && !url.trim().is_empty() && url != m.dash.url {
            m.dash.url = url.trim().to_string();
            let _ = save_dashboard(&m.paths.dashboard(), &m.dash);
            logline(m, format!("[{}] dashboard url {}", clock(), m.dash.url));
            m.next_fetch = Some(Instant::now());
        }
    });
    let mut token = m.dash.metrics_token.clone();
    ui.horizontal(|ui| {
        ui.label("Metrics token");
        let resp = ui.add(
            egui::TextEdit::singleline(&mut token)
                .desired_width(300.0)
                .password(true),
        );
        if resp.changed() && token != m.dash.metrics_token {
            m.dash.metrics_token = token;
            if let Err(e) = save_dashboard(&m.paths.dashboard(), &m.dash) {
                m.error = Some(e);
            }
            m.next_fetch = Some(Instant::now());
        }
    });
    let mut pct = (m.dash.opacity * 100.0).round() as i32;
    ui.horizontal(|ui| {
        ui.label("Opacity");
        let resp = ui.add(egui::DragValue::new(&mut pct).range(40..=100).suffix("%"));
        if resp.changed() {
            m.dash.opacity = (pct as f64 / 100.0).clamp(0.4, 1.0);
            let _ = save_dashboard(&m.paths.dashboard(), &m.dash);
        }
        if resp.drag_stopped() || (resp.changed() && !resp.dragged()) {
            logline(m, format!("[{}] dashboard opacity {pct}%", clock()));
        }
    });
    let mut refresh = m.dash.refresh as i32;
    ui.horizontal(|ui| {
        ui.label("Refresh");
        let resp = ui.add(egui::DragValue::new(&mut refresh).range(5..=600).suffix(" s"));
        if resp.changed() {
            m.dash.refresh = (refresh as u64).clamp(5, 600);
            let _ = save_dashboard(&m.paths.dashboard(), &m.dash);
            m.next_fetch = Some(Instant::now() + Duration::from_secs(m.dash.refresh));
        }
        if resp.drag_stopped() || (resp.changed() && !resp.dragged()) {
            logline(m, format!("[{}] dashboard refresh {}s", clock(), m.dash.refresh));
        }
        ui.label(egui::RichText::new("applies immediately").small().color(egui::Color32::GRAY));
    });
    let selected = m.field_order.values().filter(|n| **n > 0).count();
    ui.label(egui::RichText::new(format!("{selected} selected")).small().strong());
    ui.label(egui::RichText::new("number = tile order, blank or 0 hides").small().color(egui::Color32::GRAY));
    egui::ScrollArea::vertical().id_salt("settings-fields").show(ui, |ui| {
        let mut edits: Vec<(String, i32)> = Vec::new();
        for (group, keys) in FIELD_GROUPS {
            ui.label(egui::RichText::new(*group).small().strong().color(egui::Color32::GRAY));
            ui.horizontal_wrapped(|ui| {
                for key in *keys {
                    let mut n = m.field_order.get(*key).copied().unwrap_or(0);
                    ui.push_id(*key, |ui| {
                    ui.horizontal(|ui| {
                        let resp = ui.add(egui::DragValue::new(&mut n).range(0..=99));
                        ui.label(field_title(key));
                        if resp.changed() {
                            edits.push(((*key).to_string(), n));
                        }
                    });
                    });
                }
            });
        }
        for (key, n) in edits {
            apply_number(m, &key, n);
            let title = field_title(&key);
            if n > 0 {
                logline(m, format!("[{}] dashboard field {title} order {n}", clock()));
            } else {
                logline(m, format!("[{}] dashboard field {title} off", clock()));
            }
        }
    });
}

fn scan_viewport(model: &Mutex<Model>, ui: &mut egui::Ui) {
    if ui.ctx().input(|i| i.viewport().close_requested()) {
        lock(model).scan_open = false;
        return;
    }
    viewport_panel(ui, |ui| {
        let mut m = lock(model);
        ui.label("Running python/node services. Call path prefers the script.");
        if m.scanning {
            ui.label("Scanning…");
        }
        ui.horizontal(|ui| {
            if ui.button("Rescan").clicked() {
                begin_scan(&mut m);
            }
            if ui.button("Add Selected").clicked() {
                add_selected(&mut m);
            }
            if ui.button("Export CSV + JSON").clicked() {
                export_scan(&mut m);
            }
        });
        if m.candidates.is_empty() && !m.scanning {
            ui.label(egui::RichText::new("Nothing found.").color(egui::Color32::from_rgb(0xff, 0x88, 0x88)));
        }
        let cols = ["Process", "Call path", "Working dir", "Port", "PID", "Flag", "Command"];
        let widths = [90.0_f32, 280.0, 220.0, 56.0, 64.0, 64.0, 360.0];
        let mut order: Vec<usize> = (0..m.candidates.len()).collect();
        let sort = m.scan_sort;
        let desc = m.scan_desc;
        order.sort_by(|&a, &b| {
            let av = scan_cell(&m.candidates[a], sort);
            let bv = scan_cell(&m.candidates[b], sort);
            let ord = if sort == 3 || sort == 4 {
                av.parse::<u64>().unwrap_or(0).cmp(&bv.parse::<u64>().unwrap_or(0))
            } else {
                av.to_lowercase().cmp(&bv.to_lowercase())
            };
            if desc { ord.reverse() } else { ord }
        });
        egui::ScrollArea::both().id_salt("scan-rows").show(ui, |ui| {
            egui::Grid::new("scan-grid").num_columns(8).striped(true).spacing([8.0, 4.0]).show(ui, |ui| {
                ui.label("");
                for (i, title) in cols.iter().enumerate() {
                    let mark = if m.scan_sort == i {
                        if m.scan_desc { " ↓" } else { " ↑" }
                    } else {
                        ""
                    };
                    if ui.button(format!("{title}{mark}")).clicked() {
                        if m.scan_sort == i {
                            m.scan_desc = !m.scan_desc;
                        } else {
                            m.scan_sort = i;
                            m.scan_desc = false;
                        }
                    }
                }
                ui.end_row();
                for idx in order {
                    let worker = m.candidates[idx].flag == "worker";
                    let color = if worker {
                        egui::Color32::from_rgb(0xff, 0x88, 0x88)
                    } else {
                        egui::Color32::from_rgb(0xcc, 0xff, 0xcc)
                    };
                    ui.push_id(idx, |ui| {
                        let mut on = m.scan_sel.contains(&idx);
                        if ui.checkbox(&mut on, "").changed() {
                            if on { m.scan_sel.insert(idx); } else { m.scan_sel.remove(&idx); }
                        }
                    });
                    for col in 0..7 {
                        let text = scan_cell(&m.candidates[idx], col);
                        ui.add_sized(
                            [widths[col], 18.0],
                            egui::Label::new(egui::RichText::new(&text).monospace().color(color)).truncate(),
                        )
                        .on_hover_text(text);
                    }
                    ui.end_row();
                }
            });
        });
    });
}

fn console_viewport(model: &Mutex<Model>, ui: &mut egui::Ui, key: &str) {
    if ui.ctx().input(|i| i.viewport().close_requested()) {
        lock(model).consoles.retain(|k| k != key);
        return;
    }
    viewport_panel(ui, |ui| {
        let mut m = lock(model);
        let Some(idx) = m.services.iter().position(|s| s.key() == key) else {
            m.consoles.retain(|k| k != key);
            ui.label("This service is no longer in the list.");
            return;
        };
        let path = service_log_path(&m.paths, &m.services[idx]);
        ui.label(egui::RichText::new(path.display().to_string()).small().color(egui::Color32::GRAY));
        ui.label(egui::RichText::new("resets on restart and daily, previous run kept as .1 … .5").small().color(egui::Color32::GRAY));
        refresh_console(&mut m, key, &path);
        let text = m.console_cache.get(key).map(|c| c.text.clone()).unwrap_or_else(|| "(no output yet)".into());
        egui::ScrollArea::both().id_salt("console").stick_to_bottom(true).show(ui, |ui| {
            ui.label(egui::RichText::new(text).monospace().color(egui::Color32::from_rgb(0x00, 0xff, 0x66)));
        });
        if ui.button("stop").clicked() {
            stop_now(&mut m, idx);
        }
    });
}

fn dash_viewport(model: &Mutex<Model>, ui: &mut egui::Ui) {
    if ui.ctx().input(|i| i.viewport().close_requested()) {
        lock(model).dash_open = false;
        return;
    }
    let alpha = (lock(model).dash.opacity.clamp(0.4, 1.0) * 255.0) as u8;
    let bg = egui::Color32::from_rgba_unmultiplied(0x16, 0x16, 0x16, alpha);
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(bg).inner_margin(8.0))
        .show(ui, |ui| {
                let mut m = lock(model);
                ui.horizontal(|ui| {
                    let drag = ui.add(egui::Label::new(egui::RichText::new("Monitor").strong()).sense(egui::Sense::drag()));
                    if drag.dragged() {
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("x").clicked() {
                            m.dash_open = false;
                            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        if ui.button("-").clicked() {
                            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                        }
                        if m.dash_source == DashboardSource::Endpoint {
                            let edit_label = if m.dash_edit { "done" } else { "edit" };
                            if ui.button(edit_label).clicked() {
                                m.dash_edit = !m.dash_edit;
                            }
                        }
                    });
                });
                let keys: Vec<String> = match m.dash_source {
                    DashboardSource::Endpoint => {
                        m.dash.fields.iter().filter(|k| known_field(k)).cloned().collect()
                    }
                    DashboardSource::GpuTaskMan => {
                        m.dash_values.iter().map(|(key, _)| key.clone()).collect()
                    }
                    DashboardSource::Unavailable => Vec::new(),
                };
                if keys.is_empty() {
                    let message = match m.dash_source {
                        DashboardSource::Endpoint => "No metrics selected.",
                        DashboardSource::GpuTaskMan => "Waiting for GpuTaskMan data.",
                        DashboardSource::Unavailable => "No metrics or GpuTaskMan data available.",
                    };
                    ui.label(egui::RichText::new(message).color(egui::Color32::GRAY));
                }
                let gpu_mode = m.dash_source == DashboardSource::GpuTaskMan;
                let tile_width = if gpu_mode { GPU_TILE_W } else { TILE_W };
                let min_width = if gpu_mode {
                    GPU_TILE_W * 2.0 + DASH_TILE_GAP
                } else {
                    TILE_W
                };
                let width = ui.available_width().max(min_width);
                let cols = (((width + DASH_TILE_GAP) / (tile_width + DASH_TILE_GAP)).floor() as usize)
                    .clamp(1, 6);
                let n = keys.len().max(1);
                if m.dash_layout != (cols, keys.len()) {
                    let rows = (n + cols - 1) / cols;
                    let row_height = if gpu_mode || m.dash_edit { 78.0 } else { 58.0 };
                    let height = rows as f32 * row_height + 130.0;
                    let viewport_width = if gpu_mode {
                        width + DASH_FRAME_PADDING
                    } else {
                        width.max(420.0)
                    };
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(viewport_width, height)));
                    m.dash_layout = (cols, keys.len());
                }
                let mut drop_key: Option<String> = None;
                let mut move_key: Option<(String, isize)> = None;
                egui::Grid::new("tiles").num_columns(cols).spacing([6.0, 6.0]).show(ui, |ui| {
                    for (i, key) in keys.iter().enumerate() {
                        ui.push_id(key, |ui| {
                        let value = m.dash_values.iter().find(|(k, _)| k == key).map(|(_, v)| {
                            textutil::clip(v, if gpu_mode { GPU_TILE_VALUE_CHARS } else { 32 })
                        }).unwrap_or_else(|| "-".into());
                        let tile = egui::Frame::new()
                            .fill(egui::Color32::from_rgb(0x1e, 0x1e, 0x1e))
                            .inner_margin(6.0)
                            .show(ui, |ui| {
                                ui.set_min_width(tile_width - 16.0);
                                if gpu_mode {
                                    ui.set_min_height(54.0);
                                }
                                ui.horizontal(|ui| {
                                    let title = match m.dash_source {
                                        DashboardSource::GpuTaskMan => gputaskman::field_title(key),
                                        _ => field_title(key),
                                    };
                                    ui.label(egui::RichText::new(title).small().color(egui::Color32::GRAY));
                                    if m.dash_source == DashboardSource::Endpoint && m.dash_edit {
                                        if ui.small_button("up").clicked() {
                                            move_key = Some((key.clone(), -1));
                                        }
                                        if ui.small_button("dn").clicked() {
                                            move_key = Some((key.clone(), 1));
                                        }
                                    }
                                });
                                let resp = ui.add(
                                    egui::Label::new(egui::RichText::new(value).strong().color(egui::Color32::from_rgb(0x00, 0xff, 0x66)))
                                        .sense(egui::Sense::click_and_drag()),
                                );
                                if resp.double_clicked()
                                    && m.dash_source == DashboardSource::Endpoint
                                {
                                    drop_key = Some(key.clone());
                                }
                                if resp.dragged() {
                                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
                                }
                            });
                        let _ = tile;
                        });
                        if (i + 1) % cols == 0 {
                            ui.end_row();
                        }
                    }
                });
                if let Some(key) = drop_key.filter(|_| m.dash_source == DashboardSource::Endpoint) {
                    m.dash.fields.retain(|k| k != &key);
                    renumber(&mut m);
                    let _ = save_dashboard(&m.paths.dashboard(), &m.dash);
                    logline(&mut m, format!("[{}] dashboard field {} off", clock(), field_title(&key)));
                    m.dash_layout = (0, 0);
                }
                if let Some((key, delta)) =
                    move_key.filter(|_| m.dash_source == DashboardSource::Endpoint)
                {
                    move_field(&mut m.dash.fields, &key, delta);
                    renumber(&mut m);
                    let _ = save_dashboard(&m.paths.dashboard(), &m.dash);
                    let pos = m.dash.fields.iter().position(|k| k == &key).unwrap_or(0) + 1;
                    logline(&mut m, format!("[{}] dashboard tile {} -> #{pos}", clock(), field_title(&key)));
                }
                let (up, down) = counts(&m);
                ui.label(format!("servers  up {up} / down {down}"));
                ui.label(&m.dash_stamp);
                if ui.button("refresh now").clicked() {
                    m.next_fetch = Some(Instant::now());
                }
            });
}

fn tick(m: &mut Model) {
    let due_loop = m.last_loop.map(|t| t.elapsed() >= Duration::from_secs(1)).unwrap_or(true);
    if !due_loop && !m.force {
        return;
    }
    m.last_loop = Some(Instant::now());
    let today = today();
    if today != m.log_day {
        m.log_day = today;
        let n = logs::roll_day(&m.paths, &m.services);
        logline(m, format!("[{}] daily log rollover ({n} file(s) rotated)", clock()));
    }
    let force = m.force;
    m.force = false;
    let jobs: Vec<(String, String, u16, String)> = m
        .services
        .iter()
        .filter(|s| {
            let key = s.key();
            if m.inflight.contains(&key) {
                return false;
            }
            if force {
                return true;
            }
            match m.rows.get(&key).and_then(|r| r.last_at) {
                None => true,
                Some(t) => t.elapsed() >= Duration::from_secs(s.interval.max(1)),
            }
        })
        .map(|s| (s.key(), s.host.clone(), s.port, s.url.clone()))
        .collect();
    for (key, _, _, _) in &jobs {
        m.inflight.insert(key.clone());
        if let Some(row) = m.rows.get_mut(key) {
            row.state = State::Checking;
            row.last_at = Some(Instant::now());
            row.last = Some(clock());
        }
    }
    for (key, host, port, url) in jobs {
        let tx = m.tx.clone();
        let ctx = m.ctx.clone();
        thread::spawn(move || {
            let (port_ok, healthy) = probe(&host, port, &url, "");
            let _ = tx.send(Msg::Probe { key, port_ok, healthy });
            ctx.request_repaint();
        });
    }
    update_summary(m);
}

fn apply_probe(m: &mut Model, key: String, port_ok: bool, healthy: bool) {
    m.inflight.remove(&key);
    let Some(idx) = m.services.iter().position(|s| s.key() == key) else {
        return;
    };
    if healthy {
        let pid = m.rows.get(&key).and_then(|r| r.pid);
        let alive = pid.map(process::pid_alive).unwrap_or(false);
        let local = is_local(&m.services[idx].host);
        let state = if alive && local { State::Running } else { State::Up };
        if let Some(row) = m.rows.get_mut(&key) {
            row.state = state;
        }
        return;
    }
    if let Some(row) = m.rows.get_mut(&key) {
        row.state = State::Stopped;
    }
    let reason = if port_ok { "HTTP fail" } else { "port closed" };
    let local = is_local(&m.services[idx].host);
    if !local {
        logline(m, format!("[{}] {key} ({reason}) -> remote, not startable", clock()));
        return;
    }
    if !m.services[idx].auto_restart {
        logline(m, format!("[{}] {key} ({reason}) -> auto-restart off", clock()));
        return;
    }
    logline(m, format!("[{}] {key} ({reason}) -> starting", clock()));
    match start_service(&m.services[idx], &m.paths, true) {
        Ok(pid) => {
            m.services[idx].restarts += 1;
            let total = m.services[idx].restarts;
            let cmd = m.services[idx].cmd.join(" ");
            if let Err(e) = save_services(&m.paths.config(), &m.services) {
                logline(m, format!("[{}] FAILED to save settings: {e}", clock()));
            }
            if let Some(row) = m.rows.get_mut(&key) {
                row.pid = Some(pid);
                row.state = State::Running;
            }
            logline(m, format!("[{}] started: {cmd} (total restarts: {total})", clock()));
        }
        Err(e) => logline(m, format!("[{}] FAILED {key}: {e}", clock())),
    }
}

fn arm_metrics(m: &mut Model) {
    if !m.dash_open || m.dash_fetching {
        return;
    }
    let due = match m.next_fetch {
        None => false,
        Some(t) => Instant::now() >= t,
    };
    if !due {
        return;
    }
    m.dash_fetching = true;
    m.next_fetch = Some(Instant::now() + Duration::from_secs(m.dash.refresh.max(1)));
    let url = m.dash.url.clone();
    let token = m.dash.metrics_token.clone();
    let gpu_exe = m
        .dash
        .extra
        .get("gputaskman_exe")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    let tx = m.tx.clone();
    let ctx = m.ctx.clone();
    thread::spawn(move || {
        let result = match netcheck::fetch_metrics(&url, &token, Duration::from_secs(3)) {
            Ok(data) => MetricsData::Endpoint(
                metrics::metric_values(&data)
                    .into_iter()
                    .map(|(k, v)| (k.to_string(), v))
                    .collect(),
            ),
            Err(error) => {
                let _ = tx.send(Msg::MetricsFallbackStarted(error));
                ctx.request_repaint();
                match gputaskman::collect_values(gpu_exe.as_deref()) {
                    Ok(values) => MetricsData::GpuTaskMan(values),
                    Err(error) => MetricsData::Unavailable(error),
                }
            }
        };
        let _ = tx.send(Msg::Metrics(result));
        ctx.request_repaint();
    });
}

fn apply_metrics(m: &mut Model, result: MetricsData) {
    m.dash_fetching = false;
    match result {
        MetricsData::Endpoint(values) => {
            if m.dash_source != DashboardSource::Endpoint {
                m.dash_layout = (0, 0);
            }
            m.dash_source = DashboardSource::Endpoint;
            for key in m.dash.fields.clone() {
                if let Some((_, text)) = values.iter().find(|(k, _)| k == &key) {
                    note_extreme(m, &key, text);
                }
            }
            m.dash_values = values;
            m.dash_stamp = format!("updated {}", clock());
        }
        MetricsData::GpuTaskMan(values) => {
            m.dash_source = DashboardSource::GpuTaskMan;
            m.dash_edit = false;
            m.dash_values = values;
            m.dash_layout = (0, 0);
            m.dash_stamp = format!("GpuTaskMan only - updated {}", clock());
        }
        MetricsData::Unavailable(error) => {
            m.dash_source = DashboardSource::Unavailable;
            m.dash_values.clear();
            m.dash_layout = (0, 0);
            m.dash_stamp = format!("no GPU data: {}", textutil::clip(&error, 70));
            logline(m, format!("[{}] GpuTaskMan fallback failed: {error}", clock()));
        }
    }
}

fn note_extreme(m: &mut Model, key: &str, text: &str) {
    let Some(value) = first_number(text) else { return };
    let today = today();
    if m.daily.date != today {
        m.daily.date = today.clone();
        m.daily.fields.clear();
        logline(m, format!("[{}] daily extremes started for {today}", clock()));
        let _ = save_daily(&m.paths.daily(), &m.daily);
    }
    let mut changed = false;
    let mut log_max = false;
    {
        let rec = m.daily.fields.entry(key.to_string()).or_insert_with(|| {
            changed = true;
            vec![value, value]
        });
        if rec.len() < 2 {
            *rec = vec![value, value];
            changed = true;
        }
        if value > rec[0] {
            rec[0] = value;
            changed = true;
            log_max = true;
        }
        if value < rec[1] {
            rec[1] = value;
            changed = true;
        }
    }
    if log_max {
        logline(m, format!("[{}] {} daily max {}", clock(), field_title(key), textutil::clip(text, 32)));
    }
    if changed {
        let _ = save_daily(&m.paths.daily(), &m.daily);
    }
}

fn start_now(m: &mut Model, idx: usize) {
    let svc = &m.services[idx];
    if !is_local(&svc.host) {
        logline(m, format!("[{}] {} {}:{} is remote, cannot start locally", clock(), svc.name, svc.host, svc.port));
        return;
    }
    let key = svc.key();
    match start_service(svc, &m.paths, true) {
        Ok(pid) => {
            let name = m.services[idx].name.clone();
            let port = m.services[idx].port;
            let cmd = m.services[idx].cmd.join(" ");
            if let Some(row) = m.rows.get_mut(&key) {
                row.pid = Some(pid);
                row.state = State::Running;
            }
            logline(m, format!("[{}] {name} ({port}) manual start: {cmd}", clock()));
        }
        Err(e) => {
            let name = m.services[idx].name.clone();
            logline(m, format!("[{}] FAILED {name}: {e}", clock()));
        }
    }
}

fn stop_now(m: &mut Model, idx: usize) {
    let key = m.services[idx].key();
    let port = m.services[idx].port;
    let name = m.services[idx].name.clone();
    let pid = m.rows.get(&key).and_then(|r| r.pid);
    let pids = stop_service(port, pid);
    if let Some(row) = m.rows.get_mut(&key) {
        row.pid = None;
        row.state = State::Stopped;
    }
    if pids.is_empty() {
        logline(m, format!("[{}] {name} ({port}) was not running", clock()));
    } else {
        let list = pids.iter().map(|p| p.to_string()).collect::<Vec<_>>().join(", ");
        logline(m, format!("[{}] {name} ({port}) stopped (killed {list})", clock()));
    }
}

fn open_service(m: &mut Model, idx: usize) {
    let svc = &m.services[idx];
    let url = if svc.url.is_empty() {
        let host = if svc.host.is_empty() { "127.0.0.1" } else { svc.host.as_str() };
        format!("http://{host}:{}/", svc.port)
    } else {
        svc.url.clone()
    };
    match process::open_with_shell(&url) {
        Ok(()) => logline(m, format!("[{}] opened {url}", clock())),
        Err(e) => logline(m, format!("[{}] could not open {url}: {e}", clock())),
    }
}

fn begin_scan(m: &mut Model) {
    if m.scanning {
        return;
    }
    m.scanning = true;
    let tx = m.tx.clone();
    let ctx = m.ctx.clone();
    thread::spawn(move || {
        let result = process::scan();
        let _ = tx.send(Msg::Scan(result));
        ctx.request_repaint();
    });
}

fn add_selected(m: &mut Model) {
    if m.scan_sel.is_empty() {
        m.error = Some("Select at least one service to add".into());
        return;
    }
    let mut added = Vec::new();
    let mut skipped = Vec::new();
    let picked: Vec<usize> = m.scan_sel.iter().copied().collect();
    for idx in picked {
        let Some(c) = m.candidates.get(idx) else { continue };
        if m.services.iter().any(|s| s.port == c.port && s.name == c.name) {
            skipped.push(c.name.clone());
            continue;
        }
        added.push(c.name.clone());
        m.services.push(Service {
            name: c.name.clone(),
            host: "127.0.0.1".into(),
            port: c.port,
            interval: 60,
            url: String::new(),
            cmd: c.cmd.clone(),
            cwd: c.cwd.clone(),
            auto_restart: true,
            restarts: 0,
            extra: Default::default(),
        });
    }
    if !added.is_empty() {
        if let Err(e) = save_services(&m.paths.config(), &m.services) {
            m.error = Some(e);
            return;
        }
        sync_rows(m);
        logline(m, format!("[{}] scan added {} service(s): {}", clock(), added.len(), added.join(", ")));
    }
    if !skipped.is_empty() {
        logline(m, format!("[{}] scan skipped already configured: {}", clock(), skipped.join(", ")));
    }
    m.scan_open = false;
}

fn export_scan(m: &mut Model) {
    let headers = ["process", "path", "cwd", "port", "pid", "flag", "command"];
    let rows: Vec<Vec<String>> = m.candidates.iter().map(|c| {
        vec![c.process.clone(), c.path.clone(), c.cwd.clone(), c.port.to_string(), c.pid.to_string(), c.flag.clone(), c.cmdline.clone()]
    }).collect();
    let json: Vec<serde_json::Value> = m.candidates.iter().map(|c| {
        serde_json::json!({
            "process": c.process, "path": c.path, "cwd": c.cwd, "port": c.port, "pid": c.pid,
            "flag": c.flag, "cmdline": c.cmdline, "command": c.cmdline, "name": c.name,
            "host": "127.0.0.1", "interval": 60, "url": "", "cmd": c.cmd, "restarts": 0, "auto_restart": true,
        })
    }).collect();
    match config::write_export(&m.paths.scan_export(), &headers, &rows, &serde_json::Value::Array(json)) {
        Ok((csv, js)) => logline(m, format!("[{}] exported {} scanned service(s) to {} / {}", clock(), rows.len(), csv.display(), js.display())),
        Err(e) => m.error = Some(e),
    }
}

fn export_config(m: &mut Model) {
    let headers = ["name", "host", "path", "cwd", "port", "interval", "url", "cmd", "restarts"];
    let rows: Vec<Vec<String>> = m.services.iter().map(|s| {
        vec![
            s.name.clone(),
            if s.host.is_empty() { "127.0.0.1".into() } else { s.host.clone() },
            s.cmd.first().cloned().unwrap_or_default(),
            s.cwd.clone(),
            s.port.to_string(),
            s.interval.to_string(),
            s.url.clone(),
            s.cmd.join(" "),
            s.restarts.to_string(),
        ]
    }).collect();
    let json = serde_json::to_value(&m.services).unwrap_or(serde_json::Value::Null);
    match config::write_export(&m.paths.config_export(), &headers, &rows, &json) {
        Ok((csv, js)) => logline(m, format!("[{}] exported {} configured service(s) to {} / {}", clock(), rows.len(), csv.display(), js.display())),
        Err(e) => m.error = Some(e),
    }
}

fn save_drafts(m: &mut Model) -> Result<(), String> {
    let mut next = Vec::new();
    for (i, d) in m.drafts.iter().enumerate() {
        let name = d.name.trim();
        let port_s = d.port.trim();
        let path = d.path.trim();
        if name.is_empty() && port_s.is_empty() && path.is_empty() && d.args.trim().is_empty() {
            continue;
        }
        if name.is_empty() {
            return Err(format!("Row {}: Name is required", i + 1));
        }
        let port: u16 = port_s.parse().map_err(|_| format!("{name}: Port and Interval must be numbers"))?;
        let interval: u64 = d.interval.trim().parse().map_err(|_| format!("{name}: Port and Interval must be numbers"))?;
        let mut cmd = Vec::new();
        if !path.is_empty() {
            cmd.push(path.to_string());
        }
        cmd.extend(arg_lines(&d.args));
        let old = m.services.iter().find(|s| s.name == name);
        next.push(Service {
            name: name.to_string(),
            host: if d.host.trim().is_empty() { "127.0.0.1".into() } else { d.host.trim().to_string() },
            port,
            interval: interval.max(1),
            url: d.url.trim().to_string(),
            cmd,
            cwd: d.cwd.trim().to_string(),
            auto_restart: d.auto,
            restarts: old.map(|s| s.restarts).unwrap_or(0),
            extra: old.map(|s| s.extra.clone()).unwrap_or_default(),
        });
    }
    m.services = next;
    save_services(&m.paths.config(), &m.services)?;
    sync_rows(m);
    logline(m, format!("[{}] settings saved", clock()));
    Ok(())
}

fn draft_from(svc: &Service) -> Draft {
    let path = svc.cmd.first().cloned().unwrap_or_default();
    let args = svc.cmd.iter().skip(1).cloned().collect::<Vec<_>>().join("\n");
    Draft {
        name: svc.name.clone(),
        host: if svc.host.is_empty() { "127.0.0.1".into() } else { svc.host.clone() },
        port: svc.port.to_string(),
        interval: svc.interval.to_string(),
        url: svc.url.clone(),
        path,
        args,
        cwd: svc.cwd.clone(),
        auto: svc.auto_restart,
    }
}

fn apply_number(m: &mut Model, key: &str, n: i32) {
    if n <= 0 {
        m.field_order.remove(key);
    } else {
        m.field_order.insert(key.to_string(), n);
    }
    let order: Vec<(String, i32)> = m.field_order.iter().map(|(k, v)| (k.clone(), *v)).collect();
    m.dash.fields = fields_from_order(&order);
    let _ = save_dashboard(&m.paths.dashboard(), &m.dash);
    m.dash_layout = (0, 0);
}

fn renumber(m: &mut Model) {
    m.field_order.clear();
    for (i, key) in m.dash.fields.iter().enumerate() {
        m.field_order.insert(key.clone(), i as i32 + 1);
    }
}

fn move_field(fields: &mut Vec<String>, key: &str, delta: isize) {
    let Some(i) = fields.iter().position(|k| k == key) else { return };
    let j = (i as isize + delta).clamp(0, fields.len() as isize - 1) as usize;
    if i != j {
        fields.swap(i, j);
    }
}

fn sync_rows(m: &mut Model) {
    let keys: Vec<String> = m.services.iter().map(|s| s.key()).collect();
    m.rows.retain(|k, _| keys.iter().any(|x| x == k));
    for key in keys {
        m.rows.entry(key).or_insert(Row {
            state: State::Checking,
            last: None,
            last_at: None,
            pid: None,
        });
    }
}

fn update_summary(m: &mut Model) {
    let (up, down) = counts(m);
    m.summary = format!("servers  up {up} / down {down}");
}

fn counts(m: &Model) -> (usize, usize) {
    let up = m.rows.values().filter(|r| r.state == State::Running || r.state == State::Up).count();
    (up, m.rows.len().saturating_sub(up))
}

fn logline(m: &mut Model, msg: String) {
    append_log(&m.paths.log(), &msg);
    m.log.push(msg);
    if m.log.len() > 2000 {
        let drop_n = m.log.len() - 2000;
        m.log.drain(0..drop_n);
    }
}

fn refresh_console(m: &mut Model, key: &str, path: &std::path::Path) {
    let size = std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
    let stale = m.console_cache.get(key).map(|c| c.size != size || c.read_at.elapsed() >= Duration::from_secs(1)).unwrap_or(true);
    if !stale {
        return;
    }
    let text = logs::tail(path, CONSOLE_TAIL_BYTES);
    m.console_cache.insert(key.to_string(), ConsoleView { text, size, read_at: Instant::now() });
}

fn scan_cell(c: &Candidate, col: usize) -> String {
    match col {
        0 => c.process.clone(),
        1 => c.path.clone(),
        2 => c.cwd.clone(),
        3 => c.port.to_string(),
        4 => c.pid.to_string(),
        5 => c.flag.clone(),
        _ => c.cmdline.clone(),
    }
}

// The logic() method needs drain, which takes &mut WatcherApp. A free function keeps the borrow split.
impl WatcherApp {
    fn drain(&mut self) {
        drain(self);
    }
}

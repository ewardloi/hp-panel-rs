
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, pos2, text::LayoutJob, vec2, Align, Color32, Context, CursorIcon, FontData, FontDefinitions, FontFamily,
    FontId, Frame, Margin, Painter, PopupCloseBehavior, Rect, Response, Sense, Shape, Stroke, StrokeKind, TextFormat,
    Ui, ViewportCommand, Visuals,
};

use crate::app::{self, app, lock, CaptureResult, UiState, BATTERY_PAGE, DEVICE_PAGE, OPTIONS_PAGE, PERF_PAGE};
use crate::bios_settings;
use crate::settings::ModeDef;
use crate::sysinfo::{trim_num, BatteryInfo};
use crate::theme::{blend, fade, palette, Palette};

const F_TITLE: f32 = 18.5;
const F_STATUS: f32 = 11.7;
const F_TAB: f32 = 12.7;
const F_NAME: f32 = 13.3;
const F_HINT: f32 = 11.3;
const F_VALUE: f32 = 12.7;
const F_LABEL: f32 = 12.0;
const F_SECTION: f32 = 11.0;
const F_BIG: f32 = 34.0;
const F_STAT: f32 = 14.6;

enum UiAction {
    Mode(usize),
    Tab(usize),
    Bios(String, String),
    Capture(CaptureResult),
}

pub struct PanelUi {
    last_focused: Option<bool>,
    epoch: u64,
    focused_this_show: bool,
    dark: Option<bool>,
    frames: u32,
}

impl PanelUi {
    pub fn new(ctx: &Context) -> PanelUi {
        setup_fonts(ctx);
        PanelUi { last_focused: None, epoch: 0, focused_this_show: false, dark: None, frames: 0 }
    }
}

fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

fn regular(size: f32) -> FontId {
    FontId::proportional(size)
}

fn setup_fonts(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into());
    let dir = std::path::Path::new(&windir).join("Fonts");
    let mut bold_list: Vec<String> = Vec::new();
    if let Ok(b) = std::fs::read(dir.join("segoeui.ttf")) {
        fonts.font_data.insert("segoe".into(), Arc::new(FontData::from_owned(b)));
        if let Some(f) = fonts.families.get_mut(&FontFamily::Proportional) {
            f.insert(0, "segoe".into());
        }
    }
    if let Ok(b) = std::fs::read(dir.join("segoeuib.ttf")) {
        fonts.font_data.insert("segoe-bold".into(), Arc::new(FontData::from_owned(b)));
        bold_list.push("segoe-bold".into());
    }
    if let Some(f) = fonts.families.get(&FontFamily::Proportional) {
        bold_list.extend(f.iter().cloned());
    }
    fonts.families.insert(FontFamily::Name("bold".into()), bold_list);
    ctx.set_fonts(fonts);
}

fn apply_visuals(ctx: &Context, p: &Palette) {
    let mut v = if p.dark { Visuals::dark() } else { Visuals::light() };
    v.panel_fill = p.bg;
    v.window_fill = p.menu;
    v.window_stroke = Stroke::new(1.0_f32, p.border);
    v.extreme_bg_color = p.card;
    v.faint_bg_color = p.card;
    v.override_text_color = Some(p.text);
    v.selection.bg_fill = blend(p.card, p.accent(), if p.dark { 0.35 } else { 0.2 });
    v.selection.stroke = Stroke::new(1.0_f32, p.text);
    for w in [&mut v.widgets.inactive, &mut v.widgets.noninteractive] {
        w.bg_fill = p.card;
        w.weak_bg_fill = p.card;
        w.bg_stroke = Stroke::new(1.0_f32, p.border);
        w.fg_stroke = Stroke::new(1.0_f32, p.text);
    }
    for w in [&mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.bg_fill = p.card_hover;
        w.weak_bg_fill = p.card_hover;
        w.bg_stroke = Stroke::new(1.0_f32, p.border);
        w.fg_stroke = Stroke::new(1.0_f32, p.text);
    }
    ctx.set_visuals(v);
}

impl eframe::App for PanelUi {
    fn clear_color(&self, _v: &Visuals) -> [f32; 4] {
        let c = palette(self.dark.unwrap_or(true)).bg;
        [c.r() as f32 / 255.0, c.g() as f32 / 255.0, c.b() as f32 / 255.0, 1.0]
    }

    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        let a = app();
        self.frames = self.frames.saturating_add(1);
        if self.frames <= 3 {
            ctx.request_repaint();
        }
        if self.frames <= 5 && !app::is_visible() {
            app::ensure_hidden();
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            app::hide_panel();
        }
        let capturing = a.capturing.load(Ordering::SeqCst);
        let focused = ctx.input(|i| i.viewport().focused);
        let epoch = app::show_epoch();
        if epoch != self.epoch {
            self.epoch = epoch;
            self.focused_this_show = false;
            self.last_focused = None;
        }
        if focused == Some(true) {
            self.focused_this_show = true;
        }
        if self.focused_this_show
            && self.last_focused == Some(true)
            && focused == Some(false)
            && app::is_visible()
            && !capturing
            && !app::shown_recently(400)
        {
            app::hide_panel();
        }
        self.last_focused = focused;
        if !capturing && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            app::hide_panel();
        }

        let mut actions = Vec::new();
        {
            let st = lock(&a.st);
            let pal = palette(st.dark);
            if self.dark != Some(st.dark) {
                apply_visuals(ctx, &pal);
                self.dark = Some(st.dark);
            }
            let frame = Frame::new().fill(pal.bg).inner_margin(Margin { left: 16, right: 16, top: 14, bottom: 6 });
            egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
                draw(ui, &pal, &st, &a.modes, &mut actions);
            });
            if let Some(until) = st.loading_until {
                let now = Instant::now();
                if now < until {
                    ctx.request_repaint_after(until - now);
                }
            }
        }

        for act in actions {
            match act {
                UiAction::Mode(i) => {
                    app::send_mode(app::ModeJob::Apply { mode: i, remember: true, notify: false, done: None })
                }
                UiAction::Tab(t) => app::select_tab(t),
                UiAction::Bios(n, v) => app::request_bios_change(&n, &v),
                UiAction::Capture(r) => app::finish_capture(r),
            }
        }
    }
}

fn is_loading(st: &UiState) -> bool {
    st.loading > 0 || st.loading_until.map(|u| Instant::now() < u).unwrap_or(false)
}

fn draw(ui: &mut Ui, p: &Palette, st: &UiState, modes: &[ModeDef], actions: &mut Vec<UiAction>) {
    let w = ui.available_width();
    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);

    let (hr, _) = ui.allocate_exact_size(vec2(w, 28.0), Sense::hover());
    let painter = ui.painter().clone();
    text(&painter, Rect::from_min_max(hr.min, pos2(hr.max.x - 30.0, hr.max.y)), &st.title, bold(F_TITLE), p.text, Align::Min);
    if is_loading(st) {
        spinner(ui, pos2(hr.max.x - 12.0, hr.center().y), 9.0, p.accent());
    }
    let (sr, _) = ui.allocate_exact_size(vec2(w, 18.0), Sense::hover());
    let status = if st.busy { "Applying..." } else { st.status.as_str() };
    let elided = text(&painter, sr, status, regular(F_STATUS), p.sub_text, Align::Min);
    if elided {
        ui.interact(sr, ui.id().with("status"), Sense::hover()).on_hover_text(status);
    }
    ui.add_space(8.0);

    if st.capture.is_some() {
        capture_view(ui, p, st, actions);
        return;
    }

    if let Some(t) = segmented_tabs(ui, p, &["Performance", "Battery", "Options", "Device"], st.tab) {
        actions.push(UiAction::Tab(t));
    }
    ui.add_space(10.0);

    egui::ScrollArea::vertical()
        .id_salt(("page", st.tab))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 6.0);
            if let Some(err) = &st.page_error[st.tab] {
                card_row(ui, p, "Could not load data", err, RowKind::Static, false, "", false, false);
            }
            match st.tab {
                PERF_PAGE => perf_page(ui, p, st, modes, actions),
                BATTERY_PAGE => battery_page(ui, p, st, actions),
                OPTIONS_PAGE => options_page(ui, p, st, actions),
                DEVICE_PAGE => device_page(ui, p, st),
                _ => {}
            }
            ui.add_space(10.0);
        });
}

fn page_spinner(ui: &mut Ui, p: &Palette, st: &UiState) {
    if is_loading(st) {
        ui.add_space(50.0);
        let w = ui.available_width();
        let (r, _) = ui.allocate_exact_size(vec2(w, 40.0), Sense::hover());
        spinner(ui, r.center(), 16.0, p.accent());
    }
}


fn perf_page(ui: &mut Ui, p: &Palette, st: &UiState, modes: &[ModeDef], actions: &mut Vec<UiAction>) {
    section_label(ui, p, "Performance mode");
    for (i, m) in modes.iter().enumerate() {
        let available = st.supported.is_empty() || st.supported.contains(&m.number);
        if mode_button(ui, p, m, m.matches(st.current), available, st.busy) {
            actions.push(UiAction::Mode(i));
        }
    }
    if has_rows(st, &["Fan Always On"]) {
        section_label(ui, p, "Cooling");
        bios_row(ui, p, st, "Fan Always On", actions);
    }
}

fn battery_page(ui: &mut Ui, p: &Palette, st: &UiState, actions: &mut Vec<UiAction>) {
    if st.battery.is_none() && st.bios.is_none() {
        page_spinner(ui, p, st);
        return;
    }
    battery_card(ui, p, st.battery.as_ref());
    let care = ["Battery Health Manager", "Adaptive Battery Extender"];
    if has_rows(st, &care) {
        section_label(ui, p, "Battery care");
        for n in care {
            bios_row(ui, p, st, n, actions);
        }
    }
    if let Some(b) = &st.battery {
        let lines = battery_lines(b);
        if !lines.is_empty() {
            section_label(ui, p, "Details");
            info_card(ui, p, "battery-details", &lines);
        }
    }
}

fn options_page(ui: &mut Ui, p: &Palette, st: &UiState, actions: &mut Vec<UiAction>) {
    if st.bios.is_none() {
        page_spinner(ui, p, st);
        return;
    }
    let lid = ["Power on when Lid is opened", "Keyboard Backlight Timeout"];
    if has_rows(st, &lid) {
        section_label(ui, p, "Lid and keyboard");
        for n in lid {
            bios_row(ui, p, st, n, actions);
        }
    }
    let startup = ["USB Boot", "Network Boot", "Network Boot Protocol", "POST Hotkey Delay (sec)"];
    if has_rows(st, &startup) {
        section_label(ui, p, "Startup");
        for n in startup {
            bios_row(ui, p, st, n, actions);
        }
    }
    let info: Vec<(String, String)> = bios_settings::INFO
        .iter()
        .filter_map(|(name, title)| {
            st.bios.as_ref()?.get(&name.to_lowercase()).map(|v| (title.to_string(), v.value.clone()))
        })
        .collect();
    if !info.is_empty() {
        section_label(ui, p, "Read-only BIOS status");
        info_card(ui, p, "bios-status", &info);
    }
}

fn device_page(ui: &mut Ui, p: &Palette, st: &UiState) {
    let Some(lines) = &st.device else {
        page_spinner(ui, p, st);
        return;
    };
    let mut groups: Vec<(&str, Vec<(String, String)>)> = Vec::new();
    for l in lines {
        match groups.iter_mut().find(|(g, _)| *g == l.group) {
            Some((_, v)) => v.push((l.label.clone(), l.value.clone())),
            None => groups.push((&l.group, vec![(l.label.clone(), l.value.clone())])),
        }
    }
    for (g, v) in groups {
        section_label(ui, p, g);
        info_card(ui, p, g, &v);
    }
}

fn battery_lines(b: &BatteryInfo) -> Vec<(String, String)> {
    let mut l = Vec::new();
    if let Some(pct) = b.percent {
        l.push(("Charge".into(), format!("{pct}%")));
    }
    let state = if b.charging == Some(true) {
        "Charging"
    } else if b.on_ac == Some(true) {
        "Plugged in, not charging"
    } else {
        "Discharging"
    };
    l.push(("State".into(), state.into()));
    if let Some(r) = b.remaining_mwh {
        l.push(("Energy now".into(), format!("{:.1} Wh", r / 1000.0)));
    }
    if let Some(f) = b.full_mwh {
        l.push(("Full charge capacity".into(), format!("{:.1} Wh", f / 1000.0)));
    }
    if let Some(d) = b.design_mwh {
        l.push(("Design capacity".into(), format!("{:.1} Wh", d / 1000.0)));
    }
    if let Some(h) = b.health_percent() {
        l.push(("Health".into(), format!("{}%", trim_num(h, 1))));
    }
    if let Some(c) = b.cycles {
        l.push(("Charge cycles".into(), c.to_string()));
    }
    if let Some(r) = b.rate_mw.filter(|&r| r > 50.0) {
        let label = if b.charging == Some(true) { "Charge rate" } else { "Discharge rate" };
        l.push((label.into(), format!("{:.1} W", r / 1000.0)));
    }
    l
}

fn has_rows(st: &UiState, names: &[&str]) -> bool {
    match &st.bios {
        Some(m) => names.iter().any(|n| m.contains_key(&n.to_lowercase())),
        None => false,
    }
}

fn bios_row(ui: &mut Ui, p: &Palette, st: &UiState, name: &str, actions: &mut Vec<UiAction>) {
    let Some(opt) = bios_settings::option(name) else { return };
    let Some(v) = st.bios.as_ref().and_then(|m| m.get(&name.to_lowercase())) else { return };
    let busy = st.bios_pending.contains(&name.to_lowercase());
    let interactive = !v.read_only;
    if opt.is_toggle() {
        let on = v.value.eq_ignore_ascii_case(opt.on_value.unwrap_or(""));
        let r = card_row(ui, p, opt.title, opt.hint, RowKind::Toggle, on, "", interactive, busy);
        if r.clicked() && interactive && !busy {
            let next = if on { opt.off_value } else { opt.on_value };
            actions.push(UiAction::Bios(opt.name.into(), next.unwrap_or("").into()));
        }
    } else {
        let r = card_row(ui, p, opt.title, opt.hint, RowKind::Dropdown, false, &v.value, interactive && !v.possible.is_empty(), busy);
        if interactive && !busy && !v.possible.is_empty() {
            egui::Popup::menu(&r)
                .id(ui.id().with(("dropdown", opt.name)))
                .close_behavior(PopupCloseBehavior::CloseOnClick)
                .width(200.0)
                .show(|ui| {
                    ui.spacing_mut().item_spacing = vec2(0.0, 2.0);
                    for choice in &v.possible {
                        let selected = choice.eq_ignore_ascii_case(&v.value);
                        let label = egui::RichText::new(choice).font(regular(F_VALUE));
                        if ui.selectable_label(selected, label).clicked() && !selected {
                            actions.push(UiAction::Bios(opt.name.into(), choice.clone()));
                        }
                    }
                });
        }
    }
}


fn capture_view(ui: &mut Ui, p: &Palette, st: &UiState, actions: &mut Vec<UiAction>) {
    let Some(c) = &st.capture else { return };
    let w = ui.available_width();
    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
    section_label(ui, p, "Assign trigger");
    ui.add_space(4.0);
    let (r, _) = ui.allocate_exact_size(vec2(w, 40.0), Sense::hover());
    let painter = ui.painter().clone();
    let galley = painter.layout(
        format!("Press the key or key combination that should trigger \u{201c}{}\u{201d}.", c.label),
        regular(F_NAME),
        p.text,
        w,
    );
    painter.galley(r.min, galley, p.text);
    let (r, _) = ui.allocate_exact_size(vec2(w, 22.0), Sense::hover());
    text(&painter, r, "Special HP keys are detected too. Esc cancels.", regular(F_HINT), p.sub_text, Align::Min);
    ui.add_space(10.0);

    let (r, _) = ui.allocate_exact_size(vec2(w, 56.0), Sense::hover());
    painter.rect(r, 6.0, p.card, Stroke::new(1.0_f32, p.border), StrokeKind::Inside);
    let (shown, color) = match (&c.captured, &c.preview) {
        (Some(s), _) => (crate::trigger::describe(s), p.text),
        (None, Some(pre)) => (pre.clone(), p.sub_text),
        (None, None) => ("Waiting for input...".to_string(), p.muted),
    };
    text(&painter, r.shrink2(vec2(12.0, 0.0)), &shown, bold(20.0), color, Align::Center);
    ui.add_space(8.0);
    let (r, _) = ui.allocate_exact_size(vec2(w, 20.0), Sense::hover());
    text(&painter, r, &format!("Currently: {}", c.current), regular(F_HINT), p.sub_text, Align::Min);
    ui.add_space(14.0);

    let bw = (w - 20.0) / 3.0;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = vec2(10.0, 0.0);
        if flat_button(ui, p, "Save", bw, c.captured.is_some(), true) {
            if let Some(s) = &c.captured {
                actions.push(UiAction::Capture(CaptureResult::Save(s.clone())));
            }
        }
        if flat_button(ui, p, "Remove", bw, true, false) {
            actions.push(UiAction::Capture(CaptureResult::Remove));
        }
        if flat_button(ui, p, "Cancel", bw, true, false) {
            actions.push(UiAction::Capture(CaptureResult::Cancel));
        }
    });
}


fn text(p: &Painter, rect: Rect, s: &str, font: FontId, color: Color32, align: Align) -> bool {
    let mut job = LayoutJob::single_section(s.to_owned(), TextFormat::simple(font, color));
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width().max(1.0));
    let g = p.layout_job(job);
    let size = g.size();
    let x = match align {
        Align::Min => rect.left(),
        Align::Center => rect.center().x - size.x / 2.0,
        Align::Max => rect.right() - size.x,
    };
    let elided = g.elided;
    p.galley(pos2(x, rect.center().y - size.y / 2.0), g, color);
    elided
}

fn spinner(ui: &Ui, center: egui::Pos2, radius: f32, color: Color32) {
    let t = ui.input(|i| i.time) as f32;
    let start = t * 5.0;
    let sweep = std::f32::consts::PI * (0.9 + 0.6 * (t * 1.7).sin().abs());
    let n = 28;
    let points: Vec<egui::Pos2> = (0..=n)
        .map(|i| {
            let a = start + sweep * i as f32 / n as f32;
            pos2(center.x + radius * a.cos(), center.y + radius * a.sin())
        })
        .collect();
    ui.painter().add(Shape::line(points, Stroke::new(2.0_f32, color)));
    ui.ctx().request_repaint();
}

fn text_width(ui: &Ui, s: &str, font: FontId) -> f32 {
    ui.fonts(|f| f.layout_no_wrap(s.to_owned(), font, Color32::WHITE).size().x)
}

fn section_label(ui: &mut Ui, p: &Palette, s: &str) {
    let w = ui.available_width();
    ui.add_space(2.0);
    let (r, _) = ui.allocate_exact_size(vec2(w, 20.0), Sense::hover());
    text(ui.painter(), r.translate(vec2(4.0, 0.0)), &s.to_uppercase(), bold(F_SECTION), p.muted, Align::Min);
}

fn segmented_tabs(ui: &mut Ui, p: &Palette, labels: &[&str], selected: usize) -> Option<usize> {
    let w = ui.available_width();
    let (track, _) = ui.allocate_exact_size(vec2(w, 36.0), Sense::hover());
    let painter = ui.painter().clone();
    painter.rect(track, 8.0, p.card, Stroke::new(1.0_f32, p.border), StrokeKind::Inside);
    let seg_w = (w - 6.0) / labels.len() as f32;
    let mut clicked = None;
    for (i, label) in labels.iter().enumerate() {
        let r = Rect::from_min_size(pos2(track.left() + 3.0 + i as f32 * seg_w, track.top() + 3.0), vec2(seg_w, 30.0));
        let resp = ui.interact(r, ui.id().with(("tab", i)), Sense::click());
        let sel = i == selected;
        if sel {
            painter.rect_filled(r, 6.0, blend(p.card, p.accent(), if p.dark { 0.22 } else { 0.12 }));
        } else if resp.hovered() {
            painter.rect_filled(r, 6.0, p.card_hover);
        }
        let color = if sel { p.accent() } else { p.sub_text };
        text(&painter, r, label, regular(F_TAB), color, Align::Center);
        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() && !sel {
            clicked = Some(i);
        }
    }
    clicked
}

fn mode_button(ui: &mut Ui, p: &Palette, m: &ModeDef, selected: bool, available: bool, busy: bool) -> bool {
    let w = ui.available_width();
    let (rect, mut resp) = ui.allocate_exact_size(vec2(w, 52.0), Sense::click());
    if available && !busy {
        resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    }
    let painter = ui.painter();
    let accent = Color32::from_rgb(m.accent[0], m.accent[1], m.accent[2]);
    let hover = resp.hovered() && available;
    let fill = if selected {
        blend(p.card, accent, if p.dark { 0.20 } else { 0.12 })
    } else if hover {
        p.card_hover
    } else {
        p.card
    };
    let border = if selected { fade(accent, 150.0 / 255.0) } else { p.border };
    painter.rect(rect, 6.0, fill, Stroke::new(1.0_f32, border), StrokeKind::Inside);

    let alpha = if available { 1.0 } else { 0.4 };
    if selected {
        let pill = Rect::from_center_size(pos2(rect.left() + 5.5, rect.center().y), vec2(3.0, 18.0));
        painter.rect_filled(pill, 1.5, accent);
    }
    painter.circle_filled(pos2(rect.left() + 23.0, rect.center().y), 5.0, fade(accent, alpha));

    let tx = rect.left() + 40.0;
    let right = rect.right() - if selected { 40.0 } else { 14.0 };
    let name_r = Rect::from_min_max(pos2(tx, rect.center().y - 16.0), pos2(right, rect.center().y + 1.0));
    let hint_r = Rect::from_min_max(pos2(tx, rect.center().y + 1.0), pos2(right, rect.center().y + 17.0));
    text(painter, name_r, &m.name, bold(F_NAME), fade(p.text, alpha), Align::Min);
    let hint = if available { m.hint.as_str() } else { "Not supported on this device" };
    text(painter, hint_r, hint, regular(F_HINT), fade(p.sub_text, alpha), Align::Min);

    if selected {
        let cx = rect.right() - 22.0;
        let cy = rect.center().y;
        painter.add(Shape::line(
            vec![pos2(cx - 5.0, cy), pos2(cx - 1.5, cy + 3.5), pos2(cx + 5.0, cy - 3.5)],
            Stroke::new(2.0_f32, accent),
        ));
    }
    resp.clicked() && available && !busy
}

#[derive(PartialEq, Clone, Copy)]
enum RowKind {
    Static,
    Toggle,
    Dropdown,
}

#[allow(clippy::too_many_arguments)]
fn card_row(
    ui: &mut Ui,
    p: &Palette,
    title: &str,
    hint: &str,
    kind: RowKind,
    checked: bool,
    value: &str,
    interactive: bool,
    busy: bool,
) -> Response {
    let w = ui.available_width();
    let clickable = interactive && !busy && kind != RowKind::Static;
    let (rect, mut resp) = ui.allocate_exact_size(vec2(w, 56.0), if clickable { Sense::click() } else { Sense::hover() });
    if clickable {
        resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    }
    let painter = ui.painter().clone();
    let fill = if clickable && resp.hovered() { p.card_hover } else { p.card };
    painter.rect(rect, 6.0, fill, Stroke::new(1.0_f32, p.border), StrokeKind::Inside);
    let alpha = if interactive && !busy { 1.0 } else { 0.45 };
    let mut right = rect.right() - 14.0;

    match kind {
        RowKind::Toggle => {
            let tr = Rect::from_min_size(pos2(right - 40.0, rect.center().y - 10.0), vec2(40.0, 20.0));
            right = tr.left() - 10.0;
            let off = if p.dark { Color32::from_rgb(160, 160, 160) } else { Color32::from_rgb(110, 110, 110) };
            if checked {
                painter.rect_filled(tr, 10.0, fade(p.accent(), alpha));
                painter.circle_filled(pos2(tr.right() - 10.0, tr.center().y), 6.0, fade(p.on_accent(), alpha));
            } else {
                painter.rect_stroke(tr, 10.0, Stroke::new(1.2_f32, fade(off, alpha)), StrokeKind::Inside);
                painter.circle_filled(pos2(tr.left() + 10.0, tr.center().y), 5.0, fade(off, alpha));
            }
            if busy {
                spinner(ui, pos2(right - 8.0, rect.center().y), 6.5, p.accent());
                right -= 24.0;
            }
        }
        RowKind::Dropdown => {
            let chev = 16.0;
            let max_w = w * 0.45;
            let tw = (text_width(ui, value, regular(F_VALUE)) + 4.0).min(max_w);
            let vr = Rect::from_min_max(pos2(right - chev - tw, rect.top()), pos2(right - chev, rect.bottom()));
            let elided = text(&painter, vr, value, regular(F_VALUE), fade(p.accent(), alpha), Align::Max);
            let cx = right - 6.0;
            let cy = rect.center().y;
            painter.add(Shape::line(
                vec![pos2(cx - 3.5, cy - 1.5), pos2(cx, cy + 2.0), pos2(cx + 3.5, cy - 1.5)],
                Stroke::new(1.6_f32, fade(p.sub_text, alpha)),
            ));
            if elided {
                resp = resp.on_hover_text(value);
            }
            right = vr.left() - 10.0;
            if busy {
                spinner(ui, pos2(right - 8.0, rect.center().y), 6.5, p.accent());
                right -= 24.0;
            }
        }
        RowKind::Static => {}
    }

    let left = rect.left() + 16.0;
    let has_hint = !hint.is_empty();
    if has_hint {
        let tr = Rect::from_min_max(pos2(left, rect.center().y - 17.0), pos2(right, rect.center().y + 1.0));
        let hr = Rect::from_min_max(pos2(left, rect.center().y + 1.0), pos2(right, rect.center().y + 17.0));
        text(&painter, tr, title, regular(F_NAME), fade(p.text, alpha), Align::Min);
        if text(&painter, hr, hint, regular(F_HINT), fade(p.sub_text, alpha), Align::Min) {
            resp = resp.on_hover_text(hint);
        }
    } else {
        let tr = Rect::from_min_max(pos2(left, rect.top()), pos2(right, rect.bottom()));
        text(&painter, tr, title, regular(F_NAME), fade(p.text, alpha), Align::Min);
    }
    resp
}

fn info_card(ui: &mut Ui, p: &Palette, id: &str, lines: &[(String, String)]) {
    const RH: f32 = 34.0;
    let w = ui.available_width();
    let n = lines.len().max(1);
    let (rect, _) = ui.allocate_exact_size(vec2(w, RH * n as f32), Sense::hover());
    let painter = ui.painter().clone();
    painter.rect(rect, 6.0, p.card, Stroke::new(1.0_f32, p.border), StrokeKind::Inside);

    let base_id = ui.id().with(("info", id));
    let copied: Option<(usize, Instant)> = ui.ctx().data(|d| d.get_temp(base_id));
    let label_w = (w * 0.42).min(170.0);

    for (i, (label, value)) in lines.iter().enumerate() {
        let row = Rect::from_min_size(pos2(rect.left(), rect.top() + i as f32 * RH), vec2(w, RH));
        let resp = ui.interact(row, base_id.with(i), Sense::click());
        if resp.hovered() {
            painter.rect_filled(row.shrink(1.0), 6.0, fade(p.card_hover, 0.9));
        }
        if i > 0 {
            painter.line_segment(
                [pos2(rect.left() + 14.0, row.top()), pos2(rect.right() - 14.0, row.top())],
                Stroke::new(1.0_f32, fade(p.border, 120.0 / 255.0)),
            );
        }
        let lr = Rect::from_min_size(pos2(rect.left() + 16.0, row.top()), vec2(label_w, RH));
        text(&painter, lr, label, regular(F_LABEL), p.sub_text, Align::Min);
        let vr = Rect::from_min_max(pos2(lr.right() + 6.0, row.top()), pos2(rect.right() - 16.0, row.bottom()));
        let is_copied = copied.map(|(ci, t)| ci == i && t.elapsed() < Duration::from_millis(1200)).unwrap_or(false);
        let shown = if is_copied { "Copied" } else { value.as_str() };
        let elided = text(&painter, vr, shown, regular(F_VALUE), if is_copied { p.accent() } else { p.text }, Align::Max);
        let resp = if elided { resp.on_hover_text(value) } else { resp };
        if resp.clicked() {
            ui.ctx().copy_text(value.clone());
            ui.ctx().data_mut(|d| d.insert_temp(base_id, (i, Instant::now())));
            ui.ctx().request_repaint_after(Duration::from_millis(1250));
        }
    }
}

fn battery_card(ui: &mut Ui, p: &Palette, info: Option<&BatteryInfo>) {
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(w, 128.0), Sense::hover());
    let painter = ui.painter().clone();
    painter.rect(rect, 6.0, p.card, Stroke::new(1.0_f32, p.border), StrokeKind::Inside);
    let x0 = rect.left();
    let y0 = rect.top();

    let Some(b) = info.filter(|b| b.percent.is_some()) else {
        text(&painter, rect.shrink2(vec2(16.0, 0.0)), "No battery information", regular(F_VALUE), p.sub_text, Align::Min);
        return;
    };
    let pct = b.percent.unwrap_or(0);
    let charging = b.charging == Some(true);
    let level = if charging || pct > 30 {
        Color32::from_rgb(107, 203, 119)
    } else if pct <= 15 {
        Color32::from_rgb(232, 80, 70)
    } else {
        Color32::from_rgb(240, 180, 60)
    };

    text(&painter, Rect::from_min_size(pos2(x0 + 16.0, y0 + 10.0), vec2(140.0, 44.0)), &format!("{pct}%"), bold(F_BIG), p.text, Align::Min);

    let state = if charging {
        "Charging"
    } else if b.on_ac == Some(true) {
        "Plugged in"
    } else {
        "On battery"
    };
    let mut detail = String::new();
    if let Some(r) = b.rate_mw.filter(|&r| r > 50.0) {
        detail = format!("{:.1} W {}", r / 1000.0, if charging { "in" } else { "out" });
    }
    if let Some(m) = b.run_time_minutes.filter(|&m| !charging && b.on_ac != Some(true) && m > 0 && m < 100000) {
        if !detail.is_empty() {
            detail.push_str("  |  ");
        }
        detail.push_str(&format!("{} h {:02} min left", m / 60, m % 60));
    }
    text(&painter, Rect::from_min_max(pos2(rect.right() - 216.0, y0 + 14.0), pos2(rect.right() - 16.0, y0 + 32.0)), state, regular(F_VALUE), level, Align::Max);
    if !detail.is_empty() {
        text(&painter, Rect::from_min_max(pos2(rect.right() - 256.0, y0 + 32.0), pos2(rect.right() - 16.0, y0 + 50.0)), &detail, regular(F_HINT), p.sub_text, Align::Max);
    }

    let bar = Rect::from_min_size(pos2(x0 + 16.0, y0 + 62.0), vec2(w - 32.0, 8.0));
    let track = if p.dark { Color32::from_rgb(64, 64, 64) } else { Color32::from_rgb(225, 225, 225) };
    painter.rect_filled(bar, 4.0, track);
    let fill_w = (bar.width() * pct.clamp(0, 100) as f32 / 100.0).max(bar.height());
    painter.rect_filled(Rect::from_min_size(bar.min, vec2(fill_w, bar.height())), 4.0, level);

    let mut stats: Vec<(String, &str)> = Vec::new();
    if let Some(h) = b.health_percent() {
        stats.push((format!("{h:.0}%"), "Health"));
    }
    if let Some(f) = b.full_mwh {
        stats.push((format!("{:.1} Wh", f / 1000.0), "Full capacity"));
    }
    if let Some(d) = b.design_mwh {
        stats.push((format!("{:.1} Wh", d / 1000.0), "Design"));
    }
    if let Some(c) = b.cycles {
        stats.push((c.to_string(), "Cycles"));
    }
    if !stats.is_empty() {
        let col_w = (w - 32.0) / stats.len() as f32;
        for (i, (value, label)) in stats.iter().enumerate() {
            let x = x0 + 16.0 + i as f32 * col_w;
            text(&painter, Rect::from_min_size(pos2(x, y0 + 82.0), vec2(col_w, 22.0)), value, bold(F_STAT), p.text, Align::Min);
            text(&painter, Rect::from_min_size(pos2(x, y0 + 102.0), vec2(col_w, 16.0)), label, regular(F_HINT), p.sub_text, Align::Min);
        }
    }
}

fn flat_button(ui: &mut Ui, p: &Palette, label: &str, width: f32, enabled: bool, primary: bool) -> bool {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(width, 34.0), if enabled { Sense::click() } else { Sense::hover() });
    if enabled {
        resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    }
    let painter = ui.painter();
    let (fill, fg) = if primary && enabled {
        let base = p.accent();
        (if resp.hovered() { blend(base, Color32::WHITE, 0.1) } else { base }, p.on_accent())
    } else {
        (if enabled && resp.hovered() { p.card_hover } else { p.card }, if enabled { p.text } else { p.muted })
    };
    painter.rect(rect, 6.0, fill, Stroke::new(1.0_f32, p.border), StrokeKind::Inside);
    text(painter, rect, label, regular(F_VALUE), fg, Align::Center);
    enabled && resp.clicked()
}

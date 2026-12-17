//! Drawing in the Oxipane/Oxitrunk look (wallbash colours, Noto Sans,
//! JetBrains Mono, Nerd Font icons, the same toolbar, tabs, palette, modals
//! and toasts): the new-comparison form, side-by-side files and folders.

use crate::app::{App, Edit, FileCmp, Intent, TabKind};
use crate::diff::{self, Kind};
use crate::dirs::{self, Meta, State};
use crate::theme::Palette;
use eframe::egui::{
    self, text::LayoutJob, vec2, Align, Align2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Id, Key, Layout, Margin, Modifiers, Pos2, Rect, RichText, Sense, Stroke, TextFormat, Ui, UiBuilder,
};
use std::sync::atomic::Ordering;
use std::sync::Arc;

const ROW_H: f32 = 22.0;
const GUT: f32 = 40.0;
const MAP: f32 = 14.0;

/// The same fonts as the other Oxi apps.
pub fn install_fonts(ctx: &egui::Context) {
    let home = crate::home();
    let mut f = FontDefinitions::default();
    let noto = |n: &str| std::path::PathBuf::from(format!("/usr/share/fonts/noto/{n}"));
    let jb = |n: &str| home.join(".local/share/fonts/JetBrainsMono").join(n);
    let mut load = |name: &str, paths: &[std::path::PathBuf]| -> Option<String> {
        let bytes = paths.iter().find_map(|p| std::fs::read(p).ok())?;
        f.font_data.insert(name.into(), Arc::new(FontData::from_owned(bytes)));
        Some(name.to_string())
    };
    let sans = load("sans", &[noto("NotoSans-Regular.ttf")]);
    let sans_medium = load("sans-medium", &[noto("NotoSans-Medium.ttf"), noto("NotoSans-Bold.ttf")]);
    let icons = load("icons", &[jb("JetBrainsMonoNerdFontPropo-Regular.ttf")]);
    let mono_font = load("mono", &[jb("JetBrainsMonoNerdFontMono-Regular.ttf")]);
    let defaults = f.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let chain = |first: Option<String>| first.into_iter().chain(icons.clone()).chain(defaults.iter().cloned()).collect::<Vec<_>>();
    f.families.insert(FontFamily::Proportional, chain(sans.clone()));
    f.families.insert(FontFamily::Name("medium".into()), chain(sans_medium.or(sans)));
    let mono_defaults = f.families.get(&FontFamily::Monospace).cloned().unwrap_or_default();
    f.families.insert(FontFamily::Monospace, mono_font.into_iter().chain(icons.clone()).chain(mono_defaults).collect());
    // The desktop's own fonts go first; these stay as the fallback.
    crate::sysfont::install(ctx, f);
}

fn prop(size: f32) -> FontId {
    FontId::proportional(size)
}
fn mono(size: f32) -> FontId {
    FontId::monospace(size)
}
fn medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("medium".into()))
}

fn primary(text: &str, pal: &Palette) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).color(pal.on_accent)).fill(pal.mauve)
}

pub fn home_short(p: &str) -> String {
    let home = crate::home().to_string_lossy().into_owned();
    match p.strip_prefix(&home) {
        Some(r) if r.is_empty() || r.starts_with('/') => format!("~{r}"),
        _ => p.to_string(),
    }
}

fn tail(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        return s.to_string();
    }
    let rev: Vec<char> = s.chars().rev().take(n.saturating_sub(1)).collect();
    format!("…{}", rev.into_iter().rev().collect::<String>())
}

fn side_names(n: usize) -> &'static [&'static str] {
    if n == 3 { &["Left", "Middle", "Right"] } else { &["Left", "Right"] }
}

fn date(t: Option<std::time::SystemTime>) -> String {
    t.map(|t| chrono::DateTime::<chrono::Local>::from(t).format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default()
}

pub fn draw(app: &mut App, ui: &mut Ui) -> Vec<Intent> {
    let mut out = Vec::new();
    let pal = app.pal;
    let ctx = ui.ctx().clone();
    keyboard(app, &ctx, &mut out);
    dropped(app, &ctx, &mut out);
    let theme_name = if pal == Palette::mocha() { "Catppuccin" } else { "Wallbash" };

    egui::Panel::top("toolbar")
        .exact_size(58.0)
        .frame(egui::Frame::NONE.fill(pal.crust).inner_margin(Margin::symmetric(14, 4)))
        .show_separator_line(false)
        .show(ui, |ui| toolbar(app, ui, &pal, &mut out));

    egui::Panel::top("tabs")
        .exact_size(32.0)
        .frame(egui::Frame::NONE.fill(pal.crust).inner_margin(Margin::symmetric(8, 0)))
        .show_separator_line(false)
        .show(ui, |ui| tab_bar(app, ui, &pal, &mut out));

    egui::Panel::bottom("status")
        .exact_size(24.0)
        .frame(egui::Frame::NONE.fill(pal.crust).inner_margin(Margin::symmetric(10, 0)))
        .show_separator_line(false)
        .show(ui, |ui| status_bar(app, ui, &pal, theme_name, &mut out));

    egui::CentralPanel::default().frame(egui::Frame::NONE.fill(pal.crust).inner_margin(Margin { left: 6, right: 6, top: 0, bottom: 4 })).show(ui, |ui| {
        let full = ui.available_rect_before_wrap();
        ui.painter().rect_filled(full, CornerRadius { nw: 0, ne: 6, sw: 6, se: 6 }, pal.base);
        let inner = full.shrink(6.0);
        ui.scope_builder(UiBuilder::new().max_rect(inner).layout(Layout::top_down(Align::Min)), |ui| match &app.tab().kind {
            TabKind::New(_) => new_view(app, ui, &pal, &mut out),
            TabKind::Files(_) => file_view(app, ui, &pal, &mut out),
            TabKind::Dirs(_) => dir_view(app, ui, &pal, &mut out),
        });
    });

    confirm(app, &ctx, &pal, &mut out);
    palette(app, &ctx, &pal, &mut out);
    toast(app, &ctx, &pal);
    out
}

fn keyboard(app: &mut App, ctx: &egui::Context, out: &mut Vec<Intent>) {
    let modal = app.confirm.is_some() || app.palette_open;
    let typing = ctx.text_edit_focused();
    if !modal && !typing {
        ctx.memory_mut(|m| {
            if let Some(id) = m.focused() {
                m.surrender_focus(id);
            }
        });
    }
    let hide = app.hide_same;
    ctx.input_mut(|i| {
        if i.consume_key(Modifiers::COMMAND, Key::P) {
            out.push(Intent::Palette);
        }
        if i.consume_key(Modifiers::COMMAND, Key::Q) {
            out.push(Intent::Quit);
        }
        if i.consume_key(Modifiers::COMMAND, Key::Equals) || i.consume_key(Modifiers::COMMAND, Key::Plus) {
            out.push(Intent::Zoom(0.1));
        }
        if i.consume_key(Modifiers::COMMAND, Key::Minus) {
            out.push(Intent::Zoom(-0.1));
        }
        if i.consume_key(Modifiers::COMMAND, Key::Num0) {
            out.push(Intent::Zoom(0.0));
        }
        if modal {
            return;
        }
        let keys: &[(Modifiers, Key, Intent)] = &[
            (Modifiers::COMMAND, Key::S, Intent::Save),
            (Modifiers::COMMAND, Key::N, Intent::NewTab),
            (Modifiers::COMMAND, Key::T, Intent::NewTab),
            (Modifiers::COMMAND, Key::W, Intent::CloseTab(app.active)),
            (Modifiers::COMMAND, Key::R, Intent::Reload),
            (Modifiers::NONE, Key::F5, Intent::Reload),
            (Modifiers::ALT, Key::ArrowDown, Intent::Next),
            (Modifiers::ALT, Key::ArrowUp, Intent::Prev),
            (Modifiers::NONE, Key::F8, Intent::Next),
            (Modifiers::SHIFT, Key::F8, Intent::Prev),
            (Modifiers::ALT, Key::ArrowRight, Intent::CopyCurrent(true)),
            (Modifiers::ALT, Key::ArrowLeft, Intent::CopyCurrent(false)),
        ];
        for (m, k, it) in keys {
            if i.consume_key(*m, *k) {
                out.push(it.clone());
            }
        }
        let n = app.tabs.len();
        if i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Tab) {
            out.push(Intent::SwitchTab((app.active + n - 1) % n));
        }
        if i.consume_key(Modifiers::COMMAND, Key::Tab) {
            out.push(Intent::SwitchTab((app.active + 1) % n));
        }
        if typing {
            return;
        }
        let keys: &[(Modifiers, Key, Intent)] = &[
            (Modifiers::COMMAND | Modifiers::SHIFT, Key::Z, Intent::Redo),
            (Modifiers::COMMAND, Key::Z, Intent::Undo),
            (Modifiers::COMMAND, Key::Y, Intent::Redo),
            (Modifiers::COMMAND, Key::I, Intent::ToggleWs),
            (Modifiers::COMMAND, Key::H, Intent::ToggleSame),
        ];
        for (m, k, it) in keys {
            if i.consume_key(*m, *k) {
                out.push(it.clone());
            }
        }
        let k = app.active;
        match &mut app.tabs[k].kind {
            TabKind::Dirs(d) => {
                let len = d.listing(hide).len();
                let page = 20;
                let moves = [(Key::ArrowDown, 1i64), (Key::ArrowUp, -1), (Key::PageDown, page), (Key::PageUp, -page), (Key::End, i64::MAX / 2), (Key::Home, -(i64::MAX / 2))];
                for (key, by) in moves {
                    if i.consume_key(Modifiers::NONE, key) {
                        d.cursor = (d.cursor as i64).saturating_add(by).clamp(0, len.saturating_sub(1) as i64) as usize;
                        d.reveal = true;
                    }
                }
                if i.consume_key(Modifiers::NONE, Key::Enter) {
                    out.push(Intent::DirOpen);
                }
                if i.consume_key(Modifiers::NONE, Key::Backspace) {
                    out.push(Intent::DirUp);
                }
            }
            TabKind::Files(f) => {
                if i.consume_key(Modifiers::NONE, Key::ArrowDown) {
                    f.go(1);
                }
                if i.consume_key(Modifiers::NONE, Key::ArrowUp) {
                    f.go(-1);
                }
            }
            TabKind::New(_) => {}
        }
    });
}

/// Files dropped on the window fill the form, or open straight away when there are two or three.
fn dropped(app: &mut App, ctx: &egui::Context, out: &mut Vec<Intent>) {
    let files: Vec<String> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).map(|p| p.display().to_string()).collect());
    if files.is_empty() {
        return;
    }
    let k = app.active;
    if let TabKind::New(form) = &mut app.tabs[k].kind {
        let slots = if form.three { 3 } else { 2 };
        let mut it = files.into_iter();
        for s in 0..slots {
            if form.paths[s].trim().is_empty() {
                if let Some(p) = it.next() {
                    form.paths[s] = p;
                }
            }
        }
        if form.paths[..slots].iter().all(|p| !p.trim().is_empty()) {
            out.push(Intent::Compare(form.paths[..slots].to_vec()));
        }
    } else if files.len() >= 2 {
        out.push(Intent::NewTab);
        out.push(Intent::Compare(files.into_iter().take(3).collect()));
    }
}

fn tool(ui: &mut Ui, icon: &str, label: &str, enabled: bool, pal: &Palette, tip: &str) -> bool {
    let compact = ui.data(|d| d.get_temp::<bool>(Id::unique("compact"))).unwrap_or(false);
    let (rect, resp) = ui.allocate_exact_size(vec2(if compact { 34.0 } else { 58.0 }, 46.0), if enabled { Sense::click() } else { Sense::hover() });
    let p = ui.painter();
    if enabled && resp.hovered() {
        p.rect_filled(rect, CornerRadius::same(4), pal.surface0.gamma_multiply(0.7));
    }
    let c = if enabled { pal.subtext1 } else { pal.overlay0 };
    if !compact {
        p.text(rect.center_top() + vec2(0.0, 11.0), Align2::CENTER_CENTER, label, prop(11.5), c);
    }
    p.text(rect.center_top() + vec2(0.0, if compact { 23.0 } else { 31.0 }), Align2::CENTER_CENTER, icon, prop(17.0), if enabled { pal.text } else { pal.overlay0 });
    let resp = resp.on_hover_text(if compact { format!("{label}: {tip}") } else { tip.to_string() });
    enabled && resp.clicked()
}

fn separator(ui: &mut Ui, pal: &Palette) {
    ui.add_space(4.0);
    let (sep, _) = ui.allocate_exact_size(vec2(1.0, 34.0), Sense::hover());
    ui.painter().rect_filled(sep, CornerRadius::ZERO, pal.surface1);
    ui.add_space(4.0);
}

fn toolbar(app: &mut App, ui: &mut Ui, pal: &Palette, out: &mut Vec<Intent>) {
    let full = ui.max_rect();
    let compact = full.width() < 1180.0;
    ui.data_mut(|d| d.insert_temp(Id::unique("compact"), compact));
    let tab = app.tab();
    let (files, dirs) = (matches!(tab.kind, TabKind::Files(_)), matches!(tab.kind, TabKind::Dirs(_)));
    let n = match &tab.kind {
        TabKind::Files(f) => f.n(),
        TabKind::Dirs(d) => d.n(),
        TabKind::New(_) => 2,
    };
    let (undo, redo, dirty) = match &tab.kind {
        TabKind::Files(f) => (f.can_undo(), f.can_redo(), f.dirty()),
        _ => (false, false, false),
    };
    // Left: what is open, with recent comparisons.
    if full.width() >= 820.0 {
        ui.scope_builder(UiBuilder::new().max_rect(full).layout(Layout::left_to_right(Align::Center)), |ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.label(RichText::new(if dirs { "folder comparison" } else if files { "file comparison" } else { "oximerge" }).size(11.0).color(pal.overlay1));
                let r = ui.add(egui::Button::new(RichText::new(format!("{}  \u{f078}", tail(&tab.title(), if compact { 22 } else { 32 }))).font(medium(14.5)).color(pal.text)).frame(false));
                egui::Popup::menu(&r).show(|ui| {
                    ui.set_min_width(300.0);
                    if ui.button("\u{f067}  New comparison…").clicked() {
                        out.push(Intent::NewTab);
                    }
                    if !app.recent.is_empty() {
                        ui.separator();
                        ui.label(RichText::new("RECENT").font(medium(11.0)).color(pal.subtext1));
                    }
                    for r in app.recent.iter().take(10) {
                        let label = r.iter().map(|p| tail(&home_short(p), 30)).collect::<Vec<_>>().join("  ⟷  ");
                        if ui.button(label).clicked() {
                            out.push(Intent::NewTab);
                            out.push(Intent::Compare(r.clone()));
                        }
                    }
                });
            });
        });
    }
    // Centre: the main actions.
    let w = if compact { 38.0 } else { 62.0 };
    let center = Rect::from_center_size(full.center(), vec2(10.0 * w + 30.0, full.height()));
    ui.scope_builder(UiBuilder::new().max_rect(center).layout(Layout::left_to_right(Align::Center)), |ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        if tool(ui, "\u{f067}", "New", true, pal, "New comparison (Ctrl+N)") {
            out.push(Intent::NewTab);
        }
        if tool(ui, "\u{f0c7}", "Save", files && dirty, pal, "Save the changed files (Ctrl+S)") {
            out.push(Intent::Save);
        }
        separator(ui, pal);
        if tool(ui, "\u{f062}", "Previous", files || dirs, pal, "Previous change (Alt+Up)") {
            out.push(Intent::Prev);
        }
        if tool(ui, "\u{f063}", "Next", files || dirs, pal, "Next change (Alt+Down)") {
            out.push(Intent::Next);
        }
        separator(ui, pal);
        let (r_label, r_tip, l_label, l_tip) = if n == 3 {
            ("From left", "Take the left side of this change into the middle (Alt+Right)", "From right", "Take the right side of this change into the middle (Alt+Left)")
        } else {
            ("To right", "Copy this change or item from left to right (Alt+Right)", "To left", "Copy this change or item from right to left (Alt+Left)")
        };
        if tool(ui, "\u{f061}", r_label, files || dirs, pal, r_tip) {
            out.push(Intent::CopyCurrent(true));
        }
        if tool(ui, "\u{f060}", l_label, files || dirs, pal, l_tip) {
            out.push(Intent::CopyCurrent(false));
        }
        if tool(ui, "\u{f126}", "Merge", files && n == 3, pal, "Take every change that isn't a conflict into the middle") {
            out.push(Intent::MergeAll);
        }
        separator(ui, pal);
        if tool(ui, "\u{f0e2}", "Undo", undo, pal, "Undo (Ctrl+Z)") {
            out.push(Intent::Undo);
        }
        if tool(ui, "\u{f01e}", "Redo", redo, pal, "Redo (Ctrl+Y)") {
            out.push(Intent::Redo);
        }
    });
    // Right: palette, reload, whitespace and identical-items toggles.
    ui.scope_builder(UiBuilder::new().max_rect(full).layout(Layout::right_to_left(Align::Center)), |ui| {
        if ui.add(egui::Button::new(RichText::new("\u{f0c9}").size(15.0)).frame(false)).on_hover_text("Command palette (Ctrl+P)").clicked() {
            out.push(Intent::Palette);
        }
        if ui.add(egui::Button::new(RichText::new("\u{f021}").size(15.0)).frame(false)).on_hover_text("Reload from disk / scan again (Ctrl+R)").clicked() {
            out.push(Intent::Reload);
        }
        let (icon, tip) = if app.hide_same { ("\u{f070}", "Identical items are hidden in folders (Ctrl+H)") } else { ("\u{f06e}", "Identical items are shown in folders (Ctrl+H)") };
        if ui.add(egui::Button::new(RichText::new(icon).size(15.0).color(if app.hide_same { pal.mauve } else { pal.text })).frame(false)).on_hover_text(tip).clicked() {
            out.push(Intent::ToggleSame);
        }
        let tip = if app.ignore_ws { "Whitespace is ignored when comparing lines (Ctrl+I)" } else { "Whitespace counts when comparing lines (Ctrl+I)" };
        if ui.add(egui::Button::new(RichText::new("\u{f1dd}").size(15.0).color(if app.ignore_ws { pal.mauve } else { pal.text })).frame(false)).on_hover_text(tip).clicked() {
            out.push(Intent::ToggleWs);
        }
    });
}

fn tab_bar(app: &mut App, ui: &mut Ui, pal: &Palette, out: &mut Vec<Intent>) {
    let bar = ui.max_rect();
    ui.scope_builder(UiBuilder::new().max_rect(bar).layout(Layout::left_to_right(Align::Max)), |ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let n = app.tabs.len();
        let w = ((ui.available_width() - 30.0) / n as f32).clamp(80.0, 260.0);
        for (t, tab) in app.tabs.iter().enumerate() {
            let on = t == app.active;
            let (r, resp) = ui.allocate_exact_size(vec2(w, 28.0), Sense::click());
            let pt = ui.painter_at(r);
            let round = CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 };
            if on {
                pt.rect_filled(r, round, pal.base);
                pt.rect_filled(Rect::from_min_size(r.left_top() + vec2(4.0, 0.0), vec2(r.width() - 8.0, 2.0)), CornerRadius::ZERO, pal.mauve);
            } else if resp.hovered() {
                pt.rect_filled(r, round, pal.mantle);
            }
            let icon = match tab.kind {
                TabKind::New(_) => "\u{f067}",
                TabKind::Files(_) => "\u{f15c}",
                TabKind::Dirs(_) => "\u{f07b}",
            };
            let y = r.center().y;
            pt.text(Pos2::new(r.left() + 12.0, y), Align2::LEFT_CENTER, icon, prop(12.0), if on { pal.mauve } else { pal.overlay1 });
            let clip = ui.painter_at(Rect::from_min_max(r.min, Pos2::new(r.right() - 22.0, r.bottom())));
            clip.text(Pos2::new(r.left() + 30.0, y), Align2::LEFT_CENTER, tab.title(), medium(12.5), if on { pal.text } else { pal.subtext0 });
            let x = Rect::from_center_size(Pos2::new(r.right() - 12.0, y), vec2(14.0, 14.0));
            let xr = ui.interact(x, ui.scope_id().with(("close", t)), Sense::click());
            if on || resp.hovered() || xr.hovered() {
                pt.text(x.center(), Align2::CENTER_CENTER, "\u{f00d}", prop(10.0), if xr.hovered() { pal.red } else { pal.overlay1 });
            }
            if xr.clicked() || resp.middle_clicked() {
                out.push(Intent::CloseTab(t));
            } else if resp.clicked() {
                out.push(Intent::SwitchTab(t));
            }
        }
        if ui.add(egui::Button::new(RichText::new("\u{f067}").size(12.0).color(pal.overlay1)).frame(false)).on_hover_text("New comparison (Ctrl+N)").clicked() {
            out.push(Intent::NewTab);
        }
    });
}

fn status_bar(app: &App, ui: &mut Ui, pal: &Palette, theme: &str, out: &mut Vec<Intent>) {
    ui.horizontal_centered(|ui| {
        let plural = |n: usize| if n == 1 { "" } else { "s" };
        let what = match &app.tab().kind {
            TabKind::New(_) => "Pick two files or folders to compare, or three to merge into the middle".to_string(),
            TabKind::Files(f) => {
                let ch = f.changes();
                let at = f.cur.map(|c| f.blocks[..=c.min(f.blocks.len().saturating_sub(1))].iter().filter(|b| b.kind != Kind::Same).count());
                let mut s = if ch == 0 { "Identical".to_string() } else { format!("{ch} change{}", plural(ch)) };
                if f.conflicts() > 0 {
                    s += &format!("  ·  {} conflict{}", f.conflicts(), plural(f.conflicts()));
                }
                if let Some(a) = at.filter(|_| ch > 0) {
                    s += &format!("  ·  at {a} of {ch}");
                }
                if app.ignore_ws {
                    s += "  ·  ignoring whitespace";
                }
                s += "  ·  click a line to edit it";
                s
            }
            TabKind::Dirs(d) => match d.here() {
                _ if d.loading => format!("Comparing…  {} files so far", d.progress.load(Ordering::Relaxed)),
                Some(h) => {
                    let c = h.changed_files();
                    let below = if c == 0 { "nothing differs below this folder".to_string() } else { format!("{c} file{} differ below this folder", plural(c)) };
                    format!("{} items here  ·  {below}  ·  Enter opens, Backspace goes up", h.children.len())
                }
                None => String::new(),
            },
        };
        ui.label(RichText::new(what).size(11.5).color(pal.subtext0));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(concat!("v", env!("CARGO_PKG_VERSION"))).size(11.0).color(pal.overlay1));
            let z = (ui.ctx().zoom_factor() * 100.0).round();
            if ui.add(egui::Button::new(RichText::new(format!("\u{f002} {z}%")).size(11.5).color(pal.subtext0)).frame(false)).on_hover_text("Zoom: Ctrl + / Ctrl - ; click to reset").clicked() {
                out.push(Intent::Zoom(0.0));
            }
            ui.label(RichText::new(format!("\u{f1fc} {theme}")).size(11.0).color(pal.overlay1)).on_hover_text("Colours follow your HyDE wallbash theme live");
        });
    });
}

// ---------- New comparison ----------

fn new_view(app: &mut App, ui: &mut Ui, pal: &Palette, out: &mut Vec<Intent>) {
    let full = ui.max_rect();
    let recent = app.recent.clone();
    let k = app.active;
    let TabKind::New(form) = &mut app.tabs[k].kind else { return };
    let w = 680.0f32.min(full.width() - 40.0);
    let card = Rect::from_min_size(Pos2::new(full.center().x - w / 2.0, full.top() + 40.0), vec2(w, full.height() - 60.0));
    ui.scope_builder(UiBuilder::new().max_rect(card).layout(Layout::top_down(Align::Min)), |ui| {
        ui.label(RichText::new("\u{f126}  New comparison").font(medium(22.0)).color(pal.text));
        ui.add_space(2.0);
        ui.label(RichText::new("Two files or folders side by side, or three to merge into the middle one. Folders open as a list you can step into and back out of.").size(13.0).color(pal.subtext0));
        ui.add_space(14.0);
        let mut three = form.three;
        if ui.checkbox(&mut three, "Three-way merge (left, merged middle, right)").changed() {
            if three {
                form.paths[2] = std::mem::take(&mut form.paths[1]);
            } else {
                form.paths[1] = std::mem::take(&mut form.paths[2]);
            }
            form.three = three;
        }
        ui.add_space(8.0);
        let labels: &[&str] = if form.three { &["Left", "Middle (merge result)", "Right"] } else { &["Left", "Right"] };
        let mut submit = false;
        for (s, label) in labels.iter().enumerate() {
            ui.label(RichText::new(*label).size(12.5).color(pal.subtext1));
            ui.horizontal(|ui| {
                let r = ui.add(egui::TextEdit::singleline(&mut form.paths[s]).font(mono(13.0)).hint_text("a file or folder — type a path, browse, or drop it on the window").desired_width(ui.available_width() - 40.0));
                if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    submit = true;
                }
                let b = ui.add(egui::Button::new(RichText::new("\u{f07c}").size(14.0).color(pal.mauve))).on_hover_text("Browse");
                egui::Popup::menu(&b).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| browse(ui, &mut form.paths[s], pal));
            });
            ui.add_space(6.0);
        }
        if let Some(e) = &form.error {
            ui.label(RichText::new(format!("\u{f071}  {e}")).color(pal.red));
            ui.add_space(4.0);
        }
        ui.add_space(4.0);
        if ui.add(primary("\u{f0ec}  Compare", pal).min_size(vec2(120.0, 30.0))).clicked() || submit {
            let n = if form.three { 3 } else { 2 };
            out.push(Intent::Compare(form.paths[..n].to_vec()));
        }
        if !recent.is_empty() {
            ui.add_space(24.0);
            ui.label(RichText::new("RECENT").font(medium(11.5)).color(pal.subtext1));
            ui.add_space(4.0);
            egui::ScrollArea::vertical().auto_shrink([false, true]).show(ui, |ui| {
                for r in &recent {
                    let dir = std::path::Path::new(&r[0]).is_dir();
                    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
                    let p = ui.painter_at(rect);
                    if resp.hovered() {
                        p.rect_filled(rect, CornerRadius::same(4), pal.surface0);
                    }
                    p.text(rect.left_center() + vec2(10.0, 0.0), Align2::LEFT_CENTER, if dir { "\u{f07b}" } else { "\u{f15c}" }, prop(13.0), pal.blue);
                    let label = r.iter().map(|x| home_short(x)).collect::<Vec<_>>().join("   ⟷   ");
                    p.text(rect.left_center() + vec2(32.0, 0.0), Align2::LEFT_CENTER, label, mono(12.5), pal.text);
                    if resp.on_hover_text("Compare again").clicked() {
                        out.push(Intent::Compare(r.clone()));
                    }
                }
            });
        }
    });
}

/// A small file browser in a popup: folders open in place, a file is picked.
fn browse(ui: &mut Ui, path: &mut String, pal: &Palette) {
    ui.set_width(380.0);
    let p = crate::app::expand(if path.trim().is_empty() { "~" } else { path });
    let dir = if p.is_dir() { p } else { p.parent().map(|x| x.to_path_buf()).filter(|x| x.is_dir()).unwrap_or_else(crate::home) };
    ui.horizontal(|ui| {
        if ui.add(egui::Button::new(RichText::new("\u{f062}").color(pal.subtext1)).frame(false)).on_hover_text("Up").clicked() {
            if let Some(up) = dir.parent() {
                *path = up.display().to_string();
            }
        }
        if ui.add(egui::Button::new(RichText::new("\u{f015}").color(pal.subtext1)).frame(false)).on_hover_text("Home").clicked() {
            *path = crate::home().display().to_string();
        }
        ui.label(RichText::new(tail(&home_short(&dir.display().to_string()), 34)).font(mono(12.0)).color(pal.text));
    });
    if ui.add(primary("Use this folder", pal)).clicked() {
        *path = dir.display().to_string();
        ui.close();
    }
    ui.separator();
    let mut entries: Vec<(String, bool)> = std::fs::read_dir(&dir).map(|rd| rd.flatten().map(|e| (e.file_name().to_string_lossy().into_owned(), e.path().is_dir())).filter(|(n, _)| !n.starts_with('.')).collect()).unwrap_or_default();
    entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));
    egui::ScrollArea::vertical().max_height(340.0).show(ui, |ui| {
        for (name, is_dir) in entries {
            let icon = if is_dir { RichText::new("\u{f07b}").color(pal.blue) } else { RichText::new("\u{f15b}").color(pal.subtext0) };
            let r = ui.horizontal(|ui| {
                ui.label(icon);
                ui.add(egui::Button::new(name.as_str()).frame(false))
            });
            if r.inner.clicked() {
                *path = dir.join(&name).display().to_string();
                if !is_dir {
                    ui.close();
                }
            }
        }
    });
}

// ---------- Files ----------

fn block_color(b: &diff::Block, n: usize, pal: &Palette) -> Color32 {
    match b.kind {
        Kind::Same => Color32::TRANSPARENT,
        Kind::Conflict => pal.red,
        // The lanes keep distinct hues even when a wallbash theme is all one colour.
        Kind::Change if (0..n).any(|p| b.r[p].is_empty()) => pal.lanes[2],
        Kind::Change => pal.lanes[1],
    }
}

enum EditAct {
    Commit,
    Move(i64),
    Split(usize),
    JoinPrev,
    JoinNext,
}

fn file_view(app: &mut App, ui: &mut Ui, pal: &Palette, out: &mut Vec<Intent>) {
    let k = app.active;
    let tab_id = app.tabs[k].id;
    let TabKind::Files(f) = &mut app.tabs[k].kind else { return };
    let n = f.n();
    let full = ui.max_rect();
    let font = mono(13.0);
    let cw = ui.ctx().fonts_mut(|fo| fo.glyph_width(&font, '0'));
    let pw = ((full.width() - MAP - 6.0 - GUT * (n - 1) as f32) / n as f32).floor();
    let px = |p: usize| full.left() + p as f32 * (pw + GUT);
    let names = side_names(n);

    // Headers: which file, and whether it changed.
    for p in 0..n {
        let r = Rect::from_min_size(Pos2::new(px(p), full.top()), vec2(pw, 30.0));
        ui.painter().rect_filled(r, CornerRadius::same(5), pal.mantle);
        let d = &f.docs[p];
        let pt = ui.painter_at(r.shrink2(vec2(8.0, 0.0)));
        let cap = names[p].to_uppercase();
        let cap_w = pt.text(Pos2::new(r.left() + 10.0, r.center().y), Align2::LEFT_CENTER, &cap, medium(10.5), if n == 3 && p == 1 { pal.mauve } else { pal.overlay1 }).width();
        let mut flags = String::new();
        if d.dirty() {
            flags += "  ● changed";
        }
        if d.missing {
            flags += "  new file";
        }
        if d.crlf {
            flags += "  CRLF";
        }
        let fw = pt.text(Pos2::new(r.right() - 10.0, r.center().y), Align2::RIGHT_CENTER, flags.trim_start(), prop(11.5), if d.dirty() { pal.peach } else { pal.overlay1 }).width();
        let room = ((r.width() - cap_w - fw - 40.0) / (cw * 0.96)).max(8.0) as usize;
        pt.text(Pos2::new(r.left() + 18.0 + cap_w, r.center().y), Align2::LEFT_CENTER, tail(&home_short(&d.path.display().to_string()), room), mono(12.5), pal.text);
        ui.interact(r, ui.scope_id().with(("head", p)), Sense::hover()).on_hover_text(d.path.display().to_string());
    }
    let body = Rect::from_min_max(Pos2::new(full.left(), full.top() + 36.0), full.max);

    if let Some(d) = f.docs.iter().find(|d| d.binary || d.error.is_some()) {
        let same = f.docs.windows(2).all(|w| std::fs::read(&w[0].path).ok() == std::fs::read(&w[1].path).ok());
        let msg = match &d.error {
            Some(e) => format!("\u{f071}  {} can't be read: {e}", d.name()),
            None => format!("{} is a binary file, so it isn't shown as text.\nThe files are {}.", d.name(), if same { "identical" } else { "different" }),
        };
        ui.painter().text(body.center(), Align2::CENTER_CENTER, msg, prop(14.0), pal.subtext0);
        return;
    }

    let rows_n = f.rows.len();
    let digits = f.docs.iter().map(|d| d.lines.len()).max().unwrap_or(1).max(1).to_string().len() as f32;
    let nw = digits * cw + 16.0;
    let tw = pw - nw - 6.0;
    let max_chars = f.docs.iter().flat_map(|d| d.lines.iter()).map(|l| l.chars().count() + l.matches('\t').count() * 3).max().unwrap_or(0) as f32;
    let max_h = (max_chars * cw - tw + 20.0).max(0.0);
    let rows_rect = Rect::from_min_max(body.min, Pos2::new(body.right() - MAP - 6.0, body.bottom()));
    let view_h = rows_rect.height();
    let off_id = Id::unique(("offset", tab_id));
    let last_off: f32 = ui.data(|d| d.get_temp(off_id)).unwrap_or(0.0);

    // Shift+wheel or a sideways swipe scrolls the text sideways.
    if ui.rect_contains_pointer(rows_rect) {
        let dx = ui.input(|i| i.smooth_scroll_delta.x);
        f.hscroll = (f.hscroll - dx).clamp(0.0, max_h);
    }
    f.hscroll = f.hscroll.min(max_h);
    let hs = f.hscroll;

    let mut sa = egui::ScrollArea::vertical().id_salt(("rows", tab_id)).auto_shrink([false; 2]);
    if let Some(r) = f.scroll_to.take() {
        sa = sa.vertical_scroll_offset((r as f32 * ROW_H - view_h / 3.0).max(0.0));
    } else if let Some(r) = f.reveal.take() {
        let y = r as f32 * ROW_H;
        if y < last_off {
            sa = sa.vertical_scroll_offset(y);
        } else if y + ROW_H > last_off + view_h {
            sa = sa.vertical_scroll_offset(y + ROW_H - view_h);
        }
    }

    let mut act: Option<EditAct> = None;
    let mut start: Option<(usize, Option<usize>, usize, usize)> = None;
    let mut copy: Option<(usize, usize, usize)> = None;
    let ctx = ui.ctx().clone();
    let edit_id = Id::unique(("edit", tab_id));
    let so = ui.scope_builder(UiBuilder::new().max_rect(rows_rect), |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        sa.show_rows(ui, ROW_H, rows_n, |ui, range| {
            for i in range {
                let row = f.rows[i];
                let bl = &f.blocks[row.block];
                let first = i == 0 || f.rows[i - 1].block != row.block;
                let (rr, _) = ui.allocate_exact_size(vec2(rows_rect.width(), ROW_H), Sense::hover());
                let tint = block_color(bl, n, pal);
                let current = f.cur == Some(row.block);
                for p in 0..n {
                    let cell = Rect::from_min_size(Pos2::new(px(p), rr.top()), vec2(pw, ROW_H));
                    let painter = ui.painter_at(cell);
                    if bl.kind != Kind::Same {
                        if row.line[p].is_some() {
                            painter.rect_filled(cell, CornerRadius::ZERO, tint.gamma_multiply(0.16));
                        } else {
                            painter.rect_filled(cell, CornerRadius::ZERO, pal.surface0.gamma_multiply(0.35));
                        }
                        if first {
                            painter.hline(cell.x_range(), cell.top() + 0.5, Stroke::new(1.0, tint.gamma_multiply(0.5)));
                        }
                    }
                    if current {
                        painter.rect_filled(Rect::from_min_size(cell.left_top(), vec2(3.0, ROW_H)), CornerRadius::ZERO, pal.mauve);
                    }
                    let text_rect = Rect::from_min_max(Pos2::new(cell.left() + nw, cell.top()), Pos2::new(cell.right() - 4.0, cell.bottom()));
                    let Some(line) = row.line[p] else {
                        let r = ui.interact(text_rect, ui.scope_id().with(("cell", p, i)), Sense::click());
                        if r.double_clicked() {
                            start = Some((p, None, row.block, 0));
                        }
                        continue;
                    };
                    painter.text(Pos2::new(cell.left() + nw - 8.0, cell.center().y), Align2::RIGHT_CENTER, (line + 1).to_string(), mono(11.5), pal.overlay0);
                    let editing = f.edit.as_ref().is_some_and(|e| e.pane == p && e.line == line);
                    if editing {
                        let lines = f.docs[p].lines.len();
                        let a = line_editor(ui, f.edit.as_mut().unwrap(), text_rect, edit_id, line, lines, &font, pal);
                        if act.is_none() { act = a; }
                        continue;
                    }
                    let text = f.docs[p].lines[line].replace('\t', "    ");
                    // Inside a change, the characters that differ from the neighbour are marked.
                    let partner = match (n, p) {
                        (2, q) => 1 - q,
                        (_, 1) => if bl.differs[0] { 0 } else { 2 },
                        _ => 1,
                    };
                    let other = (bl.kind != Kind::Same).then(|| row.line[partner].map(|l| f.docs[partner].lines[l].replace('\t', "    "))).flatten();
                    let chars: Vec<char> = text.chars().collect();
                    let marks = match &other {
                        Some(o) => diff::changed_chars(&chars, &o.chars().collect::<Vec<_>>()),
                        None => vec![false; chars.len()],
                    };
                    let mut job = LayoutJob::default();
                    let mut s = 0;
                    while s < chars.len() {
                        let m = marks[s];
                        let e = (s..chars.len()).find(|&j| marks[j] != m).unwrap_or(chars.len());
                        let piece: String = chars[s..e].iter().collect();
                        job.append(&piece, 0.0, TextFormat { font_id: font.clone(), color: pal.text, background: if m { tint.gamma_multiply(0.45) } else { Color32::TRANSPARENT }, ..Default::default() });
                        s = e;
                    }
                    let galley = ui.painter().layout_job(job);
                    ui.painter_at(text_rect).galley(Pos2::new(text_rect.left() - hs, text_rect.center().y - galley.size().y / 2.0), galley, pal.text);
                    let r = ui.interact(text_rect, ui.scope_id().with(("cell", p, i)), Sense::click());
                    if r.clicked() {
                        let x = r.interact_pointer_pos().map_or(0.0, |q| q.x - text_rect.left() + hs);
                        start = Some((p, Some(line), row.block, (x / cw).round().max(0.0) as usize));
                    }
                }
                // Gutters: the change's colour, and arrows to copy it across.
                for g in 0..n - 1 {
                    let gr = Rect::from_min_size(Pos2::new(px(g) + pw, rr.top()), vec2(GUT, ROW_H));
                    if bl.kind != Kind::Same {
                        ui.painter().rect_filled(gr, CornerRadius::ZERO, tint.gamma_multiply(0.08));
                    }
                    if first && bl.differs[g] {
                        for (dx, icon, from, to) in [(0.0, "\u{f061}", g, g + 1), (GUT / 2.0, "\u{f060}", g + 1, g)] {
                            let b = Rect::from_min_size(Pos2::new(gr.left() + dx + 2.0, gr.top() + 1.0), vec2(GUT / 2.0 - 4.0, ROW_H - 2.0));
                            let r = ui.interact(b, ui.scope_id().with(("copy", g, i, from)), Sense::click());
                            if r.hovered() {
                                ui.painter().rect_filled(b, CornerRadius::same(4), pal.surface1);
                            }
                            ui.painter().text(b.center(), Align2::CENTER_CENTER, icon, prop(12.0), if r.hovered() { pal.mauve } else { pal.subtext1 });
                            if r.on_hover_text(format!("Copy {} → {}", names[from].to_lowercase(), names[to].to_lowercase())).clicked() {
                                copy = Some((row.block, from, to));
                            }
                        }
                    }
                }
            }
        })
    });
    let state = so.inner.state;
    ui.data_mut(|d| d.insert_temp(off_id, state.clamped_offset().y));

    // The overview: every change along the whole file; click to go there.
    let map = Rect::from_min_max(Pos2::new(body.right() - MAP, body.top()), body.max);
    ui.painter().rect_filled(map, CornerRadius::same(3), pal.crust);
    if rows_n > 0 {
        let scale = map.height() / rows_n as f32;
        let mut row = 0usize;
        for (b, bl) in f.blocks.iter().enumerate() {
            let len = bl.rows();
            if bl.kind != Kind::Same {
                let r = Rect::from_min_size(Pos2::new(map.left() + 2.0, map.top() + row as f32 * scale), vec2(MAP - 4.0, (len as f32 * scale).max(2.0)));
                ui.painter().rect_filled(r, CornerRadius::same(1), if f.cur == Some(b) { pal.mauve } else { block_color(bl, n, pal) });
            }
            row += len;
        }
        let total = (rows_n as f32 * ROW_H).max(1.0);
        let win = Rect::from_min_size(Pos2::new(map.left(), map.top() + state.clamped_offset().y / total * map.height()), vec2(MAP, (view_h / total * map.height()).min(map.height())));
        ui.painter().rect_stroke(win, CornerRadius::same(2), Stroke::new(1.0, pal.overlay1), egui::StrokeKind::Inside);
        let r = ui.interact(map, ui.scope_id().with("map"), Sense::click_and_drag());
        if let Some(pos) = r.interact_pointer_pos().filter(|_| r.clicked() || r.dragged()) {
            f.scroll_to = Some((((pos.y - map.top()) / map.height()) * rows_n as f32) as usize);
            ctx.request_repaint();
        }
    } else {
        ui.painter().text(rows_rect.center(), Align2::CENTER_CENTER, "These files are empty. Double-click to type.", prop(14.0), pal.overlay1);
        if ui.interact(rows_rect, ui.scope_id().with("empty"), Sense::click()).double_clicked() {
            start = Some((0, None, 0, 0));
        }
    }

    if let Some((block, from, to)) = copy {
        crate::app::commit_edit(f);
        out.push(Intent::CopyBlock { block, from, to });
    }
    apply_edit(f, act, &ctx, edit_id);
    if let Some((p, line, block, col)) = start {
        crate::app::commit_edit(f);
        match line {
            Some(l) => f.edit = Some(Edit { pane: p, line: l, text: f.docs[p].lines[l].clone(), cursor: Some(col) }),
            None => {
                let at = f.blocks.get(block).map_or(0, |b| b.r[p].end);
                f.insert_line(p, at, String::new());
                f.edit = Some(Edit { pane: p, line: at, text: String::new(), cursor: Some(0) });
            }
        }
        if f.blocks.get(block).is_some_and(|b| b.kind != Kind::Same) {
            f.cur = Some(block);
        }
    }
}

/// One line as a text field. Keys that leave the line are taken before the field sees them.
#[allow(clippy::too_many_arguments)]
fn line_editor(ui: &mut Ui, e: &mut Edit, rect: Rect, id: Id, line: usize, lines: usize, font: &FontId, pal: &Palette) -> Option<EditAct> {
    let ctx = ui.ctx().clone();
    let focused = ctx.memory(|m| m.has_focus(id));
    let cur = egui::text_edit::TextEditState::load(&ctx, id).and_then(|s| s.cursor.char_range()).filter(|r| r.primary == r.secondary).map(|r| r.primary.index.0);
    let len = e.text.chars().count();
    let mut act = None;
    if focused {
        ctx.input_mut(|i| {
            if i.consume_key(Modifiers::NONE, Key::ArrowUp) {
                act = Some(EditAct::Move(-1));
            } else if i.consume_key(Modifiers::NONE, Key::ArrowDown) {
                act = Some(EditAct::Move(1));
            } else if i.consume_key(Modifiers::NONE, Key::Enter) {
                act = Some(EditAct::Split(cur.unwrap_or(len)));
            } else if i.consume_key(Modifiers::NONE, Key::Escape) {
                act = Some(EditAct::Commit);
            } else if cur == Some(0) && line > 0 && i.consume_key(Modifiers::NONE, Key::Backspace) {
                act = Some(EditAct::JoinPrev);
            } else if cur == Some(len) && line + 1 < lines && i.consume_key(Modifiers::NONE, Key::Delete) {
                act = Some(EditAct::JoinNext);
            }
        });
    }
    ui.painter().rect_filled(rect.expand2(vec2(4.0, 0.0)), CornerRadius::same(2), pal.crust);
    let output = ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| egui::TextEdit::singleline(&mut e.text).id(id).font(font.clone()).frame(egui::Frame::NONE).margin(Margin::ZERO).desired_width(rect.width()).show(ui)).inner;
    if let Some(c) = e.cursor.take() {
        output.response.request_focus();
        let mut st = output.state;
        let c = egui::text::CCursor::new(c.min(len));
        st.cursor.set_char_range(Some(egui::text::CCursorRange::one(c)));
        st.store(&ctx, id);
    } else if act.is_none() && output.response.lost_focus() {
        act = Some(EditAct::Commit);
    }
    act
}

fn apply_edit(f: &mut FileCmp, act: Option<EditAct>, ctx: &egui::Context, id: Id) {
    let Some(act) = act else { return };
    let Some(e) = f.edit.take() else { return };
    let (p, line) = (e.pane, e.line);
    let col = egui::text_edit::TextEditState::load(ctx, id).and_then(|s| s.cursor.char_range()).map_or(0, |r| r.primary.index.0);
    let open = |f: &mut FileCmp, line: usize, cursor: usize| {
        let text = f.docs[p].lines.get(line).cloned().unwrap_or_default();
        f.edit = Some(Edit { pane: p, line, text, cursor: Some(cursor) });
        f.reveal = f.row_of(p, line);
    };
    match act {
        EditAct::Commit => f.set_line(p, line, e.text),
        EditAct::Move(d) => {
            f.set_line(p, line, e.text);
            let to = line as i64 + d;
            if to >= 0 && (to as usize) < f.docs[p].lines.len() {
                open(f, to as usize, col);
            }
        }
        EditAct::Split(at) => {
            let cut = e.text.char_indices().nth(at).map_or(e.text.len(), |(b, _)| b);
            let (a, b) = e.text.split_at(cut);
            let end = (line + 1).min(f.docs[p].lines.len());
            f.splice(p, line..end, vec![a.to_string(), b.to_string()]);
            open(f, line + 1, 0);
        }
        EditAct::JoinPrev => {
            let prev = f.docs[p].lines[line - 1].clone();
            let at = prev.chars().count();
            f.splice(p, line - 1..line + 1, vec![prev + &e.text]);
            open(f, line - 1, at);
        }
        EditAct::JoinNext => {
            let next = f.docs[p].lines[line + 1].clone();
            let at = e.text.chars().count();
            f.splice(p, line..line + 2, vec![e.text + &next]);
            open(f, line, at);
        }
    }
}

// ---------- Folders ----------

fn status_text(state: State, meta: &[Option<Meta>; 3], n: usize, is_dir: bool, pal: &Palette) -> (String, Color32) {
    let names = side_names(n);
    match state {
        State::Same => ("Identical".into(), pal.overlay1),
        State::Different => (if is_dir { "Contents differ" } else { "Different" }.into(), pal.lanes[1]),
        State::Missing => {
            let here: Vec<&str> = (0..n).filter(|&p| meta[p].is_some()).map(|p| names[p]).collect();
            let gone: Vec<String> = (0..n).filter(|&p| meta[p].is_none()).map(|p| names[p].to_lowercase()).collect();
            if here.len() == 1 { (format!("{} only", here[0]), pal.lanes[2]) } else { (format!("Not in {}", gone.join(", ")), pal.lanes[2]) }
        }
    }
}

struct DirRow {
    name: Option<String>,
    is_dir: bool,
    state: State,
    meta: [Option<Meta>; 3],
    changed: usize,
    error: Option<String>,
}

fn dir_view(app: &mut App, ui: &mut Ui, pal: &Palette, out: &mut Vec<Intent>) {
    let hide = app.hide_same;
    let k = app.active;
    let tab_id = app.tabs[k].id;
    let TabKind::Dirs(d) = &mut app.tabs[k].kind else { return };
    let n = d.n();
    let names = side_names(n);
    let full = ui.max_rect();
    let rows: Vec<DirRow> = d
        .listing(hide)
        .into_iter()
        .map(|r| match r {
            None => DirRow { name: None, is_dir: true, state: State::Same, meta: [None, None, None], changed: 0, error: None },
            Some(nd) => DirRow { name: Some(nd.name.clone()), is_dir: nd.is_dir(), state: nd.state, meta: nd.meta.clone(), changed: if nd.is_dir() { nd.changed_files() } else { 0 }, error: nd.error.clone() },
        })
        .collect();
    if let Some(s) = d.select.take() {
        if let Some(i) = rows.iter().position(|r| r.name.as_deref() == Some(s.as_str())) {
            d.cursor = i;
        }
    }
    d.cursor = d.cursor.min(rows.len().saturating_sub(1));

    // Location: up, then the path below the compared folders as clickable parts.
    let (loc, _) = ui.allocate_exact_size(vec2(full.width(), 34.0), Sense::hover());
    ui.painter().rect_filled(loc.shrink2(vec2(0.0, 3.0)), CornerRadius::same(4), pal.crust);
    ui.scope_builder(UiBuilder::new().max_rect(loc.shrink2(vec2(10.0, 3.0))).layout(Layout::left_to_right(Align::Center)), |ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let can_up = !d.rel.is_empty();
        if ui.add_enabled(can_up, egui::Button::new(RichText::new("\u{f062}").size(12.5).color(pal.subtext1)).frame(false)).on_hover_text("Up one folder (Backspace)").clicked() {
            out.push(Intent::DirUp);
        }
        ui.add_space(4.0);
        ui.spacing_mut().item_spacing.x = 1.0;
        let root = if d.rel.is_empty() { pal.text } else { pal.subtext0 };
        if ui.add(egui::Button::new(RichText::new("\u{f07b}  top").font(mono(12.5)).color(root)).frame(false)).on_hover_text("The folders you compared").clicked() {
            out.push(Intent::DirGo(0));
        }
        for (i, part) in d.rel.iter().enumerate() {
            ui.label(RichText::new(" / ").font(mono(12.5)).color(pal.overlay0));
            let last = i + 1 == d.rel.len();
            if ui.add(egui::Button::new(RichText::new(part).font(mono(12.5)).color(if last { pal.text } else { pal.subtext0 })).frame(false)).clicked() {
                out.push(Intent::DirGo(i + 1));
            }
        }
        if d.loading {
            ui.add_space(10.0);
            ui.spinner();
            ui.label(RichText::new(format!("comparing… {} files", d.progress.load(Ordering::Relaxed))).size(12.0).color(pal.subtext0));
        }
    });
    ui.add_space(4.0);

    // Columns: name and result, then size and date for every side.
    let side_w = 220.0;
    let status_w = 150.0;
    let name_w = (full.width() - status_w - side_w * n as f32 - 10.0).max(160.0);
    let col_x = |c: usize| full.left() + 8.0 + if c == 0 { 0.0 } else { name_w + status_w + (c - 1) as f32 * side_w };
    let (hdr, _) = ui.allocate_exact_size(vec2(full.width(), 44.0), Sense::hover());
    let hp = ui.painter_at(hdr);
    hp.text(Pos2::new(col_x(0) + 4.0, hdr.bottom() - 10.0), Align2::LEFT_CENTER, "Name", medium(12.0), pal.subtext1);
    hp.text(Pos2::new(col_x(0) + name_w, hdr.bottom() - 10.0), Align2::LEFT_CENTER, "Result", medium(12.0), pal.subtext1);
    for p in 0..n {
        let x = col_x(p + 1);
        let root = d.roots[p].display().to_string();
        hp.text(Pos2::new(x, hdr.top() + 10.0), Align2::LEFT_CENTER, format!("{}  {}", names[p].to_uppercase(), tail(&home_short(&root), 28)), medium(11.0), if n == 3 && p == 1 { pal.mauve } else { pal.overlay1 });
        hp.text(Pos2::new(x + 70.0, hdr.bottom() - 10.0), Align2::RIGHT_CENTER, "Size", medium(12.0), pal.subtext1);
        hp.text(Pos2::new(x + 84.0, hdr.bottom() - 10.0), Align2::LEFT_CENTER, "Modified", medium(12.0), pal.subtext1);
        ui.interact(Rect::from_min_size(Pos2::new(x, hdr.top()), vec2(side_w, 20.0)), ui.scope_id().with(("root", p)), Sense::hover()).on_hover_text(root);
    }
    hp.hline(hdr.x_range(), hdr.bottom() - 0.5, Stroke::new(1.0, pal.surface0));

    let list = Rect::from_min_max(Pos2::new(full.left(), hdr.bottom() + 2.0), full.max);
    if rows.is_empty() && !d.loading {
        let msg = if hide { "Everything here is identical (identical items are hidden)" } else { "These folders are empty" };
        ui.painter().text(list.center(), Align2::CENTER_CENTER, msg, prop(14.0), pal.overlay1);
    }
    let reveal = std::mem::take(&mut d.reveal);
    let cursor = d.cursor;
    let mut clicked = None;
    let mut open = false;
    ui.scope_builder(UiBuilder::new().max_rect(list), |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut sa = egui::ScrollArea::vertical().id_salt(("dir", tab_id)).auto_shrink([false; 2]);
        if reveal {
            let off: f32 = ui.data(|x| x.get_temp(Id::unique(("doff", tab_id)))).unwrap_or(0.0);
            let y = cursor as f32 * 24.0;
            if y < off {
                sa = sa.vertical_scroll_offset(y);
            } else if y + 24.0 > off + list.height() {
                sa = sa.vertical_scroll_offset(y + 24.0 - list.height());
            }
        }
        let o = sa.show_rows(ui, 24.0, rows.len(), |ui, range| {
            for i in range {
                let row = &rows[i];
                let (r, resp) = ui.allocate_exact_size(vec2(list.width(), 24.0), Sense::click());
                let p = ui.painter_at(r);
                if i == cursor {
                    p.rect_filled(r, CornerRadius::same(4), pal.surface0);
                    p.rect_stroke(r, CornerRadius::same(4), Stroke::new(1.0, pal.mauve.gamma_multiply(0.6)), egui::StrokeKind::Inside);
                } else if resp.hovered() {
                    p.rect_filled(r, CornerRadius::same(4), pal.mantle);
                }
                let y = r.center().y;
                let Some(name) = &row.name else {
                    p.text(Pos2::new(col_x(0) + 4.0, y), Align2::LEFT_CENTER, "\u{f062}", prop(12.0), pal.overlay1);
                    p.text(Pos2::new(col_x(0) + 26.0, y), Align2::LEFT_CENTER, "..", prop(13.0), pal.text);
                    if resp.clicked() {
                        clicked = Some(i);
                    }
                    if resp.double_clicked() {
                        out.push(Intent::DirUp);
                    }
                    continue;
                };
                let (status, sc) = status_text(row.state, &row.meta, n, row.is_dir, pal);
                let icon_c = match row.state {
                    State::Same if row.is_dir => pal.blue.gamma_multiply(0.7),
                    State::Same => pal.subtext0,
                    _ => sc,
                };
                p.text(Pos2::new(col_x(0) + 4.0, y), Align2::LEFT_CENTER, if row.is_dir { "\u{f07b}" } else { "\u{f15b}" }, prop(13.0), icon_c);
                let name_c = if row.state == State::Same { pal.subtext1 } else { pal.text };
                let clip = ui.painter_at(Rect::from_min_max(r.min, Pos2::new(col_x(0) + name_w - 10.0, r.max.y)));
                let nwid = clip.text(Pos2::new(col_x(0) + 26.0, y), Align2::LEFT_CENTER, name, prop(13.0), name_c).width();
                if row.changed > 0 && row.state != State::Missing {
                    clip.text(Pos2::new(col_x(0) + 34.0 + nwid, y), Align2::LEFT_CENTER, format!("{} changed", row.changed), prop(11.0), pal.overlay1);
                }
                p.text(Pos2::new(col_x(0) + name_w, y), Align2::LEFT_CENTER, if row.error.is_some() { "Can't read" } else { status.as_str() }, prop(12.5), if row.error.is_some() { pal.red } else { sc });
                for s in 0..n {
                    let x = col_x(s + 1);
                    match &row.meta[s] {
                        Some(m) => {
                            p.text(Pos2::new(x + 70.0, y), Align2::RIGHT_CENTER, if m.is_dir { "<DIR>".to_string() } else { dirs::human(m.size) }, mono(11.5), if m.is_dir { pal.overlay1 } else { pal.subtext0 });
                            p.text(Pos2::new(x + 84.0, y), Align2::LEFT_CENTER, date(m.modified), mono(11.5), pal.overlay1);
                        }
                        None => {
                            p.text(Pos2::new(x + 70.0, y), Align2::RIGHT_CENTER, "—", mono(11.5), pal.overlay0);
                        }
                    }
                }
                if resp.clicked() || resp.secondary_clicked() {
                    clicked = Some(i);
                }
                if resp.double_clicked() {
                    clicked = Some(i);
                    open = true;
                }
                let resp = if let Some(e) = &row.error { resp.on_hover_text(e) } else { resp };
                resp.context_menu(|ui| {
                    if ui.button(if row.is_dir { "\u{f07c}  Open folder" } else { "\u{f0ec}  Compare files" }).clicked() {
                        clicked = Some(i);
                        open = true;
                    }
                    ui.separator();
                    for from in 0..n {
                        for to in 0..n {
                            if from != to && row.meta[from].is_some() && row.state != State::Same && ui.button(format!("{}  Copy {} → {}", if to > from { "\u{f061}" } else { "\u{f060}" }, names[from].to_lowercase(), names[to].to_lowercase())).clicked() {
                                out.push(Intent::DirCopy { name: name.clone(), from, to });
                            }
                        }
                    }
                    for s in 0..n {
                        if row.meta[s].is_some() && ui.button(RichText::new(format!("\u{f1f8}  Delete from {}", names[s].to_lowercase())).color(pal.red)).clicked() {
                            out.push(Intent::DirDelete { name: name.clone(), side: s });
                        }
                    }
                });
            }
        });
        ui.data_mut(|x| x.insert_temp(Id::unique(("doff", tab_id)), o.state.clamped_offset().y));
    });
    if let Some(i) = clicked {
        d.cursor = i;
        if open {
            out.push(Intent::DirOpen);
        }
    }
}

// ---------- Overlays ----------

fn confirm(app: &mut App, ctx: &egui::Context, pal: &Palette, out: &mut Vec<Intent>) {
    let Some(c) = &app.confirm else { return };
    let mut result: Option<bool> = None;
    let resp = egui::Modal::new(Id::unique("confirm")).show(ctx, |ui| {
        ui.set_width(460.0);
        ui.heading(c.title.as_str());
        ui.add_space(6.0);
        ui.label(RichText::new(c.body.as_str()).color(pal.subtext0));
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            let danger = matches!(c.then, Intent::DirDeleteNow { .. });
            let ok = if danger { egui::Button::new(RichText::new(c.ok.as_str()).color(Color32::WHITE)).fill(pal.red) } else { primary(&c.ok, pal) };
            if ui.add(ok).clicked() || ui.input(|i| i.key_pressed(Key::Enter)) {
                result = Some(true);
            }
            if ui.button("Cancel").clicked() {
                result = Some(false);
            }
        });
    });
    if resp.should_close() && result.is_none() {
        result = Some(false);
    }
    if let Some(ok) = result {
        let c = app.confirm.take().unwrap();
        if ok {
            out.push(c.then);
        }
    }
}

fn palette(app: &mut App, ctx: &egui::Context, pal: &Palette, out: &mut Vec<Intent>) {
    if !app.palette_open {
        return;
    }
    let cmds = app.commands();
    let words: Vec<String> = app.palette_query.to_lowercase().split_whitespace().map(String::from).collect();
    let hits: Vec<&(String, Intent)> = cmds.iter().filter(|(l, _)| words.iter().all(|w| l.to_lowercase().contains(w))).collect();
    let (up, down, enter) = ctx.input(|i| (i.key_pressed(Key::ArrowUp), i.key_pressed(Key::ArrowDown), i.key_pressed(Key::Enter)));
    if down {
        app.palette_sel += 1;
    }
    if up {
        app.palette_sel = app.palette_sel.saturating_sub(1);
    }
    app.palette_sel = app.palette_sel.min(hits.len().saturating_sub(1));
    let mut chosen: Option<Intent> = None;
    let resp = egui::Modal::new(Id::unique("palette")).show(ctx, |ui| {
        ui.set_width(560.0);
        let r = ui.add(egui::TextEdit::singleline(&mut app.palette_query).hint_text("Type a command, tab or recent comparison…").desired_width(f32::INFINITY));
        r.request_focus();
        if r.changed() {
            app.palette_sel = 0;
        }
        ui.add_space(4.0);
        egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
            for (k, (label, intent)) in hits.iter().enumerate() {
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::click());
                let p = ui.painter_at(rect);
                if k == app.palette_sel {
                    p.rect_filled(rect, CornerRadius::same(3), pal.mauve.gamma_multiply(0.22));
                } else if resp.hovered() {
                    p.rect_filled(rect, CornerRadius::same(3), pal.surface0.gamma_multiply(0.8));
                }
                p.text(rect.left_center() + vec2(10.0, 0.0), Align2::LEFT_CENTER, label, prop(13.5), pal.text);
                if k == app.palette_sel && (down || up) {
                    ui.scroll_to_rect(rect, None);
                }
                if resp.clicked() || (enter && k == app.palette_sel) {
                    chosen = Some(intent.clone());
                }
            }
            if hits.is_empty() {
                ui.label(RichText::new("Nothing matches.").color(pal.overlay1));
            }
        });
    });
    if let Some(i) = chosen {
        app.palette_open = false;
        if matches!(i, Intent::Compare(_)) {
            out.push(Intent::NewTab);
        }
        out.push(i);
    } else if resp.should_close() {
        app.palette_open = false;
    }
}

fn toast(app: &mut App, ctx: &egui::Context, pal: &Palette) {
    let Some((text, ok, at)) = &app.toast else { return };
    if at.elapsed().as_secs_f32() > 6.0 {
        app.toast = None;
        return;
    }
    ctx.request_repaint_after(std::time::Duration::from_millis(250));
    egui::Area::new(Id::unique("toast")).anchor(Align2::RIGHT_BOTTOM, vec2(-16.0, -36.0)).order(egui::Order::Foreground).show(ctx, |ui| {
        egui::Frame::NONE
            .fill(pal.mantle)
            .stroke(Stroke::new(1.5, if *ok { pal.green } else { pal.red }))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_max_width(420.0);
                ui.label(RichText::new(format!("{}  {text}", if *ok { "\u{f00c}" } else { "\u{f00d}" })).color(pal.text));
            });
    });
}

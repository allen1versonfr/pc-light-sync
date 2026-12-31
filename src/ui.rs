//! The window: a panel of controls with the room beside it. DESIGN.md says why it looks like this.
use crate::{
    Mode,
    color::{Tone, ZONES, Zone},
    homekit, screen, set_mode,
    settings::{Place, React, Settings, Speed},
    setup::{self, Setup},
    shared::{Bulb, Shared, lock},
    update, windows_session,
};
use eframe::egui::{
    self, Align, Align2, Color32, ColorImage, FontId, Frame, Key, Layout, Margin, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, TextureHandle,
    TextureOptions, Ui, Vec2, ViewportCommand, pos2, vec2,
};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
    time::{Duration, Instant},
};
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem},
};

const ROOM: Color32 = Color32::from_rgb(20, 19, 18);
const PANEL: Color32 = Color32::from_rgb(31, 29, 27);
const RAISED: Color32 = Color32::from_rgb(48, 45, 42);
const LINE: Color32 = Color32::from_rgb(120, 113, 105);
const TEXT: Color32 = Color32::from_rgb(238, 233, 226);
const QUIET: Color32 = Color32::from_rgb(176, 168, 158);
const AMBER: Color32 = Color32::from_rgb(242, 184, 75);

const PANEL_WIDTH: f32 = 380.0;
const HEIGHT: f32 = 930.0;

/// What the icon by the clock, or a second start of the app, asked for.
static ASKED: AtomicU8 = AtomicU8::new(0);
const SHOW: u8 = 1;
const QUIT: u8 = 2;

pub fn ask_to_show(ctx: &egui::Context) {
    ASKED.fetch_or(SHOW, Ordering::Relaxed);
    ctx.request_repaint();
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Main,
    Lights,
    Home,
    About,
}

pub struct Window {
    shared: Arc<Shared>,
    folder: PathBuf,
    page: Page,
    selected: Option<String>,
    screens: Vec<screen::Screen>,
    focused: bool,
    /// What the bulb being dragged followed at first, and on which side it was.
    held: Option<(Zone, i8)>,
    user_code: String,
    qr: Option<(String, TextureHandle)>,
    paired: bool,
    log: String,
    /// Whether Windows starts the app.
    starts: bool,
    /// Hide again right away, because Windows started the app. The window library shows it after the first picture.
    hide: bool,
    quitting: Option<Instant>,
    _tray: Option<TrayIcon>,
}

pub fn size(room: bool) -> Vec2 {
    vec2(if room { 1020.0 } else { PANEL_WIDTH }, HEIGHT)
}

/// shortcut: a plain lamp shape until the app has a real icon, swap it here when it does.
pub fn icon() -> (Vec<u8>, u32) {
    let size = 32;
    let pixels = (0..size * size)
        .flat_map(|i| {
            let (x, y) = ((i % size) as f32 - 15.5, (i / size) as f32 - 15.5);
            let bulb = x.hypot(y + 4.0) < 10.5 || (x.abs() < 5.0 && (4.0..9.0).contains(&y));
            let base = x.abs() < 5.0 && (10.0..14.5).contains(&y);
            let c = if bulb { AMBER } else { QUIET };
            [c.r(), c.g(), c.b(), if bulb || base { 255 } else { 0 }]
        })
        .collect();
    (pixels, size)
}

fn tray(ctx: &egui::Context) -> anyhow::Result<TrayIcon> {
    let (show, quit) = (MenuItem::new("Open PC Light Sync", true, None), MenuItem::new("Quit", true, None));
    let menu = Menu::new();
    menu.append_items(&[&show, &quit])?;
    let (quit, wake) = (quit.id().clone(), ctx.clone());
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        ASKED.fetch_or(if event.id == quit { QUIT } else { SHOW }, Ordering::Relaxed);
        wake.request_repaint();
    })));
    let wake = ctx.clone();
    TrayIconEvent::set_event_handler(Some(move |event| {
        if matches!(event, TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. }) {
            ask_to_show(&wake);
        }
    }));
    let (pixels, size) = icon();
    Ok(TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_tooltip("PC Light Sync")
        .with_icon(Icon::from_rgba(pixels, size, size)?)
        .build()?)
}

fn style(ctx: &egui::Context) {
    // Windows' own typeface, as the window sits among Windows' settings and is read at a glance.
    if let Ok(font) = std::fs::read(r"C:\Windows\Fonts\segoeui.ttf") {
        let mut fonts = egui::FontDefinitions::default();
        fonts.font_data.insert("segoe".into(), Arc::new(egui::FontData::from_owned(font)));
        fonts.families.entry(egui::FontFamily::Proportional).or_default().insert(0, "segoe".into());
        ctx.set_fonts(fonts);
    }
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|s| {
        for (text, size) in [(egui::TextStyle::Body, 15.0), (egui::TextStyle::Button, 15.0), (egui::TextStyle::Small, 13.0), (egui::TextStyle::Heading, 20.0)] {
            s.text_styles.insert(text, FontId::proportional(size));
        }
        s.spacing.item_spacing = vec2(8.0, 8.0);
        s.spacing.button_padding = vec2(12.0, 6.0);
        s.spacing.interact_size = vec2(40.0, 32.0);
        s.spacing.slider_width = 130.0;
        s.spacing.combo_width = 200.0;
        let v = &mut s.visuals;
        v.panel_fill = PANEL;
        v.window_fill = PANEL;
        v.extreme_bg_color = ROOM;
        v.override_text_color = Some(TEXT);
        v.weak_text_color = Some(QUIET);
        v.selection.bg_fill = AMBER.gamma_multiply(0.35);
        v.selection.stroke = Stroke::new(2.0, AMBER);
        v.slider_trailing_fill = true;
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, RAISED);
        v.widgets.inactive.bg_fill = RAISED;
        v.widgets.inactive.weak_bg_fill = RAISED;
        // Also marks what the keyboard is on.
        for w in [&mut v.widgets.hovered, &mut v.widgets.active] {
            w.bg_fill = Color32::from_rgb(66, 62, 57);
            w.weak_bg_fill = w.bg_fill;
            w.bg_stroke = Stroke::new(2.0, AMBER);
        }
        for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
            w.corner_radius = 6.into();
            w.expansion = 0.0;
        }
    });
}

fn paint(tone: Tone) -> Color32 {
    let [r, g, b] = tone.on_screen().map(|c| (c.clamp(0.0, 1.0) * 255.0) as u8);
    Color32::from_rgb(r, g, b)
}

fn small(text: impl Into<String>) -> RichText {
    RichText::new(text).size(13.0).color(QUIET)
}

fn heading(ui: &mut Ui, text: &str) {
    ui.add_space(12.0);
    ui.label(RichText::new(text).size(16.0).strong());
}

/// A label with its explanation in a tooltip.
fn explained(ui: &mut Ui, text: &str, why: &str) {
    ui.horizontal(|ui| {
        ui.label(text);
        ui.add(egui::Button::new(small("?")).min_size(vec2(22.0, 22.0)).corner_radius(4)).on_hover_text(why).on_disabled_hover_text(why);
    });
}

fn percent(ui: &mut Ui, name: &str, value: &mut f32, most: f32) {
    let mut shown = (*value * 100.0).round();
    let slider = ui.add(egui::Slider::new(&mut shown, 0.0..=most).step_by(1.0).fixed_decimals(0).suffix("%"));
    slider.widget_info(|| egui::WidgetInfo::slider(true, shown as f64, name));
    if slider.changed() {
        *value = shown / 100.0;
    }
}

fn zone_name(zone: Zone) -> &'static str {
    ZONES[zone as usize].1
}

impl Window {
    pub fn new(cc: &eframe::CreationContext, shared: Arc<Shared>, folder: PathBuf, hidden: bool) -> Self {
        style(&cc.egui_ctx);
        let tray = tray(&cc.egui_ctx).inspect_err(|e| crate::note!("No icon by the clock: {e:#}")).ok();
        Self {
            shared,
            folder,
            page: Page::Main,
            selected: None,
            screens: screen::list(),
            focused: true,
            held: None,
            user_code: String::new(),
            qr: None,
            paired: false,
            log: String::new(),
            starts: windows_session::starts_with_windows(),
            // Without the icon there would be no way to the window.
            hide: hidden && tray.is_some(),
            quitting: None,
            _tray: tray,
        }
    }

    fn change(&self, change: impl FnOnce(&mut Settings)) {
        self.shared.settings.send_modify(change);
    }

    fn show_qr(&mut self, ui: &mut Ui, text: &str) {
        if self.qr.as_ref().is_none_or(|(old, _)| old != text) {
            let Ok(code) = qrcode::QrCode::new(text) else {
                ui.label("The QR code couldn't be drawn.");
                return;
            };
            let (width, edge) = (code.width(), 4);
            let side = width + 2 * edge;
            let mut image = ColorImage::filled([side, side], Color32::WHITE);
            for (i, color) in code.to_colors().into_iter().enumerate() {
                if color == qrcode::Color::Dark {
                    image[(i % width + edge, i / width + edge)] = Color32::BLACK;
                }
            }
            self.qr = Some((text.to_string(), ui.ctx().load_texture("qr", image, TextureOptions::NEAREST)));
        }
        if let Some((_, texture)) = &self.qr {
            ui.add(egui::Image::new((texture.id(), Vec2::splat(260.0))).alt_text("QR code"));
        }
    }

    fn back(&mut self, ui: &mut Ui, title: &str) -> bool {
        let mut left = ui.input(|i| i.key_pressed(Key::Escape));
        ui.horizontal(|ui| {
            left |= ui.button("Back").clicked();
            ui.label(RichText::new(title).size(20.0).strong());
        });
        ui.add_space(4.0);
        if left {
            self.page = Page::Main;
        }
        left
    }

    fn main_page(&mut self, ui: &mut Ui) {
        let syncing = *self.shared.mode.borrow() == Mode::Sync;
        let now = self.shared.settings.borrow().clone();
        let mut s = now.clone();

        let (text, fill, ink) = if syncing { ("Lights are syncing", AMBER, ROOM) } else { ("Lights are left alone", RAISED, TEXT) };
        let switch = egui::Button::selectable(false, RichText::new(text).size(18.0).color(ink)).fill(fill).min_size(vec2(ui.available_width(), 52.0));
        let switch = ui.add(switch).on_hover_text(if syncing { "Click to stop. The lights go back to how they were." } else { "Click to start." });
        switch.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, true, syncing, "Lights are syncing"));
        if switch.clicked() {
            set_mode(&self.shared.mode, if syncing { Mode::Idle } else { Mode::Sync });
        }
        let problem = lock(&self.shared.problem).clone();
        if !problem.is_empty() {
            ui.label(problem);
        }

        heading(ui, "Screen");
        let gone = !s.screen.is_empty() && !self.screens.iter().any(|d| d.name == s.screen);
        ui.horizontal_wrapped(|ui| {
            let all = if self.screens.len() == 2 { "Both" } else { "All" };
            if self.screens.len() != 1 {
                ui.selectable_value(&mut s.screen, String::new(), all)
                    .on_hover_text("The left bulb follows the leftmost screen, the right bulbs follow the rightmost one, and the middle bulb the brighter one.");
            }
            for d in &self.screens {
                let picked = s.screen == d.name || (self.screens.len() == 1 && s.screen.is_empty());
                if ui.selectable_label(picked, &d.name).on_hover_text(format!("{} x {}", d.width, d.height)).clicked() {
                    s.screen = d.name.clone();
                }
            }
        });
        if gone {
            ui.label(small(format!("{} isn't connected, so all screens are used.", s.screen)));
        }

        heading(ui, "Reacts to");
        ui.horizontal(|ui| {
            for (react, name, why) in [
                (React::Picture, "Picture", "Only what is on the screen."),
                (React::Both, "Picture and sound", "Colours from the screen. Bass makes the lights jump. For games and films."),
                (React::Sound, "Sound", "Only what you hear, in slowly changing colours. For music."),
            ] {
                ui.selectable_value(&mut s.react, react, name).on_hover_text(why);
            }
        });

        if s.react != React::Sound {
            heading(ui, "Main colour of");
            ui.horizontal(|ui| {
                ui.selectable_value(&mut s.whole, false, "Its own area")
                    .on_hover_text("Each bulb shows the most common colour in the part of the screen it follows.");
                ui.selectable_value(&mut s.whole, true, "The whole screen")
                    .on_hover_text("All bulbs show the same colour: the most common one on the screen.");
            });
        }

        heading(ui, "Light");
        egui::Grid::new("light").num_columns(2).spacing(vec2(12.0, 6.0)).show(ui, |ui| {
            ui.label("Brightness");
            percent(ui, "Brightness", &mut s.brightness, 100.0);
            ui.end_row();
            explained(ui, "Dark scenes", "How much dark pictures are lifted. At 0% the lights are as dark as the picture. Black stays dark.");
            percent(ui, "Dark scenes", &mut s.lift, 100.0);
            ui.end_row();
            explained(ui, "Colour", "100% is the colour on the screen. Lower is paler, higher is stronger.");
            percent(ui, "Colour", &mut s.color, 200.0);
            ui.end_row();
            if s.react == React::Both {
                explained(ui, "Sound", "How much the bass changes the brightness. Energizer bulbs only follow it slowly.");
                percent(ui, "Sound", &mut s.sound, 100.0);
                ui.end_row();
            }
            explained(ui, "Speed", "How quickly the lights change. Energizer bulbs are always slower than Hue.");
            ui.horizontal(|ui| {
                for (speed, name) in [(Speed::Calm, "Calm"), (Speed::Normal, "Normal"), (Speed::Fast, "Fast")] {
                    ui.selectable_value(&mut s.speed, speed, name);
                }
            });
            ui.end_row();
        });

        heading(ui, "Bulbs");
        let bulbs = self.shared.bulbs();
        if bulbs.is_empty() {
            ui.label(small("No bulbs yet. Set up Hue or Energizer under Set up bulbs."));
        }
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for bulb in &bulbs {
                self.bulb_row(ui, bulb, &mut s);
            }
        });

        ui.add_space(14.0);
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            for (page, name) in [(Page::Lights, "Set up bulbs"), (Page::Home, "Apple Home"), (Page::About, "More settings")] {
                if ui.button(name).clicked() {
                    self.page = page;
                    self.log.clear();
                }
            }
            let room = if s.show_room { "Hide the room" } else { "Show the room" };
            if ui.button(room).clicked() {
                s.show_room = !s.show_room;
                ui.send_viewport_cmd(ViewportCommand::InnerSize(size(s.show_room)));
            }
            if ui.button("Quit").on_hover_text("Stops syncing and puts the lights back.").clicked() {
                ASKED.fetch_or(QUIT, Ordering::Relaxed);
            }
        });
        if let Some(newer) = lock(&self.shared.updates).newer.clone() {
            ui.label(format!("Version {newer} is out. Install it under More settings."));
        }
        ui.label(small("Closing this window keeps the lights running. The app stays by the clock."));
        if s != now {
            self.change(|old| *old = s);
        }
    }

    fn bulb_row(&mut self, ui: &mut Ui, bulb: &Bulb, s: &mut Settings) {
        let open = self.selected.as_deref() == Some(&bulb.id);
        let mine = s.bulb(&bulb.id);
        let zone = mine.zone.unwrap_or(bulb.zone);
        let (rect, row) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click());
        row.widget_info(|| egui::WidgetInfo::selected(egui::Role::DisclosureTriangle, true, open, format!("{}, {}", bulb.name, zone_name(zone))));
        let p = ui.painter();
        if open || row.hovered() || row.has_focus() {
            p.rect_filled(rect, 6, RAISED);
        }
        if row.has_focus() {
            p.rect_stroke(rect, 6, Stroke::new(2.0, AMBER), StrokeKind::Inside);
        }
        let dot = pos2(rect.left() + 20.0, rect.center().y);
        p.circle(dot, 9.0, bulb.shown.map_or(Color32::TRANSPARENT, paint), Stroke::new(1.5, LINE));
        let clip = p.with_clip_rect(rect.shrink2(vec2(8.0, 0.0)));
        clip.text(pos2(rect.left() + 42.0, rect.top() + 4.0), Align2::LEFT_TOP, &bulb.name, FontId::proportional(15.0), TEXT);
        let under = if bulb.shown.is_some() { zone_name(zone) } else { &bulb.status };
        clip.text(pos2(rect.left() + 42.0, rect.top() + 23.0), Align2::LEFT_TOP, under, FontId::proportional(13.0), QUIET);
        if row.clicked() {
            self.selected = (!open).then(|| bulb.id.clone());
        }
        if !open {
            return;
        }
        let mut new = mine.clone();
        Frame::new().inner_margin(Margin { left: 42, right: 0, top: 2, bottom: 8 }).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            // The row above has room for only one line of it.
            if bulb.shown.is_none() && bulb.status.len() > 40 {
                ui.label(small(&bulb.status));
            }
            ui.label("Follows");
            let mut picked = zone;
            zone_box(ui, &bulb.id, &mut picked);
            if picked != zone {
                new.zone = Some(picked);
            }
            ui.label("Its own brightness");
            percent(ui, "Its own brightness", &mut new.brightness, 100.0);
            if bulb.energizer {
                ui.checkbox(&mut new.plain, "Use basic colour commands")
                    .on_hover_text("Turn this on only if the bulb is connected but doesn't change colour. It works on every bulb, but is less smooth.");
            }
            let on = bulb.shown.is_some();
            if ui.add_enabled(on, egui::Button::new("Flash this bulb")).on_disabled_hover_text("Only while it follows the screen.").clicked() {
                self.shared.flash(&bulb.id);
            }
        });
        if new != mine {
            s.bulbs.insert(bulb.id.clone(), new);
        }
    }

    fn lights_page(&mut self, ui: &mut Ui) {
        if self.back(ui, "Set up bulbs") {
            if !matches!(*lock(&self.shared.setup), Setup::None) {
                setup::close(&self.shared);
            }
            return;
        }
        let step = lock(&self.shared.setup).clone();
        match step {
            Setup::None => {
                heading(ui, "Philips Hue");
                ui.label("The app finds the bridge by itself. The first time, you press the round button on the bridge.");
                if ui.button("Set up Hue").clicked() {
                    setup::hue(&self.shared);
                }
                heading(ui, "Energizer");
                ui.label("The bulbs have to be in the Smart Life app. Its User Code is under Me, the gear, Account and Security.");
                ui.horizontal(|ui| {
                    let label = ui.label("User Code");
                    ui.add(egui::TextEdit::singleline(&mut self.user_code).desired_width(140.0).background_color(RAISED)).labelled_by(label.id);
                });
                let ready = !self.user_code.trim().is_empty();
                if ui.add_enabled(ready, egui::Button::new("Set up Energizer")).on_disabled_hover_text("Type the User Code first.").clicked() {
                    setup::energizer(&self.shared, std::mem::take(&mut self.user_code));
                }
            }
            Setup::Working(text) => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(text);
                });
            }
            Setup::Scan(qr) => {
                ui.label("In Smart Life, tap + at the top right, then Scan, and scan this.");
                self.show_qr(ui, &qr);
            }
            Setup::Choose(source, mut found) => {
                ui.label("Choose what each bulb follows. Flash turns it pink for a moment, to see which one it is.");
                for f in &mut found {
                    ui.separator();
                    ui.label(RichText::new(&f.name).strong());
                    ui.horizontal(|ui| {
                        let mut used = f.zone.is_some();
                        if ui.checkbox(&mut used, "Use").changed() {
                            f.zone = used.then_some(Zone::Middle);
                        }
                        if let Some(zone) = &mut f.zone {
                            zone_box(ui, &f.id, zone);
                        }
                        if ui.button("Flash").clicked() {
                            setup::flash(&self.shared, source.clone(), f.id.clone());
                        }
                    });
                }
                ui.separator();
                let any = found.iter().any(|f| f.zone.is_some());
                let save = ui.add_enabled(any, egui::Button::new("Use these bulbs")).on_disabled_hover_text("Tick at least one bulb.");
                if save.clicked() {
                    setup::finish(&self.shared, source, found);
                } else {
                    *lock(&self.shared.setup) = Setup::Choose(source, found);
                }
            }
            Setup::Failed(why) => {
                ui.label(format!("That didn't work: {why}."));
                if ui.button("Try again").clicked() {
                    setup::close(&self.shared);
                }
            }
        }
    }

    fn home_page(&mut self, ui: &mut Ui) {
        if self.back(ui, "Apple Home") {
            return;
        }
        let pairing = lock(&self.shared.pairing).clone();
        self.paired = homekit::paired(&self.folder);
        if !pairing.problem.is_empty() {
            ui.label(format!("Apple Home isn't available: {}.", pairing.problem));
        } else if self.paired {
            ui.label("The lights are in Apple Home.");
            ui.label("PC Sync switches syncing on and off, and its brightness is for all bulbs together, Hue too.");
            ui.label(
                "An Energizer bulb's brightness works while it follows the screen. Pick a colour and it keeps that colour, until you switch it off and on again.",
            );
            ui.label("Hue bulbs come into Apple Home through the Hue Bridge. They ignore the phone while they sync, so use PC Sync for those.");
            ui.label(small("To add the lights again, remove the PC Light Sync bridge in the Home app first."));
        } else if pairing.qr.is_empty() {
            ui.spinner();
        } else {
            ui.label("Scan this with the iPhone's camera. The phone has to be on the same Wi-Fi.");
            self.show_qr(ui, &pairing.qr);
            ui.label(format!("Or type this code in the Home app: {}", pairing.code));
            ui.label(small("If the phone says the accessory isn't certified, tap Add Anyway. If it says the code is wrong, scan it once more."));
        }
    }

    fn about_page(&mut self, ui: &mut Ui) {
        if self.back(ui, "More settings") {
            return;
        }
        let mut starts = self.starts;
        if ui.checkbox(&mut starts, "Start with Windows").on_hover_text("Starts by the clock when you sign in, without opening this window.").changed() {
            match windows_session::start_with_windows(starts) {
                Ok(()) => self.starts = starts,
                Err(e) => {
                    crate::note!("Start with Windows couldn't be changed: {e:#}");
                    lock(&self.shared.updates).message = format!("Start with Windows couldn't be changed: {e:#}.");
                }
            }
        }
        let mut pause = self.shared.settings.borrow().pause_on_lock;
        if ui
            .checkbox(&mut pause, "Put the lights back while the PC is locked")
            .on_hover_text("They follow again when you unlock. Turn this off if you lock the PC while music plays.")
            .changed()
        {
            self.change(|s| s.pause_on_lock = pause);
        }
        heading(ui, "Updates");
        let updates = lock(&self.shared.updates).clone();
        ui.label(format!("This is version {}.", env!("CARGO_PKG_VERSION")));
        if !updates.message.is_empty() {
            ui.label(&updates.message);
        }
        ui.horizontal_wrapped(|ui| {
            if updates.busy {
                ui.spinner();
            } else if let Some(newer) = &updates.newer {
                if ui.button(format!("Install {newer} and restart")).clicked() {
                    update::in_window(&self.shared, update::install);
                }
            } else if ui.button("Look for an update").clicked() {
                update::check(&self.shared);
            }
            if !updates.busy && update::has_previous() && ui.button("Go back to the version before").on_hover_text("Your setup and settings are kept.").clicked() {
                update::in_window(&self.shared, update::undo);
            }
        });
        let mut look = self.shared.settings.borrow().look_for_updates;
        if ui.checkbox(&mut look, "Look for updates every 6 hours").changed() {
            self.change(|s| s.look_for_updates = look);
        }
        heading(ui, "Log");
        ui.label(small("Messages, errors and crashes. It holds no keys or codes."));
        let path = self.folder.join("log.txt");
        ui.horizontal(|ui| {
            if ui.button("Open the log").clicked() {
                let _ = std::process::Command::new("notepad.exe").arg(&path).spawn();
            }
            if ui.button("Refresh").clicked() {
                self.log.clear();
            }
        });
        if self.log.is_empty() {
            self.log = crate::log::newest(&path, 60).unwrap_or_else(|e| format!("The log can't be read: {e}"));
        }
        egui::ScrollArea::vertical().id_salt("log").max_height(260.0).stick_to_bottom(true).show(ui, |ui| ui.label(small(&self.log)));
    }

    /// The room from above, with the screens and bulbs in their live colours. Both can be dragged to where they really are.
    fn room(&mut self, ui: &mut Ui) {
        self.room_controls(ui);
        let settings = self.shared.settings.borrow().clone();
        let area = ui.available_rect_before_wrap().shrink2(vec2(28.0, 20.0));
        let view = View { turn: settings.turn % 4 };
        let [wide, deep] = view.size(settings.room);
        let foot = (area.width() / wide).min(area.height() / deep);
        let room = Rect::from_center_size(area.center(), vec2(wide, deep) * foot);
        let at = |place: Place| room.min + view.turned(place) * room.size();
        let bulbs = self.shared.bulbs();
        let tones = *self.shared.screen.borrow();
        let p = ui.painter().clone();
        p.rect_stroke(room, 2, Stroke::new(3.0, LINE), StrokeKind::Outside);
        // The window, on the right wall.
        let (from, to) = (at([1.0, 0.36]), at([1.0, 0.72]));
        let across = if (to - from).x.abs() > 1.0 { vec2(0.0, 3.0) } else { vec2(3.0, 0.0) };
        p.line_segment([from, to], Stroke::new(3.0, ROOM));
        for side in [across, -across] {
            p.line_segment([from + side, to + side], Stroke::new(1.5, LINE));
        }
        let label = |pos: Pos2, align: Align2, text: &str| p.text(pos, align, text, FontId::proportional(13.0), QUIET);
        let into = (at([0.5, 0.54]) - at([1.0, 0.54])).normalized();
        label(at([1.0, 0.54]) + into * if across.x > 0.0 { 34.0 } else { 14.0 }, Align2::CENTER_CENTER, "Window");

        // shortcut: every screen is drawn 2 feet wide, about a 27 inch one. Read the real size if someone's look wrong.
        // As a part of the room, like every place, so it turns with it.
        let size = vec2(2.0, 1.125) * (foot.max(36.0) / foot) / Vec2::from(settings.room);
        let around = |[x, y]: Place| Rect::from_center_size(pos2(x, y), size);
        let drawn = |r: Rect| Rect::from_two_pos(at(r.min.into()), at(r.max.into()));
        let names: Vec<_> = self.screens.iter().map(|d| d.name.as_str()).collect();
        let places: Vec<_> = names.iter().enumerate().map(|(i, name)| settings.screen_place(name, i, names.len())).collect();
        let all = !names.contains(&settings.screen.as_str());
        let used: Vec<_> = settings.left_to_right(&names).into_iter().filter(|i| all || names[*i] == settings.screen).collect();
        let standing = places.iter().fold(Rect::NOTHING, |r, place| r.union(around(*place)));
        if !places.is_empty() {
            let you = at([standing.center().x, standing.bottom()]) + (at([0.0, 1.0]) - at([0.0, 0.0])).normalized() * 56.0;
            p.circle_stroke(you, 15.0, Stroke::new(1.5, LINE));
            label(you + vec2(0.0, 27.0), Align2::CENTER_CENTER, "You");
        }
        let mut moved = None;
        for (i, name) in names.iter().enumerate() {
            let whole = around(places[i]);
            let one = drawn(whole);
            p.rect_filled(one, 2, ROOM);
            let part = |x0: f32, y0: f32, x1: f32, y1: f32, zone: Zone| {
                let part = Rect::from_min_max(whole.min + vec2(x0, y0) * whole.size(), whole.min + vec2(x1, y1) * whole.size());
                p.rect_filled(drawn(part), 0, paint(tones[zone as usize]));
            };
            if used.first() == Some(&i) {
                part(0.0, 0.0, 0.28, 1.0, Zone::Left);
            }
            if used.contains(&i) {
                part(0.3, 0.0, 0.7, 1.0, Zone::Middle);
            }
            if used.last() == Some(&i) {
                part(0.72, 0.0, 1.0, 0.32, Zone::RightTop);
                part(0.72, 0.34, 1.0, 0.66, Zone::RightMiddle);
                part(0.72, 0.68, 1.0, 1.0, Zone::RightBottom);
            }
            let spot = ui.interact(one, ui.scope_id().with(("screen", name)), Sense::click_and_drag());
            spot.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{name} in the room")));
            let lit = spot.has_focus() || spot.hovered() || spot.dragged();
            p.rect_stroke(one, 2, if lit { Stroke::new(2.0, AMBER) } else { Stroke::new(1.5, LINE) }, StrokeKind::Outside);
            label(one.center_bottom() + vec2(0.0, 11.0), Align2::CENTER_CENTER, name);
            if let Some(place) = drag(ui, &spot, places[i], room, view) {
                moved = Some((name.to_string(), place));
            }
            spot.on_hover_cursor(egui::CursorIcon::Grab)
                .on_hover_text(if used.contains(&i) { "Drag it to where it stands. The order from left to right decides which bulbs follow it." } else { "Not used. Drag it to where it stands." });
        }
        if let Some((name, place)) = moved {
            self.change(|s| {
                s.screens.insert(name, place);
            });
        }

        let usual = |zone: Zone| match zone {
            Zone::RightTop => [0.94, 0.1],
            Zone::RightMiddle => [0.94, 0.26],
            Zone::RightBottom => [0.94, 0.8],
            Zone::Middle => [0.5, 0.06],
            Zone::Left => [0.06, 0.94],
        };
        // Only the screens in use decide what is left and right of them.
        let span = used.iter().fold(Rect::NOTHING, |r, i| r.union(around(places[*i])));
        let side = |[x, _]: Place| (x > span.right()) as i8 - (x < span.left()) as i8;
        let mut taken = [0.0f32; 5];
        for bulb in &bulbs {
            let mine = settings.bulb(&bulb.id);
            let zone = mine.zone.unwrap_or(bulb.zone);
            let place = mine.place.unwrap_or_else(|| {
                // From setup, so a bulb doesn't jump on the map when something else is chosen for it to follow.
                let [x, y] = usual(bulb.zone);
                let step = taken[bulb.zone as usize] * 0.08;
                taken[bulb.zone as usize] += 1.0;
                [if x > 0.6 { x - step } else { x + step }, y]
            });
            let pos = at(place);
            let spot = ui.interact(Rect::from_center_size(pos, Vec2::splat(44.0)), ui.scope_id().with(&bulb.id), Sense::click_and_drag());
            let picked = self.selected.as_deref() == Some(&bulb.id);
            spot.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, picked, format!("{} in the room", bulb.name)));
            if let Some(tone) = bulb.shown {
                // The light a bulb gives off, which is what this drawing is for.
                for (radius, strength) in [(58.0, 0.10), (40.0, 0.16)] {
                    p.circle_filled(pos, radius, paint(tone).gamma_multiply(strength));
                }
            }
            p.circle(pos, 13.0, bulb.shown.map_or(ROOM, paint), Stroke::new(1.5, LINE));
            if picked || spot.has_focus() || spot.hovered() || spot.dragged() {
                p.circle_stroke(pos, 19.0, Stroke::new(2.0, AMBER));
            }
            if spot.drag_started() {
                self.held = Some((zone, side(place)));
            } else if spot.drag_stopped() {
                self.held = None;
            }
            if let Some(new) = drag(ui, &spot, place, room, view) {
                // Compared with the start of the drag, so passing over the middle on the way doesn't count.
                let (from, before) = self.held.filter(|_| spot.dragged()).unwrap_or((zone, side(place)));
                let zone = follow_after_move(from, before, side(new));
                self.change(|s| {
                    let mine = s.bulbs.entry(bulb.id.clone()).or_default();
                    (mine.place, mine.zone) = (Some(new), Some(zone));
                });
            }
            let spot = spot.on_hover_cursor(egui::CursorIcon::Grab);
            if spot.on_hover_text(format!("{}\n{}\n{}\nDrag it to where it is.", bulb.name, zone_name(zone), bulb.status)).clicked() {
                self.selected = (!picked).then(|| bulb.id.clone());
                self.page = Page::Main;
            }
        }
        if bulbs.is_empty() {
            label(at([0.5, 0.8]), Align2::CENTER_CENTER, "Your bulbs show up here after setup.");
        }
    }

    fn room_controls(&mut self, ui: &mut Ui) {
        let old = self.shared.settings.borrow().room;
        let mut new = old;
        Frame::new().inner_margin(Margin { left: 28, right: 28, top: 16, bottom: 0 }).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (value, name) in new.iter_mut().zip(["Room width", "Room depth"]) {
                    let label = ui.label(name);
                    ui.add(egui::DragValue::new(value).range(5.0..=40.0).speed(0.05).max_decimals(1).suffix(" ft")).labelled_by(label.id);
                }
                ui.label(small(format!("{:.0} sq ft", new[0] * new[1])));
                if ui.button("Rotate").on_hover_text("Turns the drawing a quarter, to see the room from another side. The lights don't change.").clicked() {
                    self.change(|s| s.turn = (s.turn + 1) % 4);
                }
                if ui.button("Reset places").on_hover_text("Puts the screens and bulbs back where they were drawn at first. What each bulb follows stays.").clicked() {
                    self.change(|s| {
                        s.screens.clear();
                        s.bulbs.values_mut().for_each(|b| b.place = None);
                    });
                }
            });
            ui.label(small("Drag the screens and bulbs to where they are. A bulb moved to another side of the screens follows that side."));
        });
        if new != old {
            self.change(|s| s.room = new);
        }
    }
}

/// The room as it is drawn: turned clockwise by quarters.
#[derive(Clone, Copy)]
struct View {
    turn: u8,
}

impl View {
    fn size(self, [wide, deep]: [f32; 2]) -> [f32; 2] {
        if self.turn % 2 == 0 { [wide, deep] } else { [deep, wide] }
    }

    fn turned(self, [x, y]: Place) -> Vec2 {
        (0..self.turn).fold(vec2(x, y), |v, _| vec2(1.0 - v.y, v.x))
    }

    /// A movement in the drawing, as a movement in the room.
    fn back(self, by: Vec2) -> Vec2 {
        (0..self.turn).fold(by, |v, _| vec2(v.y, -v.x))
    }
}

/// The new place of something moved with the mouse, or with the arrow keys while it has the focus.
fn drag(ui: &Ui, spot: &egui::Response, [x, y]: Place, room: Rect, view: View) -> Option<Place> {
    let mut by = spot.drag_delta() / room.size();
    if spot.has_focus() {
        let arrows = egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() };
        ui.memory_mut(|m| m.set_focus_lock_filter(spot.id, arrows));
        ui.input(|i| {
            for (key, step) in [(Key::ArrowLeft, vec2(-0.01, 0.0)), (Key::ArrowRight, vec2(0.01, 0.0)), (Key::ArrowUp, vec2(0.0, -0.01)), (Key::ArrowDown, vec2(0.0, 0.01))] {
                by += step * i.num_presses(key) as f32;
            }
        });
    }
    let by = view.back(by);
    (by != Vec2::ZERO).then(|| [(x + by.x).clamp(0.02, 0.98), (y + by.y).clamp(0.02, 0.98)])
}

/// What a bulb follows after a move. Sides are -1 for left of the screens, 0 for between their edges and 1 for right.
fn follow_after_move(zone: Zone, before: i8, after: i8) -> Zone {
    match after {
        _ if before == after => zone,
        -1 => Zone::Left,
        0 => Zone::Middle,
        _ => Zone::RightMiddle,
    }
}

fn zone_box(ui: &mut Ui, id: &str, zone: &mut Zone) {
    egui::ComboBox::from_id_salt(id).selected_text(zone_name(*zone)).show_ui(ui, |ui| {
        for (z, name) in ZONES {
            ui.selectable_value(zone, z, name);
        }
    });
}

impl eframe::App for Window {
    /// Also runs while the window is hidden.
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        let asked = ASKED.swap(0, Ordering::Relaxed);
        if asked & QUIT != 0 {
            self.shared.quit(false);
        }
        if *self.shared.mode.borrow() == Mode::Quit {
            let since = *self.quitting.get_or_insert_with(Instant::now);
            if self.shared.finished.load(Ordering::Relaxed) || since.elapsed() > Duration::from_secs(12) {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            ctx.request_repaint_after(Duration::from_millis(100));
        } else if ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            // Without the icon there would be no way back.
            ctx.send_viewport_cmd(if self._tray.is_some() { ViewportCommand::Visible(false) } else { ViewportCommand::Minimized(true) });
        } else if asked & SHOW != 0 {
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        if std::mem::take(&mut self.hide) {
            ui.send_viewport_cmd(ViewportCommand::Visible(false));
        }
        let focused = ui.input(|i| i.focused);
        if focused && !self.focused {
            self.screens = screen::list();
        }
        self.focused = focused;
        let room = self.shared.settings.borrow().show_room;
        let panel = |ui: &mut Ui, window: &mut Self| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    if window.quitting.is_some() {
                        ui.label("Putting the lights back...");
                        return;
                    }
                    match window.page {
                        Page::Main => window.main_page(ui),
                        Page::Lights => window.lights_page(ui),
                        Page::Home => window.home_page(ui),
                        Page::About => window.about_page(ui),
                    }
                });
            });
        };
        let frame = Frame::new().fill(PANEL).inner_margin(Margin::same(16));
        if room {
            egui::Panel::left("panel").exact_size(PANEL_WIDTH).resizable(false).frame(frame).show(ui, |ui| panel(ui, self));
            egui::CentralPanel::default().frame(Frame::new().fill(ROOM)).show(ui, |ui| self.room(ui));
        } else {
            egui::CentralPanel::default().frame(frame).show(ui, |ui| panel(ui, self));
        }
        ui.request_repaint_after(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bulb_only_changes_what_it_follows_when_it_changes_sides() {
        assert_eq!(follow_after_move(Zone::RightTop, 1, 1), Zone::RightTop);
        assert_eq!(follow_after_move(Zone::RightTop, 1, -1), Zone::Left);
        assert_eq!(follow_after_move(Zone::Left, -1, 0), Zone::Middle);
        assert_eq!(follow_after_move(Zone::Left, 0, 1), Zone::RightMiddle);
    }

    #[test]
    fn turning_the_room() {
        assert_eq!(View { turn: 1 }.turned([0.0, 0.0]), vec2(1.0, 0.0));
        for turn in 0..4 {
            let view = View { turn };
            let moved = view.turned([0.5, 0.7]) - view.turned([0.2, 0.3]);
            assert!((view.back(moved) - vec2(0.3, 0.4)).length() < 1e-5, "{turn}");
        }
    }

    /// Moves things in the real drawing with a pretend mouse and keyboard.
    #[tokio::test]
    async fn dragging_in_the_room() {
        let shared = Shared::new(Settings::default(), tokio::runtime::Handle::current());
        for (id, zone) in [("right", Zone::RightTop), ("left", Zone::Left)] {
            shared.add_bulb(Bulb { id: id.into(), name: id.into(), energizer: false, zone, shown: None, status: String::new() });
        }
        let screen = |name: &str| screen::Screen { name: name.into(), width: 1920, height: 1080 };
        let mut window = Window {
            shared: shared.clone(),
            folder: PathBuf::new(),
            page: Page::Main,
            selected: None,
            screens: vec![screen("A"), screen("B")],
            focused: true,
            held: None,
            user_code: String::new(),
            qr: None,
            paired: false,
            log: String::new(),
            starts: windows_session::starts_with_windows(),
            hide: false,
            quitting: None,
            _tray: None,
        };
        let ctx = egui::Context::default();
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>| {
            time += 0.05;
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(640.0, 760.0))), time: Some(time), events, ..Default::default() };
            let mut spots = Vec::new();
            let mut output = ctx.run_ui(input, |ui| {
                window.room(ui);
                let id = ui.scope_id();
                spots = [id.with(("screen", &"A")), id.with(&"left".to_string()), id.with(&"right".to_string())]
                    .map(|id| ui.ctx().read_response(id).map(|r| r.rect.center()))
                    .to_vec();
            });
            output.textures_delta.clear();
            spots
        };
        frame(vec![]);
        let spots = frame(vec![]);
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let pull = |frame: &mut dyn FnMut(Vec<egui::Event>) -> Vec<Option<Pos2>>, from: Pos2, stops: &[Vec2]| {
            frame(vec![egui::Event::PointerMoved(from)]);
            frame(vec![button(from, true)]);
            for by in stops {
                for part in 1..=5 {
                    frame(vec![egui::Event::PointerMoved(from + *by * (part as f32 / 5.0))]);
                }
            }
            frame(vec![button(from + *stops.last().unwrap(), false)]);
            frame(vec![]);
        };
        let [a, left, right] = [spots[0].unwrap(), spots[1].unwrap(), spots[2].unwrap()];

        // Over the middle and back again: it keeps its part of the right edge.
        pull(&mut frame, right, &[vec2(-200.0, 40.0), vec2(0.0, 60.0)]);
        let mine = shared.settings.borrow().bulb("right");
        assert_eq!(mine.zone, Some(Zone::RightTop));
        assert!(mine.place.is_some_and(|[x, y]| (x - 0.94).abs() < 0.02 && y > 0.15), "{mine:?}");
        pull(&mut frame, left, &[vec2(250.0, -40.0)]);
        assert_eq!(shared.settings.borrow().bulb("left").zone, Some(Zone::Middle));
        pull(&mut frame, a, &[vec2(220.0, 0.0)]);
        let settings = shared.settings.borrow().clone();
        assert_eq!(settings.left_to_right(&["A", "B"]), [1, 0], "{:?}", settings.screens);

        // With the room turned once, down in the drawing is right in the room.
        shared.settings.send_modify(|s| (s.turn, s.screens) = (1, Default::default()));
        frame(vec![]);
        let a = frame(vec![])[0].unwrap();
        pull(&mut frame, a, &[vec2(0.0, 220.0)]);
        let settings = shared.settings.borrow().clone();
        assert_eq!(settings.left_to_right(&["A", "B"]), [1, 0], "{:?}", settings.screens);
    }
}

//! The settings menu, opened and closed with Tab: the shadow settings on the
//! left, the engine's frame times in the middle, and the engine's log on the
//! right (what main.rs set it to show - the sensors, the scene, what it
//! loads - newest first, by system). Built from the engine's UI widgets
//! (card, dropdown, toggle, scrollable, text).
//!
//! The renderer holds the settings: a dropdown or toggle changes them there,
//! and `update` shows them back every frame, so the keys (1-7, F6, F7) and
//! the menu stay in step.
//!
//! The times come from `Frame::stats`, which needs measuring on
//! (`profile::set_enabled`, the "Measure" toggle): each second's average, in
//! ms per frame. CPU times are the engine's sections (`profile::scope`); GPU
//! times are its steps, timed with timestamp queries on some of the frames.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use pankarta_software::input::clipboard::set_clipboard;
use pankarta_software::prelude::*;
use pankarta_software::core::tooling::engine_log::{self, FrameStats};
use pankarta_software::core::tooling::profile;
use pankarta_software::ui::ui_node::UiNode;
use pankarta_software::ui::ui_transform::{Anchor, Orientation, PositionValue, SizeValue};
use pankarta_software::ui::widgets::{
    button, card, dropdown, scrollable, show_toast, text, toggle, ButtonStyle, CardStyle, DropdownStyle, ScrollableStyle, ToastStyle,
    ToggleStyle,
};
use pankarta_software::ui::{TextStyle, Weight};

use crate::scene::{ShadowChoice, SHADOW_BLUR, SHADOW_CASCADES, SHADOW_DISTANCE, SHADOW_FILTERS, SHADOW_NEAR, SHADOW_RESOLUTIONS, SHADOW_SOFTNESS};

/// The menu's node.
pub const MENU: &str = "settings_menu";

/// Whether it's open.
pub static MENU_OPEN: AtomicBool = AtomicBool::new(false);

/// Whether the times are listed biggest first - else in the order they run.
static BIGGEST_FIRST: AtomicBool = AtomicBool::new(false);

/// The sort button's text, for either order.
fn sort_label(biggest_first: bool) -> &'static str {
    if biggest_first { "Order: biggest first" } else { "Order: as they run" }
}

/// Lines the frame times have room for.
const TIME_LINES: usize = 100;

/// Lines the log has room for - the newest.
const LOG_LINES: usize = 150;

/// What the log can be narrowed to: everything, or one system's lines.
const LOG_SYSTEMS: [&str; 8] = ["All", "physics", "scene", "assets", "shaders", "origin", "input", "perf"];

/// Which of LOG_SYSTEMS the log shows.
static LOG_SYSTEM: AtomicUsize = AtomicUsize::new(0);

/// The dropdowns, in the order of ShadowChoice's settings (the keys 1-7).
const SETTINGS: [&str; 7] = ["Resolution", "Softness", "Blur", "Distance", "Maps", "Nearest map", "Filter"];

fn body() -> TextStyle {
    TextStyle::default().size(15.0)
}

fn heading() -> TextStyle {
    body().size(20.0).weight(Weight::BOLD)
}

fn muted() -> TextStyle {
    body().color(Color::Rgb(170, 170, 170))
}

/// Each setting's values, as the dropdowns show them.
fn options(setting: usize) -> Vec<String> {
    let meters = |value: f32| if value < 0.1 && value > 0.0 { format!("{:.1} cm", value * 100.0) } else { format!("{value} m") };
    match setting {
        0 => SHADOW_RESOLUTIONS.iter().map(|value| format!("{value} texels")).collect(),
        1 => SHADOW_SOFTNESS.iter().map(|value| format!("{value} texels")).collect(),
        2 => SHADOW_BLUR.iter().map(|&value| if value == 0.0 { "none".to_owned() } else { meters(value) }).collect(),
        3 => SHADOW_DISTANCE.iter().map(|&value| meters(value)).collect(),
        4 => SHADOW_CASCADES.iter().map(|value| value.to_string()).collect(),
        5 => SHADOW_NEAR.iter().map(|&value| meters(value)).collect(),
        _ => SHADOW_FILTERS.iter().map(|filter| format!("{filter:?}")).collect(),
    }
}

/// A line of the menu: `name` on the left, `widget` on the right.
fn row(name: &str, widget: UiNode) -> UiNode {
    UiNode::container()
        .set_orientation(Orientation::Horizontal)
        .set_child_anchor(Anchor::Start, Anchor::Center)
        .set_gap(12.0)
        .set_child("name", text(name, &body()).set_size(SizeValue::Pixels(170.0), SizeValue::Fit))
        .set_child("widget", widget)
}

/// A toggle that sets something on the renderer.
fn switch(on: bool, set: fn(&mut App, bool)) -> UiNode {
    toggle(on, &ToggleStyle::default()).on_toggle(move |_node, _scene, app, on| set(app, on))
}

/// The menu, closed: its layer over the HUD, keeping clicks from the world
/// while it's open.
pub fn menu_node(app: &App, choice: &ShadowChoice) -> Node {
    let shadows = app.environment.shadows();
    let mut settings = card(&CardStyle::default())
        .set_child("title", text("Shadows", &heading()))
        .set_child("enabled", row("Shadows", switch(shadows.enabled, |app, on| {
            let mut shadows = app.environment.shadows();
            shadows.enabled = on;
            app.environment.set_shadows(shadows);
        })));
    for (setting, name) in SETTINGS.iter().enumerate() {
        let options = options(setting);
        let options: Vec<&str> = options.iter().map(String::as_str).collect();
        let picker = dropdown(&options, choice.0[setting], &DropdownStyle::default().width(170.0))
            .on_select(move |_node, _scene, app, index| {
                let shadows = app.environment.shadows();
                let mut choice = ShadowChoice::of(&shadows);
                choice.0[setting] = index;
                app.environment.set_shadows(choice.shadows(shadows));
            });
        settings = settings.set_child(format!("setting{setting}"), row(name, picker));
    }
    settings = settings
        .set_child("on_transparent", row("On see-through", switch(shadows.on_transparent, |app, on| {
            let mut shadows = app.environment.shadows();
            shadows.on_transparent = on;
            app.environment.set_shadows(shadows);
        })))
        .set_child("cascade_tint", row("Tint by map", switch(app.environment.debug.shadow_cascades, |app, on| {
            app.environment.debug.shadow_cascades = on;
        })))
        .set_child("note", text("Keys 1-7, F6 and F7 change these too.", &muted()));

    let mut lines = scrollable(&ScrollableStyle::default().size(SizeValue::Pixels(460.0), SizeValue::Pixels(520.0)).gap(2.0));
    for line in 0..TIME_LINES {
        lines = lines.set_child(format!("line{line}"), text("", &body()).set_size(SizeValue::Pixels(430.0), SizeValue::Fit));
    }
    let times = card(&CardStyle::default())
        .set_child("title", text("Frame times", &heading()))
        .set_child("measure", row("Measure", switch(profile::is_enabled(), |_app, on| profile::set_enabled(on))))
        .set_child("actions", UiNode::container()
            .set_orientation(Orientation::Horizontal)
            .set_gap(10.0)
            .set_child("sort", button(sort_label(false), &ButtonStyle::default().width(200.0))
                .on_click(|_node, _scene, _app| {
                    BIGGEST_FIRST.fetch_xor(true, Ordering::Relaxed);
                }))
            .set_child("copy", button("Copy all", &ButtonStyle::default().width(120.0))
                .on_click(|_node, _scene, app| {
                    let lines = time_lines(app.frame.stats(), profile::is_enabled());
                    set_clipboard(&lines.join("\n"));
                    show_toast(app, "Frame times copied", &ToastStyle::info());
                })))
        .set_child("lines", lines);

    let mut log_list = scrollable(&ScrollableStyle::default().size(SizeValue::Pixels(560.0), SizeValue::Pixels(520.0)).gap(2.0));
    for line in 0..LOG_LINES {
        log_list = log_list.set_child(format!("line{line}"), text("", &body()).set_size(SizeValue::Pixels(530.0), SizeValue::Fit));
    }
    let log = card(&CardStyle::default())
        .set_child("title", text("Log", &heading()))
        .set_child("system", row("Show", dropdown(&LOG_SYSTEMS, 0, &DropdownStyle::default().width(170.0))
            .on_select(|_node, _scene, _app, index| LOG_SYSTEM.store(index, Ordering::Relaxed))))
        .set_child("actions", UiNode::container()
            .set_orientation(Orientation::Horizontal)
            .set_gap(10.0)
            .set_child("clear", button("Clear", &ButtonStyle::default().width(120.0))
                .on_click(|_node, _scene, _app| engine_log::clear_recent()))
            .set_child("copy", button("Copy all", &ButtonStyle::default().width(120.0))
                .on_click(|_node, _scene, app| {
                    let mut lines = log_lines();
                    lines.reverse();
                    set_clipboard(&lines.join("\n"));
                    show_toast(app, "Log copied", &ToastStyle::info());
                })))
        .set_child("lines", log_list);

    let root = UiNode::container()
        .set_position(PositionValue::Center(0.0), PositionValue::Center(0.0))
        .set_orientation(Orientation::Horizontal)
        .set_child_anchor(Anchor::Start, Anchor::Start)
        .set_gap(24.0)
        .set_child("settings", settings)
        .set_child("times", times)
        .set_child("log", log);
    Node::new(MENU).with_property(UiLayer::new(root).z_index(50).blocks_input(true).visible(false))
}

/// Opens the menu if it's closed, closes it if it's open - freeing the mouse
/// to use it, and taking it back after.
pub fn toggle_menu(scene: &mut Scene, app: &mut App) {
    let Some(layer) = scene.get_node_mut(MENU).and_then(|node| node.get_property_mut::<UiLayer>()) else { return };
    let open = !layer.is_visible();
    layer.set_visible(open);
    MENU_OPEN.store(open, Ordering::Relaxed);
    // So a click on it doesn't take the mouse back for looking around.
    crate::player::MOUSE_FOR_MENU.store(open, Ordering::Relaxed);
    app.window.set_cursor_locked(!open);
}

/// Every frame while it's open: the renderer's settings into the widgets,
/// and the last second's times.
pub fn update_menu(scene: &mut Scene, app: &App, choice: &ShadowChoice) {
    let Some(layer) = scene.get_node_mut(MENU).and_then(|node| node.get_property_mut::<UiLayer>()) else { return };
    if !layer.is_visible() {
        return;
    }
    let shadows = app.environment.shadows();
    for (path, on) in [
        ("settings/enabled/widget", shadows.enabled),
        ("settings/on_transparent/widget", shadows.on_transparent),
        ("settings/cascade_tint/widget", app.environment.debug.shadow_cascades),
        ("times/measure/widget", profile::is_enabled()),
    ] {
        if let Some(node) = layer.get_mut(path) {
            node.set_toggle_value(on);
        }
    }
    for setting in 0..SETTINGS.len() {
        if let Some(node) = layer.get_mut(&format!("settings/setting{setting}/widget")) {
            node.set_dropdown_selected(choice.0[setting]);
        }
    }
    if let Some(label) = layer.label_mut("times/actions/sort") {
        label.set_text(sort_label(BIGGEST_FIRST.load(Ordering::Relaxed)));
    }
    let lines = time_lines(app.frame.stats(), profile::is_enabled());
    for index in 0..TIME_LINES {
        if let Some(label) = layer.label_mut(&format!("times/lines/line{index}")) {
            label.set_text(lines.get(index).map_or("", String::as_str));
        }
    }
    if let Some(node) = layer.get_mut("log/system/widget") {
        node.set_dropdown_selected(LOG_SYSTEM.load(Ordering::Relaxed));
    }
    let lines = log_lines();
    for index in 0..LOG_LINES {
        if let Some(label) = layer.label_mut(&format!("log/lines/line{index}")) {
            label.set_text(lines.get(index).map_or("", String::as_str));
        }
    }
}

/// What the log shows: the engine log's last lines of the system picked,
/// newest first.
fn log_lines() -> Vec<String> {
    let system = LOG_SYSTEMS[LOG_SYSTEM.load(Ordering::Relaxed)];
    let lines: Vec<String> = engine_log::recent().iter().rev()
        .filter(|line| system == "All" || line.system == system)
        .take(LOG_LINES)
        .map(|line| format!("{:7.1}s  {:5}  {}  {}", line.seconds, line.level.as_str().to_lowercase(), line.system, line.text))
        .collect();
    if lines.is_empty() {
        return vec![if engine_log::written() == 0 { "Nothing logged yet - walk into a sensor." } else { "Nothing from this system yet." }.to_owned()];
    }
    lines
}

/// What the times list shows: the shadows' cost first, then every GPU step
/// and CPU section - each list biggest first while BIGGEST_FIRST is on.
fn time_lines(stats: Option<&FrameStats>, measuring: bool) -> Vec<String> {
    let Some(stats) = stats else {
        return vec![if measuring { "Measuring - the first second's times are on their way." } else { "Turn on Measure to see the times." }.to_owned()];
    };
    let ms = |time: f64| format!("{time:.3} ms");
    let find = |list: &[(String, f64)], name: &str| list.iter().find(|(step, _)| step == name).map(|(_, time)| *time);
    let mut lines = vec![
        format!("{:.0} fps, {} a frame", stats.fps, ms(stats.frame_ms)),
        String::new(),
        "SHADOWS".to_owned(),
        format!("  GPU, drawing the maps: {}", find(&stats.gpu_steps, "shadows").map_or("not timed here".to_owned(), ms)),
        format!("  CPU, recording them: {}", find(&stats.cpu_sections, "rec shadows").map_or("-".to_owned(), ms)),
        format!("  CPU, placing the maps: {}", find(&stats.cpu_sections, "lighting: shadow cascades").map_or("-".to_owned(), ms)),
        format!("  Maps drawn: {} of still things, {} with moving things", stats.still_shadow_maps, stats.restored_shadow_maps),
    ];
    // Shadow maps are only drawn again when something in them moved (or
    // the camera went far enough to move them): standing still with
    // nothing moving, the last ones are reused and cost nothing.
    if stats.still_shadow_maps == 0 && stats.restored_shadow_maps == 0 {
        lines.push("  (nothing moved this second: the maps were reused)".to_owned());
    }
    lines.extend([
        String::new(),
        "GPU STEPS".to_owned(),
    ]);
    if stats.gpu_steps.is_empty() {
        lines.push("  (this GPU can't time inside a frame)".to_owned());
    }
    let biggest_first = BIGGEST_FIRST.load(Ordering::Relaxed);
    let listed = |mut times: Vec<(&str, f64)>| {
        if biggest_first {
            times.sort_by(|a, b| b.1.total_cmp(&a.1));
        }
        times.into_iter().map(|(name, time)| format!("  {name}: {}", ms(time))).collect::<Vec<_>>()
    };
    lines.extend(listed(stats.gpu_steps.iter().map(|(name, time)| (name.as_str(), *time)).collect()));
    lines.push(String::new());
    lines.push("CPU".to_owned());
    let cpu = stats.cpu_systems.iter().map(|(name, time)| (*name, *time))
        .chain(stats.cpu_sections.iter().map(|(name, time)| (name.as_str(), *time)));
    lines.extend(listed(cpu.collect()));
    lines
}

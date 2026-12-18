//! modbump's look: deepslate greys, ore colours for status, Chakra Petch + IBM Plex Sans.

use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle,
};

// Deepslate
pub const SIDEBAR: Color32 = Color32::from_rgb(0x17, 0x1a, 0x1f);
pub const BG: Color32 = Color32::from_rgb(0x1e, 0x22, 0x28);
pub const SLOT: Color32 = Color32::from_rgb(0x15, 0x18, 0x1c);
pub const SURFACE: Color32 = Color32::from_rgb(0x27, 0x2c, 0x34);
pub const SURFACE_HI: Color32 = Color32::from_rgb(0x30, 0x36, 0x40);
pub const LINE: Color32 = Color32::from_rgb(0x33, 0x39, 0x43);
pub const TEXT: Color32 = Color32::from_rgb(0xe9, 0xe7, 0xe1);
pub const MUTED: Color32 = Color32::from_rgb(0x95, 0x9b, 0xa5);
pub const FAINT: Color32 = Color32::from_rgb(0x5f, 0x66, 0x71);

// Ores: only ever used to say something about a mod's status.
pub const EMERALD: Color32 = Color32::from_rgb(0x36, 0xc9, 0x7d);
pub const GOLD: Color32 = Color32::from_rgb(0xe4, 0xb3, 0x40);
pub const REDSTONE: Color32 = Color32::from_rgb(0xe2, 0x4d, 0x41);
pub const LAPIS: Color32 = Color32::from_rgb(0x52, 0x80, 0xe4);
/// Dark text on emerald buttons.
pub const ON_EMERALD: Color32 = Color32::from_rgb(0x0d, 0x26, 0x18);

pub fn display(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("display".into()))
}

pub fn medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("medium".into()))
}

pub fn strong(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("strong".into()))
}

pub fn body(size: f32) -> FontId {
    FontId::proportional(size)
}

pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let mut add = |name: &str, bytes: &'static [u8]| {
        fonts.font_data.insert(name.to_owned(), Arc::new(FontData::from_static(bytes)));
    };
    add("plex", include_bytes!("../assets/fonts/IBMPlexSans-Regular.ttf"));
    add("plex-medium", include_bytes!("../assets/fonts/IBMPlexSans-Medium.ttf"));
    add("plex-semibold", include_bytes!("../assets/fonts/IBMPlexSans-SemiBold.ttf"));
    add("chakra", include_bytes!("../assets/fonts/ChakraPetch-SemiBold.ttf"));
    // Keep egui's own fonts after ours for symbols Plex doesn't have.
    let fallback = fonts.families[&FontFamily::Proportional].clone();
    let family = |first: &str| {
        let mut v = vec![first.to_owned()];
        v.extend(fallback.iter().cloned());
        v
    };
    fonts.families.insert(FontFamily::Proportional, family("plex"));
    fonts.families.insert(FontFamily::Name("medium".into()), family("plex-medium"));
    fonts.families.insert(FontFamily::Name("strong".into()), family("plex-semibold"));
    fonts.families.insert(FontFamily::Name("display".into()), family("chakra"));
    ctx.set_fonts(fonts);

    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|s| {
        s.text_styles = [
            (TextStyle::Heading, display(24.0)),
            (TextStyle::Body, body(14.0)),
            (TextStyle::Button, medium(14.0)),
            (TextStyle::Small, body(12.0)),
            (TextStyle::Monospace, FontId::monospace(13.0)),
        ]
        .into();
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.spacing.button_padding = egui::vec2(14.0, 7.0);
        s.spacing.interact_size.y = 30.0;

        let v = &mut s.visuals;
        v.panel_fill = BG;
        v.window_fill = SURFACE;
        v.window_stroke = Stroke::new(1.0, LINE);
        v.extreme_bg_color = SLOT;
        v.faint_bg_color = SURFACE;
        v.override_text_color = None;
        v.selection.bg_fill = EMERALD.gamma_multiply(0.35);
        v.selection.stroke = Stroke::new(1.0, EMERALD);
        let r = CornerRadius::same(6);
        let w = &mut v.widgets;
        w.noninteractive.bg_fill = BG;
        w.noninteractive.weak_bg_fill = BG;
        w.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
        w.noninteractive.fg_stroke = Stroke::new(1.0, MUTED);
        w.noninteractive.corner_radius = r;
        for (state, fill, text) in [
            (&mut w.inactive, SURFACE, TEXT),
            (&mut w.hovered, SURFACE_HI, TEXT),
            (&mut w.active, SURFACE_HI, TEXT),
            (&mut w.open, SURFACE_HI, TEXT),
        ] {
            state.bg_fill = fill;
            state.weak_bg_fill = fill;
            state.bg_stroke = Stroke::NONE;
            state.fg_stroke = Stroke::new(1.0, text);
            state.corner_radius = r;
            state.expansion = 0.0;
        }
        w.hovered.bg_stroke = Stroke::new(1.0, LINE);
    });
}

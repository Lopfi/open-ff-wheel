//! Look and feel: fonts, dark/light palettes, `egui::Style`, and the colours
//! used by screens (status, plots).

use eframe::egui::{
    self, epaint::Shadow, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId,
    Margin, Stroke, TextStyle, Theme, Visuals,
};

/// Semibold UI font family (headings, big numbers, badges).
pub const SEMIBOLD: &str = "semibold";

/// Corner radius of cards and panels.
pub const CARD_RADIUS: u8 = 10;
/// Corner radius of buttons and inputs.
pub const WIDGET_RADIUS: u8 = 6;

/// Colours of one theme.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    /// Central panel background.
    pub bg: Color32,
    /// Navigation, header and log panel background.
    pub chrome: Color32,
    /// Card fill.
    pub card: Color32,
    /// Card / separator stroke.
    pub border: Color32,
    pub text: Color32,
    pub text_strong: Color32,
    pub text_weak: Color32,
    pub accent: Color32,
    pub ok: Color32,
    pub warn: Color32,
    pub danger: Color32,
    /// "Motor armed" (live torque output).
    pub armed: Color32,
    /// Background of plots and bar gauges.
    pub well: Color32,
    /// Plot series colours, in order.
    pub series: [Color32; 8],
}

const fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

impl Palette {
    pub const DARK: Palette = Palette {
        bg: hex(0x16191f),
        chrome: hex(0x111318),
        card: hex(0x1d2129),
        border: hex(0x2b313b),
        text: hex(0xd5dbe4),
        text_strong: hex(0xf3f5f8),
        text_weak: hex(0x8b94a3),
        accent: hex(0x5b9cf0),
        ok: hex(0x45b483),
        warn: hex(0xe2a63d),
        danger: hex(0xe5534b),
        armed: hex(0xf08a3c),
        well: hex(0x14171c),
        series: [
            hex(0x5b9cf0),
            hex(0xf08a3c),
            hex(0x45b4a8),
            hex(0xa685e8),
            hex(0xe8749b),
            hex(0xd8bb4a),
            hex(0x7cc26a),
            hex(0x9aa3b2),
        ],
    };

    pub const LIGHT: Palette = Palette {
        bg: hex(0xf4f5f7),
        chrome: hex(0xebedf1),
        card: hex(0xffffff),
        border: hex(0xdce0e6),
        text: hex(0x2a303b),
        text_strong: hex(0x0f131a),
        text_weak: hex(0x687182),
        accent: hex(0x2f6fdb),
        ok: hex(0x1f8f5a),
        warn: hex(0xb7791f),
        danger: hex(0xcf3b33),
        armed: hex(0xd4660f),
        well: hex(0xf1f3f6),
        series: [
            hex(0x2f6fdb),
            hex(0xd4660f),
            hex(0x178a7f),
            hex(0x7b55d0),
            hex(0xc5406f),
            hex(0xa88a10),
            hex(0x4b9a3a),
            hex(0x6b7382),
        ],
    };

    pub fn of(dark: bool) -> Palette {
        if dark {
            Self::DARK
        } else {
            Self::LIGHT
        }
    }
}

/// Palette of the theme `ui` is drawn with.
pub fn pal(ui: &egui::Ui) -> Palette {
    Palette::of(ui.visuals().dark_mode)
}

/// Install fonts and both themes. The theme preference itself (dark, light
/// or follow the system) is left alone; egui defaults to following the system.
pub fn install(ctx: &egui::Context) {
    ctx.set_fonts(fonts());
    for theme in [Theme::Dark, Theme::Light] {
        ctx.set_style_of(theme, style(theme));
    }
}

fn fonts() -> FontDefinitions {
    let mut f = FontDefinitions::default();
    f.font_data.insert(
        "inter".into(),
        FontData::from_static(include_bytes!("../../assets/fonts/Inter-Regular.ttf")).into(),
    );
    f.font_data.insert(
        "inter-semibold".into(),
        FontData::from_static(include_bytes!("../../assets/fonts/Inter-SemiBold.ttf")).into(),
    );
    // Inter first; egui's default fonts stay as fallbacks (symbols, emoji).
    f.families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, "inter".into());
    let mut semibold = f
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    semibold[0] = "inter-semibold".into();
    f.families
        .insert(FontFamily::Name(SEMIBOLD.into()), semibold);
    // Phosphor icons as a proportional fallback (after Inter), so icons can
    // be mixed into any label.
    egui_phosphor::add_to_fonts(&mut f, egui_phosphor::Variant::Regular);
    if let Some(sb) = f.families.get_mut(&FontFamily::Name(SEMIBOLD.into())) {
        sb.insert(1, "phosphor".into());
    }
    f
}

fn style(theme: Theme) -> egui::Style {
    let dark = theme == Theme::Dark;
    let p = Palette::of(dark);
    let mut s = egui::Style {
        visuals: visuals(dark, &p),
        ..Default::default()
    };
    s.text_styles = [
        (
            TextStyle::Heading,
            FontId::new(21.0, FontFamily::Name(SEMIBOLD.into())),
        ),
        (TextStyle::Body, FontId::proportional(14.0)),
        (TextStyle::Button, FontId::proportional(14.0)),
        (TextStyle::Small, FontId::proportional(11.5)),
        (TextStyle::Monospace, FontId::monospace(13.0)),
    ]
    .into();
    let sp = &mut s.spacing;
    sp.item_spacing = egui::vec2(8.0, 7.0);
    sp.button_padding = egui::vec2(10.0, 5.0);
    sp.interact_size.y = 26.0;
    sp.window_margin = Margin::same(14);
    sp.menu_margin = Margin::same(8);
    sp.indent = 18.0;
    sp.slider_width = 180.0;
    sp.combo_width = 160.0;
    sp.tooltip_width = 420.0;
    s.url_in_tooltip = true;
    s
}

fn visuals(dark: bool, p: &Palette) -> Visuals {
    let mut v = if dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    let r = CornerRadius::same(WIDGET_RADIUS);
    let (inactive, hovered, active) = if dark {
        (hex(0x262b34), hex(0x2f3541), hex(0x384050))
    } else {
        (hex(0xe8ebef), hex(0xdde1e7), hex(0xd0d6de))
    };
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = p.card;
    w.noninteractive.weak_bg_fill = p.card;
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    w.noninteractive.corner_radius = r;
    for (wv, fill, fg) in [
        (&mut w.inactive, inactive, p.text),
        (&mut w.hovered, hovered, p.text_strong),
        (&mut w.active, active, p.text_strong),
        (&mut w.open, inactive, p.text_strong),
    ] {
        wv.bg_fill = fill;
        wv.weak_bg_fill = fill;
        wv.fg_stroke = Stroke::new(1.0, fg);
        wv.corner_radius = r;
        wv.bg_stroke = Stroke::NONE;
        wv.expansion = 0.0;
    }
    w.hovered.bg_stroke = Stroke::new(1.0, p.accent.gamma_multiply(0.45));
    w.active.bg_stroke = Stroke::new(1.0, p.accent);
    v.selection.bg_fill = p.accent.gamma_multiply(if dark { 0.35 } else { 0.22 });
    v.selection.stroke = Stroke::new(1.0, p.accent);
    v.hyperlink_color = p.accent;
    v.panel_fill = p.bg;
    v.window_fill = p.card;
    v.window_stroke = Stroke::new(1.0, p.border);
    v.window_corner_radius = CornerRadius::same(CARD_RADIUS);
    v.menu_corner_radius = CornerRadius::same(8);
    let shadow = Shadow {
        offset: [0, 4],
        blur: 16,
        spread: 0,
        color: Color32::from_black_alpha(if dark { 90 } else { 28 }),
    };
    v.window_shadow = shadow;
    v.popup_shadow = shadow;
    v.faint_bg_color = if dark { hex(0x20252d) } else { hex(0xf6f7f9) };
    v.extreme_bg_color = p.well;
    v.text_edit_bg_color = Some(if dark { hex(0x13161b) } else { hex(0xffffff) });
    v.warn_fg_color = p.warn;
    v.error_fg_color = p.danger;
    v.override_text_color = None;
    v.weak_text_color = Some(p.text_weak);
    v.slider_trailing_fill = true;
    v.collapsing_header_frame = false;
    v.indent_has_left_vline = false;
    v
}

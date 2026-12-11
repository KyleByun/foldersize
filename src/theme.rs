//! Palette, egui style and system-font setup (CJK capable so Korean/Japanese/Chinese
//! folder names render instead of showing empty boxes).

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use egui::{Color32, FontFamily, FontId, Stroke, TextStyle, Visuals};

use crate::scan::CAT_COUNT;
use crate::settings::{self, Settings};

pub struct Palette {
    pub bg: Color32,
    pub panel: Color32,
    pub panel_alt: Color32,
    pub border: Color32,
    pub text: Color32,
    pub text_weak: Color32,
    pub bar: Color32,
    pub bar_track: Color32,
    pub accent: Color32,
    pub selection: Color32,
    pub hover: Color32,
    pub folder: Color32,
    pub file: Color32,
    pub drive_used: Color32,
    pub drive_free: Color32,
    pub drive_hot: Color32,
    pub scroll: Color32,
    pub scroll_hover: Color32,
    pub scroll_active: Color32,
    pub cat: [Color32; CAT_COUNT],
}

pub fn light() -> Palette {
    Palette {
        bg: Color32::from_rgb(0xF3, 0xF4, 0xF6),
        panel: Color32::from_rgb(0xFF, 0xFF, 0xFF),
        panel_alt: Color32::from_rgb(0xF7, 0xF8, 0xFA),
        border: Color32::from_rgb(0xDD, 0xE0, 0xE5),
        text: Color32::from_rgb(0x1F, 0x23, 0x28),
        text_weak: Color32::from_rgb(0x6B, 0x72, 0x80),
        bar: Color32::from_rgb(0xE4, 0xAF, 0x31),
        bar_track: Color32::from_rgb(0xE7, 0xE9, 0xED),
        accent: Color32::from_rgb(0x1A, 0x6F, 0xD6),
        selection: Color32::from_rgb(0xD8, 0xE8, 0xFB),
        hover: Color32::from_rgb(0xF1, 0xF3, 0xF6),
        folder: Color32::from_rgb(0xE0, 0xA9, 0x2E),
        file: Color32::from_rgb(0x9A, 0xA3, 0xAF),
        drive_used: Color32::from_rgb(0x4A, 0x86, 0xCE),
        drive_free: Color32::from_rgb(0xE9, 0xEC, 0xF1),
        drive_hot: Color32::from_rgb(0xD9, 0x53, 0x4F),
        scroll: Color32::from_rgb(0xC8, 0xCE, 0xD8),
        scroll_hover: Color32::from_rgb(0xAE, 0xB6, 0xC2),
        scroll_active: Color32::from_rgb(0x8F, 0x98, 0xA6),
        cat: [
            Color32::from_rgb(0x3B, 0x82, 0xF6), // Documents
            Color32::from_rgb(0x27, 0xAE, 0x60), // Images
            Color32::from_rgb(0x9B, 0x51, 0xE0), // Video
            Color32::from_rgb(0xF2, 0x99, 0x4A), // Audio
            Color32::from_rgb(0x00, 0xB8, 0xD4), // Code
            Color32::from_rgb(0xEB, 0x57, 0x57), // Archives
            Color32::from_rgb(0x6E, 0x77, 0x83), // System
            Color32::from_rgb(0x9A, 0xAF, 0xC9), // Other
        ],
    }
}

pub fn dark() -> Palette {
    Palette {
        bg: Color32::from_rgb(0x16, 0x18, 0x1C),
        panel: Color32::from_rgb(0x1E, 0x21, 0x26),
        panel_alt: Color32::from_rgb(0x24, 0x28, 0x2E),
        border: Color32::from_rgb(0x33, 0x38, 0x40),
        text: Color32::from_rgb(0xE7, 0xEA, 0xEE),
        text_weak: Color32::from_rgb(0x99, 0xA1, 0xAD),
        bar: Color32::from_rgb(0xD9, 0xA8, 0x3A),
        bar_track: Color32::from_rgb(0x33, 0x38, 0x40),
        accent: Color32::from_rgb(0x64, 0xA8, 0xF8),
        selection: Color32::from_rgb(0x2B, 0x3C, 0x55),
        hover: Color32::from_rgb(0x26, 0x2A, 0x31),
        folder: Color32::from_rgb(0xD3, 0x9F, 0x33),
        file: Color32::from_rgb(0x74, 0x7D, 0x89),
        drive_used: Color32::from_rgb(0x5C, 0x9B, 0xE8),
        drive_free: Color32::from_rgb(0x2C, 0x31, 0x39),
        drive_hot: Color32::from_rgb(0xE0, 0x6C, 0x60),
        scroll: Color32::from_rgb(0x45, 0x4C, 0x57),
        scroll_hover: Color32::from_rgb(0x58, 0x60, 0x6D),
        scroll_active: Color32::from_rgb(0x6C, 0x76, 0x83),
        cat: [
            Color32::from_rgb(0x5B, 0x9B, 0xF8),
            Color32::from_rgb(0x3D, 0xC2, 0x77),
            Color32::from_rgb(0xAF, 0x74, 0xEC),
            Color32::from_rgb(0xF5, 0xA9, 0x5E),
            Color32::from_rgb(0x22, 0xC7, 0xE0),
            Color32::from_rgb(0xEF, 0x6F, 0x6F),
            Color32::from_rgb(0x99, 0xA3, 0xB0),
            Color32::from_rgb(0x5E, 0x75, 0x92),
        ],
    }
}

/// Applies text sizes, spacing and colors to the context.
pub fn apply(ctx: &egui::Context, light_theme: bool) {
    let pal = if light_theme { light() } else { dark() };
    let mut style = (*ctx.style()).clone();

    let mut visuals = if light_theme {
        Visuals::light()
    } else {
        Visuals::dark()
    };
    visuals.panel_fill = pal.panel;
    visuals.window_fill = pal.panel;
    visuals.extreme_bg_color = pal.bg;
    visuals.faint_bg_color = pal.panel_alt;
    visuals.code_bg_color = pal.panel_alt;
    visuals.override_text_color = Some(pal.text);
    visuals.hyperlink_color = pal.accent;
    visuals.selection.bg_fill = pal.selection;
    visuals.selection.stroke = Stroke::new(1.0_f32, pal.accent);
    visuals.widgets.noninteractive.bg_fill = pal.panel;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, pal.border);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, pal.text);
    visuals.widgets.inactive.bg_fill = pal.scroll;
    visuals.widgets.inactive.weak_bg_fill = pal.panel_alt;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, pal.border);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, pal.text);
    visuals.widgets.hovered.bg_fill = pal.scroll_hover;
    visuals.widgets.hovered.weak_bg_fill = pal.hover;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, pal.border);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, pal.text);
    visuals.widgets.active.bg_fill = pal.scroll_active;
    visuals.widgets.active.weak_bg_fill = pal.selection;
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, pal.text);
    visuals.window_stroke = Stroke::new(1.0_f32, pal.border);
    style.visuals = visuals;

    style.text_styles = [
        (TextStyle::Small, FontId::proportional(12.0)),
        (TextStyle::Body, FontId::proportional(14.0)),
        (TextStyle::Button, FontId::proportional(14.0)),
        (TextStyle::Heading, FontId::proportional(17.0)),
        (TextStyle::Monospace, FontId::monospace(13.0)),
    ]
    .into();
    style.spacing.item_spacing = egui::vec2(8.0, 7.0);
    style.spacing.button_padding = egui::vec2(11.0, 6.0);
    // Floating scroll bars overlay the content, so rows keep the full width and the
    // column headers above them stay aligned.
    style.spacing.scroll = egui::style::ScrollStyle::floating();
    style.spacing.scroll.bar_width = 10.0;
    style.spacing.scroll.handle_min_length = 28.0;
    style.spacing.scroll.floating_allocated_width = 0.0;
    style.spacing.scroll.dormant_handle_opacity = 1.0;
    style.spacing.scroll.dormant_background_opacity = 0.0;
    style.spacing.interact_size.y = 24.0;

    ctx.set_style(style);
}

/// Registers the built-in font plus the user's chosen system fonts, one
/// [`FontFamily::Name`] per UI region, and reports which choices actually loaded.
pub fn install_fonts(ctx: &egui::Context, settings: &Settings) -> FontInstall {
    let mut fonts = egui::FontDefinitions::default();
    if let Some((name, bytes)) = load_cjk_font() {
        fonts
            .font_data
            .insert(name.clone(), Arc::new(egui::FontData::from_owned(bytes)));
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            fonts.families.entry(family).or_default().push(name.clone());
        }
    }
    let fallback = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();

    let mut install = FontInstall::default();
    // The same family can be picked for several regions; load and register it once.
    let mut loaded: Vec<(String, String)> = Vec::new();
    for (region, pref) in settings.regions() {
        let Some(family) = pref.family.as_deref() else {
            continue;
        };
        let key = match loaded.iter().find(|(name, _)| name == family) {
            Some((_, key)) => key.clone(),
            None => {
                let Some((bytes, index)) = load_face(family) else {
                    continue;
                };
                let key = format!("user-font-{}", loaded.len());
                let mut data = egui::FontData::from_owned(bytes);
                data.index = index;
                fonts.font_data.insert(key.clone(), Arc::new(data));
                loaded.push((family.to_owned(), key.clone()));
                key
            }
        };
        let mut order = vec![key];
        order.extend(fallback.iter().cloned());
        fonts
            .families
            .insert(FontFamily::Name(region.into()), order);
        install.set(region, true);
    }
    ctx.set_fonts(fonts);
    install
}

/// Font families for each region, honouring the loaded state from [`install_fonts`].
pub fn fonts(settings: &Settings, install: &FontInstall) -> Fonts {
    let mut fonts = Fonts {
        tree: RegionFont::new(FontFamily::Proportional, settings.tree_font.size),
        chart: RegionFont::new(FontFamily::Proportional, settings.chart_font.size),
        list: RegionFont::new(FontFamily::Proportional, settings.list_font.size),
    };
    for (region, pref) in settings.regions() {
        if pref.family.is_some() && install.ok(region) {
            let font = RegionFont::new(FontFamily::Name(region.into()), pref.size);
            match region {
                "tree" => fonts.tree = font,
                "chart" => fonts.chart = font,
                _ => fonts.list = font,
            }
        }
    }
    fonts
}

/// Names of the installed system font families, sorted, for the settings picker.
pub fn system_families() -> &'static [String] {
    static FAMILIES: OnceLock<Vec<String>> = OnceLock::new();
    FAMILIES.get_or_init(|| {
        let mut names: Vec<String> = database()
            .faces()
            .filter(|face| matches!(face.style, fontdb::Style::Normal))
            .filter_map(|face| face.families.first().map(|(name, _)| name.clone()))
            .collect();
        names.sort_by_key(|name| name.to_lowercase());
        names.dedup_by(|a, b| a.to_lowercase() == b.to_lowercase());
        names
    })
}

fn database() -> &'static fontdb::Database {
    static DB: OnceLock<fontdb::Database> = OnceLock::new();
    DB.get_or_init(|| {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        db
    })
}

fn load_face(family: &str) -> Option<(Vec<u8>, u32)> {
    let db = database();
    let query = fontdb::Query {
        families: &[fontdb::Family::Name(family)],
        weight: fontdb::Weight::NORMAL,
        stretch: fontdb::Stretch::Normal,
        style: fontdb::Style::Normal,
    };
    let id = db.query(&query)?;
    db.with_face_data(id, |data, index| (data.to_vec(), index))
}

/// A UI region with its own font family and body size.
pub struct RegionFont {
    pub family: FontFamily,
    pub size: f32,
}

impl RegionFont {
    fn new(family: FontFamily, size: f32) -> Self {
        Self {
            family,
            size: settings::clamp_size(size),
        }
    }

    /// Size of a font that the app used to draw at `base` px with 14 px body text.
    pub fn at(&self, base: f32) -> FontId {
        FontId::new(base * self.size / settings::FONT_DEFAULT, self.family.clone())
    }

    /// Height of a list row for this font, matching the original 24 px rows.
    pub fn row_height(&self) -> f32 {
        (self.size * 1.72).round().clamp(20.0, 48.0)
    }

    pub fn scale(&self) -> f32 {
        self.size / settings::FONT_DEFAULT
    }
}

pub struct Fonts {
    pub tree: RegionFont,
    pub chart: RegionFont,
    pub list: RegionFont,
}

impl Fonts {
    /// Region font by settings key: `"tree"`, `"chart"` or `"list"`.
    pub fn get(&self, region: &str) -> &RegionFont {
        match region {
            "tree" => &self.tree,
            "chart" => &self.chart,
            _ => &self.list,
        }
    }
}

/// Which region families were actually registered with the context.
#[derive(Default)]
pub struct FontInstall {
    tree: bool,
    chart: bool,
    list: bool,
}

impl FontInstall {
    fn set(&mut self, region: &str, value: bool) {
        match region {
            "tree" => self.tree = value,
            "chart" => self.chart = value,
            _ => self.list = value,
        }
    }

    fn ok(&self, region: &str) -> bool {
        match region {
            "tree" => self.tree,
            "chart" => self.chart,
            _ => self.list,
        }
    }
}

fn load_cjk_font() -> Option<(String, Vec<u8>)> {
    for path in candidate_font_paths() {
        if let Ok(bytes) = std::fs::read(&path) {
            if bytes.len() > 4096 {
                return Some(("system-cjk".to_owned(), bytes));
            }
        }
    }
    None
}

fn candidate_font_paths() -> Vec<PathBuf> {
    if let Some(custom) = std::env::var_os("FOLDERSIZE_FONT") {
        return vec![PathBuf::from(custom)];
    }

    let mut paths: Vec<PathBuf> = Vec::new();
    #[cfg(windows)]
    {
        let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".to_owned());
        for name in ["malgun.ttf", "malgunsl.ttf", "gulim.ttc", "batang.ttc"] {
            paths.push(PathBuf::from(format!("{windir}\\Fonts\\{name}")));
        }
    }
    #[cfg(target_os = "macos")]
    {
        for p in [
            "/System/Library/Fonts/Supplemental/AppleGothic.ttf",
            "/System/Library/Fonts/AppleSDGothicNeo.ttc",
            "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
            "/Library/Fonts/Arial Unicode.ttf",
        ] {
            paths.push(PathBuf::from(p));
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        for p in [
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/truetype/nanum/NanumGothic.ttf",
            "/usr/share/fonts/opentype/noto/NotoSansCJKkr-Regular.otf",
            "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
        ] {
            paths.push(PathBuf::from(p));
        }
    }
    paths
}

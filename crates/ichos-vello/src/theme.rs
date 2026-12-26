//! Themes: the colours, skin and type every widget draws with.
//!
//! A [`Theme`] is a [`Palette`] (colours), a [`Skin`] (how each kind of
//! control is drawn) and [`Typography`]. An editor starts with
//! [`VelloEditor::with_theme`](crate::VelloEditor::with_theme)'s theme (the
//! skeuomorphic skin on the slate palette by default); [`Ui::set_theme`]
//! changes it while the editor is open, and [`Ui::with_theme`] draws one
//! panel in another. Each widget can also override its own colours, such as
//! its accent.
//!
//! [`Ui::set_theme`]: crate::Ui::set_theme
//! [`Ui::with_theme`]: crate::Ui::with_theme

use crate::skin::{FlatSkin, SkeuoSkin, Skin};
use crate::text::{DEFAULT_FAMILY, TextStyle};
use ecolor::Color32;
use std::sync::Arc;

/// Every colour a skin needs. Skins never hard-code colours; they read them from here.
#[derive(Clone, Debug, PartialEq)]
pub struct Palette {
    /// Window / app background behind the chassis.
    pub background: Color32,
    /// The outer device body.
    pub chassis: Color32,
    /// Bevel highlight around the chassis.
    pub chassis_rim: Color32,
    /// Raised module "pods" (SUB 1, TONE …).
    pub module: Color32,
    /// Top-edge highlight of raised surfaces.
    pub highlight: Color32,
    /// Recessed wells (button sockets, fader slots).
    pub well: Color32,
    /// Knob cap base colour.
    pub knob: Color32,
    /// Analyser / screen background.
    pub screen: Color32,
    /// Screen grid lines.
    pub grid: Color32,
    /// Primary text.
    pub text: Color32,
    /// Secondary text (units, scale labels).
    pub text_dim: Color32,
    /// Drop-shadow colour.
    pub shadow: Color32,
    /// Default accent for value indicators and lit elements.
    pub accent: Color32,
    /// Named secondary accents, used by examples and multi-band displays.
    pub accents: [Color32; 4],
}

impl Palette {
    /// Dark slate palette modelled on the "Bassmaker" reference design.
    pub fn slate() -> Self {
        Self {
            background: Color32::from_rgb(58, 61, 74),
            chassis: Color32::from_rgb(41, 43, 52),
            chassis_rim: Color32::from_rgb(84, 88, 102),
            module: Color32::from_rgb(50, 53, 63),
            highlight: Color32::from_rgb(86, 90, 106),
            well: Color32::from_rgb(29, 30, 37),
            knob: Color32::from_rgb(52, 55, 66),
            screen: Color32::from_rgb(16, 17, 22),
            grid: Color32::from_rgb(40, 42, 52),
            text: Color32::from_rgb(214, 217, 228),
            text_dim: Color32::from_rgb(140, 145, 160),
            shadow: Color32::from_black_alpha(150),
            accent: Accent::BLUE,
            accents: [Accent::BLUE, Accent::ORANGE, Accent::VIOLET, Accent::PINK],
        }
    }

    /// Warm graphite with amber lighting — vintage hardware feel.
    pub fn amber() -> Self {
        Self {
            background: Color32::from_rgb(48, 44, 40),
            chassis: Color32::from_rgb(36, 33, 30),
            chassis_rim: Color32::from_rgb(92, 84, 74),
            module: Color32::from_rgb(52, 48, 43),
            highlight: Color32::from_rgb(98, 90, 80),
            well: Color32::from_rgb(26, 24, 22),
            knob: Color32::from_rgb(56, 52, 47),
            screen: Color32::from_rgb(18, 15, 12),
            grid: Color32::from_rgb(46, 40, 34),
            text: Color32::from_rgb(232, 222, 205),
            text_dim: Color32::from_rgb(160, 148, 130),
            shadow: Color32::from_black_alpha(160),
            accent: Accent::ORANGE,
            accents: [
                Accent::ORANGE,
                Color32::from_rgb(255, 210, 90),
                Accent::PINK,
                Color32::from_rgb(120, 220, 160),
            ],
        }
    }

    /// Neutral graphite with no colour cast — lets multi-coloured accents pop.
    pub fn graphite() -> Self {
        Self {
            background: Color32::from_rgb(24, 24, 26),
            chassis: Color32::from_rgb(40, 40, 43),
            chassis_rim: Color32::from_rgb(78, 78, 84),
            module: Color32::from_rgb(46, 46, 50),
            highlight: Color32::from_rgb(82, 82, 90),
            well: Color32::from_rgb(26, 26, 28),
            knob: Color32::from_rgb(44, 44, 48),
            screen: Color32::from_rgb(30, 30, 33),
            grid: Color32::from_rgb(46, 46, 52),
            text: Color32::from_rgb(222, 222, 228),
            text_dim: Color32::from_rgb(140, 140, 150),
            shadow: Color32::from_black_alpha(170),
            accent: Color32::from_rgb(80, 200, 200),
            accents: [
                Color32::from_rgb(80, 200, 200),
                Accent::ORANGE,
                Accent::VIOLET,
                Accent::PINK,
            ],
        }
    }

    /// Valve mastering console: brushed gunmetal, cream enamel lettering,
    /// amber incandescent lamps and brass trim. Made for [`Theme::vintage`].
    pub fn vintage() -> Self {
        Self {
            background: Color32::from_rgb(28, 29, 32),
            chassis: Color32::from_rgb(0x23, 0x25, 0x28),
            chassis_rim: Color32::from_rgb(96, 98, 103),
            module: Color32::from_rgb(43, 45, 49),
            highlight: Color32::from_rgb(112, 114, 119),
            well: Color32::from_rgb(0x18, 0x19, 0x1B),
            knob: Color32::from_rgb(0x18, 0x19, 0x1B),
            screen: Color32::from_rgb(24, 18, 12),
            grid: Color32::from_rgb(78, 58, 30),
            text: Color32::from_rgb(0xED, 0xE5, 0xD3),
            text_dim: Color32::from_rgb(166, 156, 136),
            shadow: Color32::from_black_alpha(170),
            accent: Color32::from_rgb(0xFF, 0x96, 0x00),
            accents: [
                Color32::from_rgb(0xFF, 0x96, 0x00),
                Color32::from_rgb(0xC6, 0x9F, 0x60),
                Color32::from_rgb(214, 86, 58),
                Color32::from_rgb(120, 168, 146),
            ],
        }
    }

    /// Deep-space instrument palette for the sci-fi skin: void navy, slate
    /// cards, cobalt guides, steel type and luminous cyan.
    pub fn scifi() -> Self {
        Self {
            background: Color32::from_rgb(0x0C, 0x14, 0x1D),
            chassis: Color32::from_rgb(0x0F, 0x19, 0x24),
            chassis_rim: Color32::from_rgb(0x2A, 0x3B, 0x4E),
            module: Color32::from_rgb(0x17, 0x25, 0x33),
            highlight: Color32::from_rgb(0x2F, 0x43, 0x57),
            well: Color32::from_rgb(0x0B, 0x14, 0x1E),
            knob: Color32::from_rgb(0x1E, 0x2D, 0x3E),
            screen: Color32::from_rgb(0x0A, 0x12, 0x1B),
            grid: Color32::from_rgb(0x1A, 0x33, 0x48),
            text: Color32::from_rgb(0xEC, 0xF6, 0xFE),
            text_dim: Color32::from_rgb(0x9B, 0xAA, 0xBC),
            shadow: Color32::from_black_alpha(190),
            accent: Color32::from_rgb(0x00, 0xE5, 0xFF),
            accents: [
                Color32::from_rgb(0x00, 0xE5, 0xFF),
                Color32::from_rgb(0x00, 0xFF, 0xCC),
                Color32::from_rgb(0x00, 0xA6, 0xFF),
                Color32::from_rgb(0x8A, 0x7D, 0xFF),
            ],
        }
    }

    /// Near-black brushed metal for the chroma-metallic skin: modules take their own
    /// colour from [`Module::tint`](crate::Module::tint).
    pub fn chroma_metallic() -> Self {
        Self {
            background: Color32::from_rgb(12, 13, 15),
            chassis: Color32::from_rgb(30, 32, 36),
            chassis_rim: Color32::from_rgb(52, 55, 61),
            module: Color32::from_rgb(34, 36, 41),
            highlight: Color32::from_rgb(70, 74, 82),
            well: Color32::from_rgb(13, 14, 17),
            knob: Color32::from_rgb(30, 32, 37),
            screen: Color32::from_rgb(6, 8, 8),
            grid: Color32::from_rgb(40, 44, 50),
            text: Color32::from_rgb(240, 241, 244),
            text_dim: Color32::from_rgb(160, 165, 174),
            shadow: Color32::from_black_alpha(200),
            accent: Color32::from_rgb(255, 138, 31),
            accents: [
                Color32::from_rgb(53, 224, 138),
                Color32::from_rgb(255, 138, 31),
                Color32::from_rgb(176, 92, 255),
                Color32::from_rgb(46, 139, 255),
            ],
        }
    }

    /// A field set: hammered olive paint, black bakelite, cream luminous paint
    /// and signal orange, with green phosphor screens.
    pub fn field_radio() -> Self {
        Self {
            background: Color32::from_rgb(0xC9, 0xBC, 0x93),
            chassis: Color32::from_rgb(0x7B, 0x82, 0x5F),
            chassis_rim: Color32::from_rgb(0xA5, 0xAD, 0x79),
            module: Color32::from_rgb(0x59, 0x60, 0x3B),
            highlight: Color32::from_rgb(0x98, 0xA0, 0x6C),
            well: Color32::from_rgb(0x17, 0x18, 0x0F),
            knob: Color32::from_rgb(0x2B, 0x2C, 0x25),
            screen: Color32::from_rgb(0x12, 0x35, 0x21),
            grid: Color32::from_rgb(0x28, 0x55, 0x37),
            text: Color32::from_rgb(0xF3, 0xEA, 0xD0),
            text_dim: Color32::from_rgb(0xC3, 0xC0, 0x9F),
            shadow: Color32::from_black_alpha(170),
            accent: Color32::from_rgb(0xFF, 0x6A, 0x1F),
            accents: [
                Color32::from_rgb(0x8D, 0xFF, 0x9A),
                Color32::from_rgb(0xFF, 0x6A, 0x1F),
                Color32::from_rgb(0xE9, 0xDF, 0xBE),
                Color32::from_rgb(0xFF, 0xA0, 0x5C),
            ],
        }
    }

    /// Winter glass: deep blue panes, pale ice and cold blue light, with
    /// violet and rose beside it.
    pub fn frost() -> Self {
        let ice = Color32::from_rgb(112, 218, 248);
        Self {
            background: Color32::from_rgb(12, 24, 35),
            chassis: Color32::from_rgb(27, 46, 62),
            chassis_rim: Color32::from_rgb(80, 118, 138),
            module: Color32::from_rgb(33, 56, 72),
            highlight: Color32::from_rgb(70, 110, 132),
            well: Color32::from_rgb(10, 24, 35),
            knob: Color32::from_rgb(150, 170, 182),
            screen: Color32::from_rgb(18, 36, 50),
            grid: Color32::from_rgb(42, 70, 87),
            text: Color32::from_rgb(232, 245, 252),
            text_dim: Color32::from_rgb(158, 190, 208),
            shadow: Color32::from_black_alpha(140),
            accent: ice,
            accents: [
                ice,
                Color32::from_rgb(196, 170, 255),
                Color32::from_rgb(255, 168, 206),
                Color32::from_rgb(150, 236, 214),
            ],
        }
    }

    /// Light "studio daylight" palette.
    pub fn daylight() -> Self {
        Self {
            background: Color32::from_rgb(214, 217, 224),
            chassis: Color32::from_rgb(226, 229, 235),
            chassis_rim: Color32::from_rgb(250, 251, 253),
            module: Color32::from_rgb(236, 238, 243),
            highlight: Color32::from_rgb(255, 255, 255),
            well: Color32::from_rgb(196, 200, 210),
            knob: Color32::from_rgb(240, 242, 246),
            screen: Color32::from_rgb(28, 30, 38),
            grid: Color32::from_rgb(52, 55, 66),
            text: Color32::from_rgb(52, 56, 68),
            text_dim: Color32::from_rgb(120, 126, 140),
            shadow: Color32::from_black_alpha(70),
            accent: Accent::BLUE,
            accents: [Accent::BLUE, Accent::ORANGE, Accent::VIOLET, Accent::PINK],
        }
    }

    /// Is this a light palette? Skins use it to tune highlight strength.
    pub fn is_light(&self) -> bool {
        is_light(self.chassis)
    }

    /// Text on a [`screen`](Self::screen): the palette's own text where the
    /// screens are as dark or light as the body, else a grey that reads on
    /// them (a light palette's screens are often dark).
    pub fn screen_text(&self) -> Color32 {
        match (is_light(self.screen), self.is_light()) {
            (a, b) if a == b => self.text,
            (true, _) => Color32::from_gray(40),
            (false, _) => Color32::from_gray(222),
        }
    }
}

fn is_light(c: Color32) -> bool {
    (c.r() as u32 + c.g() as u32 + c.b() as u32) > 3 * 128
}

impl Default for Palette {
    fn default() -> Self {
        Self::slate()
    }
}

/// Ready-made accent colours.
#[derive(Debug)]
pub struct Accent;

impl Accent {
    pub const BLUE: Color32 = Color32::from_rgb(104, 118, 255);
    pub const ORANGE: Color32 = Color32::from_rgb(255, 152, 54);
    pub const VIOLET: Color32 = Color32::from_rgb(164, 104, 255);
    pub const PINK: Color32 = Color32::from_rgb(236, 120, 226);
    pub const GREEN: Color32 = Color32::from_rgb(90, 220, 150);
    pub const RED: Color32 = Color32::from_rgb(255, 86, 86);
}

/// The fonts and sizes widgets use. Inter, built in, has every weight, so
/// headings are truly bold.
#[derive(Clone, Debug, PartialEq)]
pub struct Typography {
    /// The font family: [`DEFAULT_FAMILY`] (Inter) or one added with
    /// [`VelloEditor::with_font`](crate::VelloEditor::with_font).
    pub family: &'static str,
    /// Module titles ("SUB 1").
    pub heading_size: f32,
    pub heading_weight: f32,
    /// Small control labels ("ATTACK").
    pub label_size: f32,
    pub label_weight: f32,
    /// Scale labels ("-60", "+12").
    pub scale_size: f32,
    /// Readouts on displays and knob caps.
    pub value_weight: f32,
}

impl Default for Typography {
    fn default() -> Self {
        Self {
            family: DEFAULT_FAMILY,
            heading_size: 18.0,
            heading_weight: 650.0,
            label_size: 10.5,
            label_weight: 550.0,
            scale_size: 9.5,
            value_weight: 400.0,
        }
    }
}

impl Typography {
    /// A heading, `scale` times the heading size.
    pub fn heading(&self, scale: f32) -> TextStyle {
        TextStyle {
            size: self.heading_size * scale,
            weight: self.heading_weight,
            family: self.family,
            ..TextStyle::default()
        }
    }

    pub fn label(&self) -> TextStyle {
        TextStyle {
            size: self.label_size,
            weight: self.label_weight,
            family: self.family,
            ..TextStyle::default()
        }
    }

    pub fn scale(&self) -> TextStyle {
        TextStyle {
            size: self.scale_size,
            weight: self.label_weight,
            family: self.family,
            ..TextStyle::default()
        }
    }

    /// A readout of `size`.
    pub fn value(&self, size: f32) -> TextStyle {
        TextStyle {
            size,
            weight: self.value_weight,
            family: self.family,
            ..TextStyle::default()
        }
    }
}

/// Palette, skin and typography: everything about how widgets look.
#[derive(Clone)]
pub struct Theme {
    pub palette: Palette,
    pub skin: Arc<dyn Skin>,
    pub typography: Typography,
}

impl Default for Theme {
    /// The skeuomorphic skin on the slate palette.
    fn default() -> Self {
        Self::skeuomorphic()
    }
}

impl std::fmt::Debug for Theme {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Theme")
            .field("skin", &self.skin.name())
            .field("palette", &self.palette)
            .finish()
    }
}

impl Theme {
    /// The default skin: machined pods, sculpted knobs, glowing displays.
    pub fn skeuomorphic() -> Self {
        Self {
            palette: Palette::slate(),
            skin: Arc::new(SkeuoSkin::default()),
            typography: Typography::default(),
        }
    }

    /// The chroma-metallic skin: dark brushed metal, each module glowing in its tint.
    pub fn chroma_metallic() -> Self {
        Self {
            palette: Palette::chroma_metallic(),
            skin: Arc::new(crate::skin::ChromaMetallicSkin::default()),
            typography: Typography {
                heading_size: 19.0,
                heading_weight: 760.0,
                label_size: 11.5,
                label_weight: 600.0,
                ..Typography::default()
            },
        }
    }

    /// The field-radio skin on its palette: hammertone olive, riveted title
    /// plates, bakelite bar knobs over luminous scales, green phosphor.
    pub fn field_radio() -> Self {
        Self {
            palette: Palette::field_radio(),
            skin: Arc::new(crate::skin::FieldRadioSkin::default()),
            typography: Typography {
                heading_size: 14.0,
                heading_weight: 850.0,
                label_size: 11.5,
                label_weight: 650.0,
                ..Typography::default()
            },
        }
    }

    /// The valve-console skin on its palette: brushed gunmetal and walnut,
    /// bakelite knobs, chrome toggles, cream VU meters and amber lamps.
    pub fn vintage() -> Self {
        Self {
            palette: Palette::vintage(),
            skin: Arc::new(crate::skin::VintageSkin::default()),
            typography: Typography {
                heading_size: 15.0,
                heading_weight: 700.0,
                label_size: 11.5,
                label_weight: 650.0,
                ..Typography::default()
            },
        }
    }

    /// The sci-fi skin on its palette: navy glass panels, cobalt hairlines,
    /// cyan light.
    pub fn scifi() -> Self {
        Self {
            palette: Palette::scifi(),
            skin: Arc::new(crate::skin::SciFiSkin::default()),
            typography: Typography {
                heading_size: 15.0,
                ..Typography::default()
            },
        }
    }

    /// The frost skin on its palette: frosted glass panes with icicles,
    /// brushed metal knobs, crystal buttons and cold blue light.
    pub fn frost() -> Self {
        Self {
            palette: Palette::frost(),
            skin: Arc::new(crate::skin::FrostSkin::default()),
            typography: Typography {
                heading_size: 14.5,
                heading_weight: 600.0,
                label_size: 11.5,
                label_weight: 600.0,
                ..Typography::default()
            },
        }
    }

    /// A minimal flat skin.
    pub fn flat() -> Self {
        Self {
            palette: Palette::slate(),
            skin: Arc::new(FlatSkin),
            typography: Typography::default(),
        }
    }

    pub fn with_palette(mut self, palette: Palette) -> Self {
        self.palette = palette;
        self
    }

    pub fn with_skin(mut self, skin: impl Skin) -> Self {
        self.skin = Arc::new(skin);
        self
    }

    pub fn with_typography(mut self, typography: Typography) -> Self {
        self.typography = typography;
        self
    }

    /// egui's look to match this theme, for the overlay's menus, fields and
    /// tooltips.
    #[cfg(feature = "egui")]
    pub fn egui_visuals(&self) -> egui::Visuals {
        let p = &self.palette;
        let mut visuals = if p.is_light() {
            egui::Visuals::light()
        } else {
            egui::Visuals::dark()
        };
        visuals.panel_fill = p.background;
        visuals.window_fill = p.module;
        visuals.extreme_bg_color = p.well;
        visuals.faint_bg_color = p.chassis;
        visuals.selection.bg_fill = crate::paint::alpha(p.accent, 0.5);
        visuals.selection.stroke.color = p.accent;
        visuals.override_text_color = Some(p.text);
        visuals
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_text_reads_on_the_screen() {
        // dark body, dark screens: the palette's own text
        assert_eq!(Palette::slate().screen_text(), Palette::slate().text);
        // light body, dark screens: light text, not the body's dark text
        let day = Palette::daylight();
        assert!(!is_light(day.screen) && day.is_light());
        assert!(is_light(day.screen_text()));
    }
}

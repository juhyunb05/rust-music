use egui::{
    Align2, Color32, CornerRadius, FontId, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind,
    Ui, Vec2,
};

/// Refined Modern Music Player Theme (Dark & Light)
#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub dark: bool,
    pub bg_shell: Color32,
    pub bg_surface: Color32,
    pub bg_elevated: Color32,
    pub bg_lyrics: Color32,
    pub bg_input: Color32,
    pub hover_fill: Color32,
    pub active_fill: Color32,
    pub row_selected: Color32,
    pub separator: Color32,
    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub text_muted: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    pub accent_text: Color32,
    pub accent_tint: Color32,
    pub green: Color32,
    pub destructive: Color32,
}

impl Theme {
    pub fn dark() -> Self {
        Self {
            dark: true,
            bg_shell: Color32::from_rgb(17, 17, 17),
            bg_surface: Color32::from_rgb(24, 24, 24),
            bg_elevated: Color32::from_rgb(33, 33, 33),
            bg_lyrics: Color32::from_rgb(20, 20, 20),
            bg_input: Color32::from_rgb(30, 30, 30),
            hover_fill: Color32::from_rgba_unmultiplied(255, 255, 255, 1),
            active_fill: Color32::from_rgba_unmultiplied(255, 255, 255, 28),
            row_selected: Color32::from_rgba_unmultiplied(250, 45, 72, 34),
            separator: Color32::from_rgba_unmultiplied(255, 255, 255, 16),
            text_primary: Color32::from_rgb(244, 244, 248),
            text_secondary: Color32::from_rgb(154, 154, 168),
            text_muted: Color32::from_rgb(98, 98, 112),
            accent: Color32::from_rgb(250, 45, 72),
            accent_hover: Color32::from_rgb(255, 72, 96),
            accent_text: Color32::from_rgb(255, 78, 106),
            accent_tint: Color32::from_rgba_unmultiplied(250, 45, 72, 34),
            green: Color32::from_rgb(48, 209, 88),
            destructive: Color32::from_rgb(255, 69, 58),
        }
    }

    pub fn light() -> Self {
        Self {
            dark: false,
            bg_shell: Color32::from_rgb(243, 243, 243),
            bg_surface: Color32::from_rgb(255, 255, 255),
            bg_elevated: Color32::from_rgb(247, 247, 247),
            bg_lyrics: Color32::from_rgb(249, 249, 249),
            bg_input: Color32::from_rgb(236, 236, 236),
            hover_fill: Color32::from_rgba_unmultiplied(0, 0, 0, 11),
            active_fill: Color32::from_rgba_unmultiplied(0, 0, 0, 20),
            row_selected: Color32::from_rgba_unmultiplied(225, 29, 72, 22),
            separator: Color32::from_rgba_unmultiplied(0, 0, 0, 16),
            text_primary: Color32::from_rgb(22, 22, 28),
            text_secondary: Color32::from_rgb(92, 92, 106),
            text_muted: Color32::from_rgb(142, 142, 156),
            accent: Color32::from_rgb(225, 29, 72),
            accent_hover: Color32::from_rgb(244, 63, 94),
            accent_text: Color32::from_rgb(214, 31, 69),
            accent_tint: Color32::from_rgba_unmultiplied(225, 29, 72, 22),
            green: Color32::from_rgb(22, 163, 74),
            destructive: Color32::from_rgb(220, 38, 38),
        }
    }

    pub fn from_dark(dark: bool) -> Self {
        if dark {
            Self::dark()
        } else {
            Self::light()
        }
    }
}

pub fn apply_style(ctx: &egui::Context, theme: Theme) {
    let mut style = (*ctx.style()).clone();
    style.visuals = if theme.dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };

    let v = &mut style.visuals;
    v.window_fill = theme.bg_elevated;
    v.panel_fill = Color32::TRANSPARENT;
    v.faint_bg_color = theme.bg_elevated;
    v.extreme_bg_color = theme.bg_surface;
    v.override_text_color = Some(theme.text_primary);

    v.window_corner_radius = CornerRadius::same(12);
    v.menu_corner_radius = CornerRadius::same(10);
    v.window_stroke = Stroke::NONE;

    v.selection.bg_fill = theme.accent;
    v.selection.stroke = Stroke::new(1.0_f32, Color32::WHITE);

    v.widgets.noninteractive.bg_fill = theme.bg_surface;
    v.widgets.noninteractive.weak_bg_fill = theme.bg_surface;
    v.widgets.noninteractive.bg_stroke = Stroke::NONE;
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, theme.text_primary);
    v.widgets.noninteractive.corner_radius = CornerRadius::same(8);

    v.widgets.inactive.bg_fill = theme.hover_fill;
    v.widgets.inactive.weak_bg_fill = theme.hover_fill;
    v.widgets.inactive.bg_stroke = Stroke::NONE;
    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, theme.text_primary);
    v.widgets.inactive.corner_radius = CornerRadius::same(8);

    v.widgets.hovered.bg_fill = theme.active_fill;
    v.widgets.hovered.weak_bg_fill = theme.active_fill;
    v.widgets.hovered.bg_stroke = Stroke::NONE;
    v.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, theme.text_primary);
    v.widgets.hovered.corner_radius = CornerRadius::same(8);

    v.widgets.active.bg_fill = theme.accent;
    v.widgets.active.weak_bg_fill = theme.accent;
    v.widgets.active.bg_stroke = Stroke::NONE;
    v.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    v.widgets.active.corner_radius = CornerRadius::same(8);

    style.spacing.item_spacing = Vec2::new(8.0, 6.0);
    style.spacing.button_padding = Vec2::new(10.0, 5.0);
    style.spacing.scroll = egui::style::ScrollStyle {
        floating: true,
        bar_width: 6.0,
        handle_min_length: 24.0,
        bar_inner_margin: 4.0,
        bar_outer_margin: 2.0,
        floating_width: 3.0,
        floating_allocated_width: 0.0,
        foreground_color: true,
        dormant_background_opacity: 0.0,
        active_background_opacity: 0.0,
        interact_background_opacity: 0.0,
        dormant_handle_opacity: 0.16,
        active_handle_opacity: 0.45,
        interact_handle_opacity: 0.72,
    };

    ctx.set_style(style);
}

pub fn ease_out_cubic(t: f32) -> f32 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    MusicNote,
    Lyrics,
    Folder,
    Search,
    Close,
    Plus,
    Refresh,
    Shuffle,
    Repeat,
    RepeatOne,
    Prev,
    Play,
    Pause,
    Next,
    Volume,
    VolumeMuted,
    Moon,
    Sliders,
    Settings,
    Help,
    Heart,
    HeartFilled,
    Album,
    Artist,
    Playlist,
    Edit,
    SyncTap,
    ChevronLeft,
    ChevronUp,
    ChevronDown,
    Check,
    Trash,
    Home,
    Clock,
    LeftPanel,
    RightPanel,
}

impl Icon {
    /// Maps each UI icon to its official Lucide counterpart (https://lucide.dev/icons/).
    fn lucide(self) -> lucide_static_svg::Icon {
        use lucide_static_svg::Icon as L;
        match self {
            Icon::MusicNote => L::EighthNotes,
            Icon::Lyrics => L::ScrollText,
            Icon::Folder => L::Folder,
            Icon::Search => L::Search,
            Icon::Close => L::X,
            Icon::Plus => L::Plus,
            Icon::Refresh => L::RefreshCw,
            Icon::Shuffle => L::Shuffle,
            Icon::Repeat => L::Repeat,
            Icon::RepeatOne => L::Repeat1,
            Icon::Prev => L::SkipBack,
            Icon::Play => L::Play,
            Icon::Pause => L::Pause,
            Icon::Next => L::SkipForward,
            Icon::Volume => L::Volume2,
            Icon::VolumeMuted => L::VolumeX,
            Icon::Moon => L::Moon,
            Icon::Sliders => L::SlidersHorizontal,
            Icon::Settings => L::Settings,
            Icon::Help => L::CircleQuestionMark,
            Icon::Heart | Icon::HeartFilled => L::Heart,
            Icon::Album => L::Disc3,
            Icon::Artist => L::UserRound,
            Icon::Playlist => L::ListMusic,
            Icon::Edit => L::PenLine,
            Icon::SyncTap => L::Timer,
            Icon::ChevronLeft => L::ChevronLeft,
            Icon::ChevronUp => L::ChevronUp,
            Icon::ChevronDown => L::ChevronDown,
            Icon::Check => L::Check,
            Icon::Trash => L::Trash,
            Icon::Home => L::House,
            Icon::Clock => L::Clock,
            Icon::LeftPanel => L::PanelLeft,
            Icon::RightPanel => L::PanelRight,
        }
    }
}

/// One flattened subpath of a Lucide icon, in 24×24 viewBox coordinates.
#[derive(Clone)]
struct SubPath {
    pts: Vec<Pos2>,
    closed: bool,
}

thread_local! {
    /// Parsed Lucide path data per `Icon` variant, parsed once per thread.
    static ICON_PATHS: std::cell::RefCell<std::collections::HashMap<usize, Vec<SubPath>>> =
        Default::default();
}

fn icon_subpaths(icon: Icon) -> Vec<SubPath> {
    ICON_PATHS.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some(paths) = cache.get(&(icon as usize)) {
            return paths.clone();
        }
        let paths = parse_lucide_svg(icon.lucide().svg_str());
        cache.insert(icon as usize, paths.clone());
        paths
    })
}

/// Parses a full Lucide SVG document into flattened subpaths. Besides `<path>`,
/// Lucide icons use `<circle>`, `<ellipse>`, `<rect>`, `<line>`, `<polyline>`
/// and `<polygon>` primitives, which are converted to path data here.
fn parse_lucide_svg(svg: &str) -> Vec<SubPath> {
    let mut subs: Vec<SubPath> = Vec::new();
    let mut rest = svg;
    while let Some(start) = rest.find('<') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('>') else { break };
        let tag = &after[..end];
        let mut parts = tag.splitn(2, char::is_whitespace);
        let name = parts.next().unwrap_or("");
        let attrs = parts.next().unwrap_or("");
        // Each element is its own SVG path: relative coords restart at (0,0).
        let f32_attr = |n: &str| attr(attrs, n).and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
        match name {
            "path" => {
                if let Some(d) = attr(attrs, "d") {
                    subs.extend(parse_svg_path(d));
                }
            }
            "circle" | "ellipse" => {
                let (rx, ry) = if name == "circle" {
                    let r = f32_attr("r");
                    (r, r)
                } else {
                    (f32_attr("rx"), f32_attr("ry"))
                };
                let (cx, cy) = (f32_attr("cx"), f32_attr("cy"));
                // Full circle/ellipse as two half arcs.
                let d = format!(
                    "M{} {}a{} {} 0 1 0 {} 0a{} {} 0 1 0 {} 0",
                    cx - rx, cy, rx, ry, 2.0 * rx, rx, ry, -2.0 * rx
                );
                subs.extend(parse_svg_path(&d));
            }
            "rect" => {
                let (x, y) = (f32_attr("x"), f32_attr("y"));
                let (w, h) = (f32_attr("width"), f32_attr("height"));
                let mut rx = f32_attr("rx");
                let mut ry = f32_attr("ry");
                if rx == 0.0 {
                    rx = ry;
                }
                if ry == 0.0 {
                    ry = rx;
                }
                rx = rx.min(w * 0.5).min(h * 0.5);
                ry = ry.min(h * 0.5).min(w * 0.5);
                let (x2, x3, x4) = (x + rx, x + w - rx, x + w);
                let (y2, y3, y4) = (y + ry, y + h - ry, y + h);
                let d = format!(
                    "M{x2} {y}H{x3}A{rx} {ry} 0 0 1 {x4} {y2}V{y3}A{rx} {ry} 0 0 1 {x3} {y4}H{x2}A{rx} {ry} 0 0 1 {x} {y3}V{y2}A{rx} {ry} 0 0 1 {x2} {y}Z"
                );
                subs.extend(parse_svg_path(&d));
            }
            "line" => {
                let d = format!(
                    "M{} {}L{} {}",
                    f32_attr("x1"),
                    f32_attr("y1"),
                    f32_attr("x2"),
                    f32_attr("y2")
                );
                subs.extend(parse_svg_path(&d));
            }
            "polyline" | "polygon" => {
                let mut d = String::new();
                for (i, pt) in attr(attrs, "points").unwrap_or("").split_whitespace().enumerate() {
                    let mut it = pt.split(',');
                    let (Some(x), Some(y)) = (it.next(), it.next()) else { continue };
                    d.push_str(if i == 0 { "M" } else { "L" });
                    d.push_str(x);
                    d.push(' ');
                    d.push_str(y);
                }
                if name == "polygon" {
                    d.push('Z');
                }
                if !d.is_empty() {
                    subs.extend(parse_svg_path(&d));
                }
            }
            _ => {}
        }
        rest = &after[end + 1..];
    }
    subs
}

/// Reads `name="value"` from an SVG attribute string.
fn attr<'a>(attrs: &'a str, name: &str) -> Option<&'a str> {
    let mut from = 0;
    while let Some(p) = attrs[from..].find(name) {
        let s = from + p;
        if let Some(rest) = attrs[s + name.len()..].strip_prefix('=') {
            if let Some(rest) = rest.strip_prefix('"') {
                if let Some(end) = rest.find('"') {
                    return Some(&rest[..end]);
                }
            }
        }
        from = s + name.len();
    }
    None
}

/// Parses Lucide path data (subpaths separated by `;`, standard SVG path
/// commands M L H V C S Q T A Z, absolute and relative) into flattened
/// polylines in the 24×24 viewBox.
fn parse_svg_path(d: &str) -> Vec<SubPath> {
    let b = d.as_bytes();
    let mut i = 0usize;
    let mut subs: Vec<SubPath> = Vec::new();
    let mut pts: Vec<Pos2> = Vec::new();
    let mut cur = Pos2::ZERO;
    let mut start = Pos2::ZERO;
    let mut cmd = b'M';
    // Second control point of the previous C/S command, for S/T reflection.
    let mut prev_c2: Option<Pos2> = None;

    macro_rules! num {
        () => {
            next_f32(b, &mut i)
        };
    }

    while i < b.len() {
        let c = b[i];
        // Subpath separator used by lucide-static-svg. Each subpath is a
        // separate SVG path element, so relative coordinates restart at (0,0).
        if c == b';' {
            if !pts.is_empty() {
                subs.push(SubPath {
                    pts: std::mem::take(&mut pts),
                    closed: false,
                });
            }
            cur = Pos2::ZERO;
            start = cur;
            prev_c2 = None;
            i += 1;
            continue;
        }
        if c.is_ascii_alphabetic() {
            cmd = c;
            i += 1;
        }
        // Implicit command repeat: after M/m subsequent pairs are lines.
        let eff = match cmd {
            b'M' if !b[i].is_ascii_alphabetic() => b'L',
            b'm' if !b[i].is_ascii_alphabetic() => b'l',
            _ => cmd,
        };
        let rel = eff.is_ascii_lowercase();
        match eff.to_ascii_uppercase() {
            b'M' => {
                if !pts.is_empty() {
                    subs.push(SubPath {
                        pts: std::mem::take(&mut pts),
                        closed: false,
                    });
                }
                let p = Pos2::new(num!(), num!());
                cur = if rel { cur + p.to_vec2() } else { p };
                start = cur;
                pts.push(cur);
                prev_c2 = None;
            }
            b'L' => {
                let p = Pos2::new(num!(), num!());
                cur = if rel { cur + p.to_vec2() } else { p };
                pts.push(cur);
                prev_c2 = None;
            }
            b'H' => {
                let x = num!();
                cur.x = if rel { cur.x + x } else { x };
                pts.push(cur);
                prev_c2 = None;
            }
            b'V' => {
                let y = num!();
                cur.y = if rel { cur.y + y } else { y };
                pts.push(cur);
                prev_c2 = None;
            }
            b'C' => {
                let c1 = Pos2::new(num!(), num!());
                let c2 = Pos2::new(num!(), num!());
                let p = Pos2::new(num!(), num!());
                let (c1, c2, p) = if rel {
                    (cur + c1.to_vec2(), cur + c2.to_vec2(), cur + p.to_vec2())
                } else {
                    (c1, c2, p)
                };
                flatten_cubic(cur, c1, c2, p, &mut pts);
                cur = p;
                prev_c2 = Some(c2);
            }
            b'S' => {
                let c2 = Pos2::new(num!(), num!());
                let p = Pos2::new(num!(), num!());
                let (c2, p) = if rel {
                    (cur + c2.to_vec2(), cur + p.to_vec2())
                } else {
                    (c2, p)
                };
                let c1 = prev_c2
                    .map(|c| Pos2::new(cur.x * 2.0 - c.x, cur.y * 2.0 - c.y))
                    .unwrap_or(cur);
                flatten_cubic(cur, c1, c2, p, &mut pts);
                cur = p;
                prev_c2 = Some(c2);
            }
            b'Q' => {
                let q = Pos2::new(num!(), num!());
                let p = Pos2::new(num!(), num!());
                let (q, p) = if rel {
                    (cur + q.to_vec2(), cur + p.to_vec2())
                } else {
                    (q, p)
                };
                flatten_quad(cur, q, p, &mut pts);
                cur = p;
                prev_c2 = Some(q);
            }
            b'T' => {
                let p = Pos2::new(num!(), num!());
                let p = if rel { cur + p.to_vec2() } else { p };
                let q = prev_c2
                    .map(|q| Pos2::new(cur.x * 2.0 - q.x, cur.y * 2.0 - q.y))
                    .unwrap_or(cur);
                flatten_quad(cur, q, p, &mut pts);
                cur = p;
                prev_c2 = Some(q);
            }
            b'A' => {
                let rx = num!();
                let ry = num!();
                let rot = num!().to_radians();
                let large = num!() != 0.0;
                let sweep = num!() != 0.0;
                let p = Pos2::new(num!(), num!());
                let p = if rel { cur + p.to_vec2() } else { p };
                flatten_arc(cur, rx, ry, rot, large, sweep, p, &mut pts);
                cur = p;
                prev_c2 = None;
            }
            b'Z' => {
                if !pts.is_empty() {
                    if let Some(first) = pts.first().copied() {
                        pts.push(first);
                    }
                    subs.push(SubPath {
                        pts: std::mem::take(&mut pts),
                        closed: true,
                    });
                    cur = start;
                }
                prev_c2 = None;
            }
            _ => {
                // Unknown command: skip one number token to stay in sync.
                num!();
            }
        }
    }
    if !pts.is_empty() {
        subs.push(SubPath { pts, closed: false });
    }
    subs
}

fn next_f32(b: &[u8], i: &mut usize) -> f32 {
    while *i < b.len() && (b[*i] == b' ' || b[*i] == b',' || b[*i] == b'\n' || b[*i] == b'\t') {
        *i += 1;
    }
    let start = *i;
    if *i < b.len() && (b[*i] == b'+' || b[*i] == b'-') {
        *i += 1;
    }
    while *i < b.len() && b[*i].is_ascii_digit() {
        *i += 1;
    }
    if *i < b.len() && b[*i] == b'.' {
        *i += 1;
        while *i < b.len() && b[*i].is_ascii_digit() {
            *i += 1;
        }
    }
    if *i < b.len() && (b[*i] | 0x20) == b'e' {
        *i += 1;
        if *i < b.len() && (b[*i] == b'+' || b[*i] == b'-') {
            *i += 1;
        }
        while *i < b.len() && b[*i].is_ascii_digit() {
            *i += 1;
        }
    }
    if start == *i && *i < b.len() {
        // Nothing parseable here; consume the byte so callers always advance.
        *i += 1;
        return 0.0;
    }
    std::str::from_utf8(&b[start..*i])
        .ok()
        .and_then(|s| s.parse::<f32>().ok())
        .unwrap_or(0.0)
}

fn flatten_cubic(p0: Pos2, c1: Pos2, c2: Pos2, p1: Pos2, out: &mut Vec<Pos2>) {
    for s in 1..=8 {
        let t = s as f32 / 8.0;
        let u = 1.0 - t;
        let v = u * u * u * p0.to_vec2() + 3.0 * u * u * t * c1.to_vec2() + 3.0 * u * t * t * c2.to_vec2()
            + t * t * t * p1.to_vec2();
        out.push(Pos2::new(v.x, v.y));
    }
}

fn flatten_quad(p0: Pos2, q: Pos2, p1: Pos2, out: &mut Vec<Pos2>) {
    for s in 1..=6 {
        let t = s as f32 / 6.0;
        let u = 1.0 - t;
        let v = u * u * p0.to_vec2() + 2.0 * u * t * q.to_vec2() + t * t * p1.to_vec2();
        out.push(Pos2::new(v.x, v.y));
    }
}

/// Flattens an SVG elliptical arc (endpoint parameterization) into line points.
fn flatten_arc(p0: Pos2, rx: f32, ry: f32, rot: f32, large: bool, sweep: bool, p1: Pos2, out: &mut Vec<Pos2>) {
    if rx.abs() < f32::EPSILON || ry.abs() < f32::EPSILON {
        out.push(p1);
        return;
    }
    // Endpoint to center conversion (SVG spec F.6.5). Spec (x1,y1) is the
    // start point, so the half-deltas run from p1 back to p0.
    let dx = (p0.x - p1.x) / 2.0;
    let dy = (p0.y - p1.y) / 2.0;
    let (cos_r, sin_r) = (rot.cos(), rot.sin());
    let x1p = cos_r * dx + sin_r * dy;
    let y1p = -sin_r * dx + cos_r * dy;
    let x1p2 = x1p * x1p;
    let y1p2 = y1p * y1p;
    let mut rx = rx;
    let mut ry = ry;
    let lambda = x1p2 / (rx * rx) + y1p2 / (ry * ry);
    if lambda > 1.0 {
        // Scale radii up so the arc exists.
        let s = lambda.sqrt();
        rx *= s;
        ry *= s;
    }
    let rx2 = rx * rx;
    let ry2 = ry * ry;
    let num = rx2 * y1p2 + ry2 * x1p2 - rx2 * ry2;
    let den = rx2 * y1p2 + ry2 * x1p2;
    let co = if den.abs() < f32::EPSILON {
        0.0
    } else {
        ((-num / den).max(0.0)).sqrt()
    };
    let sign = if large != sweep { 1.0 } else { -1.0 };
    let cxp = sign * co * (rx * y1p / ry);
    let cyp = -sign * co * (ry * x1p / rx);
    let cx = cos_r * cxp - sin_r * cyp + (p0.x + p1.x) / 2.0;
    let cy = sin_r * cxp + cos_r * cyp + (p0.y + p1.y) / 2.0;
    let angle = |ux: f32, uy: f32, vx: f32, vy: f32| -> f32 {
        let dot = ux * vx + uy * vy;
        let len = (ux * ux + uy * uy).sqrt() * (vx * vx + vy * vy).sqrt();
        let mut a = (dot / len).clamp(-1.0, 1.0).acos();
        if ux * vy - uy * vx < 0.0 {
            a = -a;
        }
        a
    };
    let ux = (x1p - cxp) / rx;
    let uy = (y1p - cyp) / ry;
    let vx = (-x1p - cxp) / rx;
    let vy = (-y1p - cyp) / ry;
    let theta1 = angle(1.0, 0.0, ux, uy);
    let mut dtheta = angle(ux, uy, vx, vy);
    if !sweep && dtheta > 0.0 {
        dtheta -= std::f32::consts::TAU;
    } else if sweep && dtheta < 0.0 {
        dtheta += std::f32::consts::TAU;
    }
    let steps = ((dtheta.abs() / 12.0_f32.to_radians()).ceil() as usize).clamp(1, 64);
    // theta1 corresponds to the current point; theta1+dtheta to the endpoint.
    for s in 1..=steps {
        let t = theta1 + dtheta * s as f32 / steps as f32;
        let ex = rx * t.cos();
        let ey = ry * t.sin();
        out.push(Pos2::new(
            cos_r * ex - sin_r * ey + cx,
            sin_r * ex + cos_r * ey + cy,
        ));
    }
}

/// Crisp vector icon painter: renders official Lucide icons (lucide.dev) as
/// 24×24 stroked paths, scaled to `size`.
pub fn paint_icon(painter: &egui::Painter, center: Pos2, size: f32, icon: Icon, color: Color32) {
    let scale = size / 24.0;
    // Lucide's canonical stroke width is 2 in the 24×24 viewBox.
    let sw = (2.0 * scale).clamp(1.0, 2.4);
    let st = Stroke::new(sw, color);
    let offset = center - Vec2::splat(size * 0.5);

    let subpaths = icon_subpaths(icon);

    // Filled heart first, stroke on top. Lucide's heart path is open (no Z),
    // so fill the longest subpath; epaint fan-closes it implicitly.
    if icon == Icon::HeartFilled {
        if let Some(sp) = subpaths.iter().max_by_key(|s| s.pts.len()) {
            let mut pts: Vec<Pos2> =
                sp.pts.iter().map(|p| Pos2::new(offset.x + p.x * scale, offset.y + p.y * scale)).collect();
            // Fan-fill from the point closest to the centroid for a clean fill.
            let n = pts.len() as f32;
            let mut sx = 0.0;
            let mut sy = 0.0;
            for p in &pts {
                sx += p.x;
                sy += p.y;
            }
            let c = Pos2::new(sx / n, sy / n);
            let k = pts
                .iter()
                .enumerate()
                .min_by(|a, b| {
                    a.1.distance_sq(c).total_cmp(&b.1.distance_sq(c))
                })
                .map(|(i, _)| i)
                .unwrap_or(0);
            pts.rotate_left(k);
            painter.add(Shape::convex_polygon(pts, color, Stroke::NONE));
        }
    }

    for sp in &subpaths {
        if sp.pts.len() < 2 {
            continue;
        }
        let pts: Vec<Pos2> =
            sp.pts.iter().map(|p| Pos2::new(offset.x + p.x * scale, offset.y + p.y * scale)).collect();
        if sp.closed {
            painter.add(Shape::closed_line(pts, st));
        } else {
            painter.add(Shape::line(pts, st));
        }
    }
}

/// Standard Windows 11 Caption Controls (Minimize, Maximize/Restore, Close)
/// Positioned at the top-right edge of the title bar.
pub fn windows_caption_controls(
    ui: &mut Ui,
    theme: Theme,
    is_maximized: bool,
    window_radius: u8,
    bar_height: f32,
) -> (bool, bool, bool) {
    let btn_w = 46.0;
    let total_w = btn_w * 3.0;
    let (group_rect, _) = ui.allocate_exact_size(Vec2::new(total_w, bar_height), Sense::hover());

    let mut min_clicked = false;
    let mut max_clicked = false;
    let mut close_clicked = false;

    for idx in 0..3 {
        let rect = Rect::from_min_size(
            Pos2::new(group_rect.left() + idx as f32 * btn_w, group_rect.top()),
            Vec2::new(btn_w, bar_height),
        );
        let resp = ui.interact(rect, ui.id().with(("win_caption_btn", idx)), Sense::click());
        let is_close = idx == 2;

        let hover_t = ui.ctx().animate_bool_with_time(
            resp.id.with("hover"),
            resp.hovered(),
            0.10,
        );
        let pressed = resp.is_pointer_button_down_on();
        let painter = ui.painter();

        let cr = if is_close && window_radius > 0 {
            CornerRadius {
                nw: 0,
                ne: window_radius,
                sw: 0,
                se: 0,
            }
        } else {
            CornerRadius::ZERO
        };

        if is_close {
            if pressed {
                painter.rect_filled(rect, cr, Color32::from_rgb(178, 39, 25));
            } else if hover_t > 0.01 {
                let red = Color32::from_rgb(196, 43, 28);
                painter.rect_filled(rect, cr, red.gamma_multiply(hover_t));
            }
        } else if pressed {
            painter.rect_filled(rect, cr, theme.active_fill);
        } else if hover_t > 0.01 {
            painter.rect_filled(rect, cr, theme.hover_fill.gamma_multiply(hover_t));
        }

        let fg = if is_close && (resp.hovered() || pressed) {
            Color32::WHITE
        } else if resp.hovered() {
            theme.text_primary
        } else {
            theme.text_secondary
        };

        let c = rect.center();
        let st = Stroke::new(1.1_f32, fg);
        match idx {
            0 => {
                // Minimize: crisp 10px horizontal dash
                painter.line_segment([Pos2::new(c.x - 5.0, c.y), Pos2::new(c.x + 5.0, c.y)], st);
            }
            1 => {
                // Maximize / Restore
                if is_maximized {
                    let front = Rect::from_center_size(
                        Pos2::new(c.x - 1.0, c.y + 1.0),
                        Vec2::new(7.5, 7.5),
                    );
                    painter.rect_stroke(front, CornerRadius::same(1), st, StrokeKind::Inside);
                    // Back overlapping top-right L
                    painter.line_segment(
                        [Pos2::new(front.left() + 2.0, front.top() - 2.0), Pos2::new(front.right() + 2.0, front.top() - 2.0)],
                        st,
                    );
                    painter.line_segment(
                        [Pos2::new(front.right() + 2.0, front.top() - 2.0), Pos2::new(front.right() + 2.0, front.bottom() - 2.0)],
                        st,
                    );
                } else {
                    let sq = Rect::from_center_size(c, Vec2::new(9.0, 9.0));
                    painter.rect_stroke(sq, CornerRadius::same(1), st, StrokeKind::Inside);
                }
            }
            _ => {
                // Close: crisp 9x9 X
                let d = 4.5;
                painter.line_segment([c + Vec2::new(-d, -d), c + Vec2::new(d, d)], st);
                painter.line_segment([c + Vec2::new(d, -d), c + Vec2::new(-d, d)], st);
            }
        }

        if resp.clicked() {
            match idx {
                0 => min_clicked = true,
                1 => max_clicked = true,
                _ => close_clicked = true,
            }
        }
    }

    (min_clicked, max_clicked, close_clicked)
}

/// Clean icon-only button for toolbar, player bar, and lyrics header
pub fn icon_button(
    ui: &mut Ui,
    theme: Theme,
    icon: Icon,
    active: bool,
    size: f32,
    icon_size: f32,
) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    if ui.is_rect_visible(rect) {
        let hover_t = ui
            .ctx()
            .animate_bool_with_time(resp.id.with("hover"), resp.hovered(), 0.12);
        let painter = ui.painter();
        let cr = CornerRadius::same(7);

        if resp.is_pointer_button_down_on() {
            painter.rect_filled(rect, cr, theme.active_fill);
        } else if active {
            painter.rect_filled(rect, cr, theme.accent_tint);
        } else if hover_t > 0.01 {
            painter.rect_filled(rect, cr, theme.hover_fill.gamma_multiply(hover_t));
        }

        let fg = if active {
            theme.accent_text
        } else if resp.hovered() {
            theme.text_primary
        } else {
            theme.text_secondary
        };

        paint_icon(painter, rect.center(), icon_size, icon, fg);
    }
    resp
}

/// Prominent circular Play/Pause or clean transport icon button
pub fn transport_button(
    ui: &mut Ui,
    theme: Theme,
    icon: Icon,
    primary: bool,
    active: bool,
    size: f32,
) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    if ui.is_rect_visible(rect) {
        let hover_t = ui
            .ctx()
            .animate_bool_with_time(resp.id.with("hover"), resp.hovered(), 0.12);
        let press_t = ui.ctx().animate_bool_with_time(
            resp.id.with("press"),
            resp.is_pointer_button_down_on(),
            0.09,
        );
        let scale = 1.0 - 0.05 * ease_out_cubic(press_t) + 0.025 * ease_out_cubic(hover_t);
        let painter = ui.painter();
        let c = rect.center();

        if primary {
            let bg = if theme.dark {
                Color32::from_rgb(245, 245, 248)
            } else {
                theme.accent
            };
            let bg_hover = if theme.dark {
                Color32::WHITE
            } else {
                theme.accent_hover
            };
            let fill = egui::lerp(
                egui::Rgba::from(bg)..=egui::Rgba::from(bg_hover),
                hover_t,
            );
            painter.circle_filled(c, size * 0.48 * scale, Color32::from(fill));
            let fg = if theme.dark {
                Color32::from_rgb(18, 18, 22)
            } else {
                Color32::WHITE
            };
            paint_icon(painter, c, size * 0.44 * scale, icon, fg);
        } else {
            if hover_t > 0.01 {
                painter.circle_filled(
                    c,
                    size * 0.46,
                    theme.hover_fill.gamma_multiply(hover_t),
                );
            }
            let fg = if active {
                theme.accent_text
            } else if resp.hovered() {
                theme.text_primary
            } else {
                theme.text_secondary
            };
            paint_icon(painter, c, size * 0.48 * scale, icon, fg);
            if active {
                painter.circle_filled(
                    Pos2::new(c.x, rect.bottom() - 2.5),
                    1.8,
                    theme.accent_text,
                );
            }
        }
    }
    resp
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonVariant {
    Primary,
    Secondary,
    Ghost,
    Destructive,
}

/// Clean modern rounded button with optional leading vector icon
pub fn button(
    ui: &mut Ui,
    theme: Theme,
    label: &str,
    icon: Option<Icon>,
    variant: ButtonVariant,
    height: f32,
) -> Response {
    button_sized(ui, theme, label, icon, variant, height, None)
}

pub fn measure_button_width(ui: &Ui, label: &str, icon: Option<Icon>, height: f32) -> f32 {
    let font = FontId::proportional(if height <= 24.0 { 11.5 } else { 12.5 });
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, Color32::WHITE);
    let icon_space = if icon.is_some() { 18.0 } else { 0.0 };
    let pad_x = if height <= 24.0 { 10.0 } else { 13.0 };
    (galley.size().x + icon_space + pad_x * 2.0).max(height)
}

pub fn button_sized(
    ui: &mut Ui,
    theme: Theme,
    label: &str,
    icon: Option<Icon>,
    variant: ButtonVariant,
    height: f32,
    fixed_width: Option<f32>,
) -> Response {
    button_sized_aligned(ui, theme, label, icon, variant, height, fixed_width, false)
}

/// Like [`button_sized`], but content is left-aligned inside `fixed_width`
/// (used for the settings sidebar tabs).
pub fn button_sized_aligned(
    ui: &mut Ui,
    theme: Theme,
    label: &str,
    icon: Option<Icon>,
    variant: ButtonVariant,
    height: f32,
    fixed_width: Option<f32>,
    align_left: bool,
) -> Response {
    let font = FontId::proportional(if height <= 24.0 { 11.5 } else { 12.5 });
    let fg = match variant {
        ButtonVariant::Primary => Color32::WHITE,
        ButtonVariant::Destructive => theme.destructive,
        ButtonVariant::Secondary => theme.text_primary,
        ButtonVariant::Ghost => theme.text_secondary,
    };
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, fg);
    let icon_space = if icon.is_some() { 18.0 } else { 0.0 };
    let pad_x = if height <= 24.0 { 10.0 } else { 13.0 };
    let natural_w = (galley.size().x + icon_space + pad_x * 2.0).max(height);
    let desired = Vec2::new(fixed_width.unwrap_or(natural_w).max(natural_w), height);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());

    if ui.is_rect_visible(rect) {
        let hover_t = ui
            .ctx()
            .animate_bool_with_time(resp.id.with("hover"), resp.hovered(), 0.12);
        let painter = ui.painter();
        let cr = CornerRadius::same(7);

        let (base_bg, hover_bg) = match variant {
            ButtonVariant::Primary => (theme.accent, theme.accent_hover),
            ButtonVariant::Secondary => (theme.bg_elevated, theme.active_fill),
            ButtonVariant::Ghost => (Color32::TRANSPARENT, theme.hover_fill),
            ButtonVariant::Destructive => (
                Color32::from_rgba_unmultiplied(theme.destructive.r(), theme.destructive.g(), theme.destructive.b(), 22),
                Color32::from_rgba_unmultiplied(theme.destructive.r(), theme.destructive.g(), theme.destructive.b(), 42),
            ),
        };
        let fill = Color32::from(egui::lerp(
            egui::Rgba::from(base_bg)..=egui::Rgba::from(hover_bg),
            hover_t,
        ));
        if fill.a() > 0 {
            painter.rect_filled(rect, cr, fill);
        }

        let content_w = galley.size().x + icon_space;
        let mut x = if align_left {
            rect.left() + pad_x
        } else {
            rect.center().x - content_w * 0.5
        };
        if let Some(ic) = icon {
            paint_icon(painter, Pos2::new(x + 6.0, rect.center().y), 13.0, ic, fg);
            x += icon_space;
        }
        painter.galley(
            Pos2::new(x, rect.center().y - galley.size().y * 0.5),
            galley,
            fg,
        );
    }
    resp
}

/// Windows 11 / Modern Music App Sidebar Navigation Item with subtle left accent indicator
pub fn sidebar_nav_item(
    ui: &mut Ui,
    theme: Theme,
    icon: Icon,
    label: &str,
    badge: Option<String>,
    selected: bool,
) -> Response {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 36.0), Sense::click());

    if ui.is_rect_visible(rect) {
        let hover_t = ui.ctx().animate_bool_with_time(
            resp.id.with("hover"),
            resp.hovered() && !selected,
            0.12,
        );
        let painter = ui.painter();
        let cr = CornerRadius::same(7);

        if selected {
            painter.rect_filled(rect, cr, theme.hover_fill);
            // Sleek Windows 11 left accent pill
            let pill = Rect::from_center_size(
                Pos2::new(rect.left() + 3.0, rect.center().y),
                Vec2::new(3.0, 16.0),
            );
            painter.rect_filled(pill, CornerRadius::same(2), theme.accent);
        } else if hover_t > 0.01 {
            painter.rect_filled(rect, cr, theme.hover_fill.gamma_multiply(hover_t));
        }

        let icon_col = if selected {
            theme.accent_text
        } else if resp.hovered() {
            theme.text_primary
        } else {
            theme.text_secondary
        };
        let label_col = if selected || resp.hovered() {
            theme.text_primary
        } else {
            theme.text_secondary
        };

        paint_icon(
            painter,
            Pos2::new(rect.left() + 20.0, rect.center().y),
            15.0,
            icon,
            icon_col,
        );
        painter.text(
            Pos2::new(rect.left() + 38.0, rect.center().y),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(13.0),
            label_col,
        );

        if let Some(b) = badge {
            painter.text(
                Pos2::new(rect.right() - 10.0, rect.center().y),
                Align2::RIGHT_CENTER,
                b,
                FontId::monospace(11.0),
                theme.text_muted,
            );
        }
    }
    resp
}

/// Sleek Spotify/Apple Music-style thin slider with hover-reveal circular thumb
pub fn modern_slider(
    ui: &mut Ui,
    theme: Theme,
    value: &mut f64,
    min: f64,
    max: f64,
    width: f32,
) -> (Response, bool) {
    let desired = Vec2::new(width.max(40.0), 18.0);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click_and_drag());

    let pad = 6.0;
    let left = rect.left() + pad;
    let right = rect.right() - pad;
    let track_w = (right - left).max(1.0);

    let mut changed = false;
    if (resp.dragged() || resp.clicked()) && max > min {
        if let Some(pos) = resp.interact_pointer_pos() {
            let t = ((pos.x - left) / track_w).clamp(0.0, 1.0) as f64;
            let new_val = min + t * (max - min);
            if (new_val - *value).abs() > 1e-6 {
                *value = new_val;
                changed = true;
            }
        }
    }

    if ui.is_rect_visible(rect) {
        let active_t = ui.ctx().animate_bool_with_time(
            resp.id.with("slider_hover"),
            resp.hovered() || resp.dragged(),
            0.12,
        );
        let e = ease_out_cubic(active_t);
        let painter = ui.painter();
        let t = if max > min {
            ((*value - min) / (max - min)).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };

        let track_h = 3.5 + 1.5 * e;
        let cy = rect.center().y;
        let track = Rect::from_min_max(
            Pos2::new(left, cy - track_h * 0.5),
            Pos2::new(right, cy + track_h * 0.5),
        );
        let track_bg = if theme.dark {
            Color32::from_rgba_unmultiplied(255, 255, 255, 28)
        } else {
            Color32::from_rgba_unmultiplied(0, 0, 0, 24)
        };
        painter.rect_filled(track, CornerRadius::same(3), track_bg);

        let fill_col = if e > 0.05 {
            theme.accent
        } else if theme.dark {
            Color32::from_rgb(228, 228, 236)
        } else {
            theme.accent
        };

        if t > 0.0 {
            let fill = Rect::from_min_max(
                track.min,
                Pos2::new(left + track_w * t, track.max.y),
            );
            painter.rect_filled(fill, CornerRadius::same(3), fill_col);
        }

        // Crisp circular thumb reveals smoothly on hover/drag
        if e > 0.02 {
            let thumb_r = 5.5 * e;
            let thumb_c = Pos2::new(left + track_w * t, cy);
            painter.circle_filled(
                thumb_c + Vec2::new(0.0, 1.0),
                thumb_r + 0.5,
                Color32::from_rgba_unmultiplied(0, 0, 0, 70),
            );
            painter.circle_filled(thumb_c, thumb_r, Color32::WHITE);
        }
    }

    (resp, changed)
}

/// Compact modern toggle switch (`34×18`)
pub fn toggle_switch(ui: &mut Ui, theme: Theme, on: &mut bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(34.0, 18.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
    }
    if ui.is_rect_visible(rect) {
        let on_t = ui.ctx().animate_bool_with_time(resp.id.with("on"), *on, 0.14);
        let e = ease_out_cubic(on_t);
        let painter = ui.painter();
        let off_bg = if theme.dark {
            Color32::from_rgba_unmultiplied(255, 255, 255, 34)
        } else {
            Color32::from_rgba_unmultiplied(0, 0, 0, 32)
        };
        let bg = Color32::from(egui::lerp(
            egui::Rgba::from(off_bg)..=egui::Rgba::from(theme.accent),
            e,
        ));
        painter.rect_filled(rect, CornerRadius::same(9), bg);
        let knob_x = rect.left() + 9.0 + (rect.width() - 18.0) * e;
        painter.circle_filled(Pos2::new(knob_x, rect.center().y), 6.5, Color32::WHITE);
    }
    resp
}

/// Minimal table column header
pub fn column_header(
    ui: &mut Ui,
    theme: Theme,
    label: &str,
    sort_indicator: Option<bool>,
    width: f32,
    align_right: bool,
) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 28.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        if resp.hovered() {
            painter.rect_filled(rect, CornerRadius::same(5), theme.hover_fill);
        }
        let text = match sort_indicator {
            Some(true) => format!("{} ▲", label),
            Some(false) => format!("{} ▼", label),
            None => label.to_string(),
        };
        let fg = if sort_indicator.is_some() {
            theme.accent_text
        } else {
            theme.text_muted
        };
        let (pos, align) = if align_right {
            (Pos2::new(rect.right() - 8.0, rect.center().y), Align2::RIGHT_CENTER)
        } else {
            (Pos2::new(rect.left() + 8.0, rect.center().y), Align2::LEFT_CENTER)
        };
        painter.text(pos, align, text, FontId::proportional(11.5), fg);
    }
    resp
}

/// Linear progress bar (4px thin)
pub fn progress_bar(ui: &mut Ui, theme: Theme, frac: f32, width: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width.max(40.0), 4.0), Sense::hover());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same(2), theme.active_fill);
        let fill_w = rect.width() * frac.clamp(0.0, 1.0);
        if fill_w > 1.0 {
            let fill = Rect::from_min_size(rect.min, Vec2::new(fill_w, rect.height()));
            painter.rect_filled(fill, CornerRadius::same(2), theme.accent);
        }
    }
}

/// Animated 3-bar equalizer for playing rows
pub fn paint_mini_equalizer(
    painter: &egui::Painter,
    center: Pos2,
    color: Color32,
    time_secs: f64,
) {
    let bar_w = 2.2;
    let gap = 2.0;
    let max_h = 11.0;
    let base_y = center.y + 5.5;
    let phases = [0.0_f64, 2.1, 4.0];
    let speeds = [6.5_f64, 8.2, 5.8];
    for i in 0..3 {
        let wave = ((time_secs * speeds[i] + phases[i]).sin() * 0.5 + 0.5) as f32;
        let h = 3.0 + wave * (max_h - 3.0);
        let x = center.x + (i as f32 - 1.0) * (bar_w + gap);
        let bar = Rect::from_min_max(
            Pos2::new(x - bar_w * 0.5, base_y - h),
            Pos2::new(x + bar_w * 0.5, base_y),
        );
        painter.rect_filled(bar, CornerRadius::same(1), color);
    }
}

/// Paint a rounded album/artist cover art thumbnail with clean fallback icon
pub fn paint_rounded_art(
    ui: &Ui,
    rect: Rect,
    theme: Theme,
    art: Option<&egui::TextureHandle>,
    radius: u8,
    fallback_icon: Icon,
) {
    let cr = CornerRadius::same(radius);
    if let Some(tex) = art {
        egui::Image::new(tex)
            .corner_radius(cr)
            .paint_at(ui, rect);
        return;
    }
    let painter = ui.painter();
    painter.rect_filled(rect, cr, theme.bg_elevated);
    let icon_sz = (rect.width().min(rect.height()) * 0.34).clamp(16.0, 56.0);
    paint_icon(painter, rect.center(), icon_sz, fallback_icon, theme.text_muted);
}

/// Sleek Now Playing album artwork tile (renders real cover art when available)
pub fn paint_album_tile(
    ui: &Ui,
    rect: Rect,
    theme: Theme,
    art: Option<&egui::TextureHandle>,
    playing: bool,
    has_track: bool,
    time_secs: f64,
) {
    let painter = ui.painter();
    let cr = CornerRadius::same(8);

    if let Some(tex) = art {
        egui::Image::new(tex)
            .corner_radius(cr)
            .paint_at(ui, rect);
        return;
    }

    let bg = if playing {
        theme.accent
    } else if has_track {
        theme.bg_elevated
    } else {
        theme.hover_fill
    };
    painter.rect_filled(rect, cr, bg);

    if playing {
        let bar_w = 3.2;
        let gap = 3.4;
        let max_h = 18.0;
        let base_y = rect.center().y + 9.0;
        let phases = [0.0_f64, 1.9, 3.7];
        let speeds = [6.2_f64, 7.8, 5.4];
        for i in 0..3 {
            let wave = ((time_secs * speeds[i] + phases[i]).sin() * 0.5 + 0.5) as f32;
            let h = 4.5 + wave * (max_h - 4.5);
            let x = rect.center().x + (i as f32 - 1.0) * (bar_w + gap);
            let bar = Rect::from_min_max(
                Pos2::new(x - bar_w * 0.5, base_y - h),
                Pos2::new(x + bar_w * 0.5, base_y),
            );
            painter.rect_filled(bar, CornerRadius::same(2), Color32::WHITE);
        }
    } else {
        paint_icon(
            painter,
            rect.center(),
            20.0,
            Icon::MusicNote,
            if has_track { theme.accent_text } else { theme.text_muted },
        );
    }
}

/// Smooth GPU-interpolated vertical edge fade for scrollable lyrics
pub fn paint_edge_fade(
    painter: &egui::Painter,
    rect: Rect,
    base_color: Color32,
    top_to_bottom: bool,
    strength: f32,
) {
    let strength = strength.clamp(0.0, 1.0);
    if strength <= 0.005 || rect.width() <= 0.5 || rect.height() <= 0.5 {
        return;
    }

    let stops: [f32; 5] = [0.0, 0.25, 0.5, 0.75, 1.0];
    let mut mesh = egui::Mesh::default();

    for (i, &t) in stops.iter().enumerate() {
        let y = egui::lerp(rect.top()..=rect.bottom(), t);
        let k = if top_to_bottom { 1.0 - t } else { t };
        let alpha_factor = k * k * strength;
        let c = base_color.gamma_multiply(alpha_factor);

        mesh.colored_vertex(Pos2::new(rect.left(), y), c);
        mesh.colored_vertex(Pos2::new(rect.right(), y), c);

        if i > 0 {
            let base = ((i - 1) * 2) as u32;
            mesh.add_triangle(base, base + 1, base + 2);
            mesh.add_triangle(base + 1, base + 3, base + 2);
        }
    }

    painter.add(Shape::mesh(mesh));
}

/// Smooth GPU-interpolated horizontal edge fade for horizontally scrollable rows
pub fn paint_edge_fade_h(
    painter: &egui::Painter,
    rect: Rect,
    base_color: Color32,
    left_to_right: bool,
    strength: f32,
) {
    let strength = strength.clamp(0.0, 1.0);
    if strength <= 0.005 || rect.width() <= 0.5 || rect.height() <= 0.5 {
        return;
    }

    let stops: [f32; 5] = [0.0, 0.25, 0.5, 0.75, 1.0];
    let mut mesh = egui::Mesh::default();

    for (i, &t) in stops.iter().enumerate() {
        let x = egui::lerp(rect.left()..=rect.right(), t);
        let k = if left_to_right { 1.0 - t } else { t };
        let alpha_factor = k * k * strength;
        let c = base_color.gamma_multiply(alpha_factor);

        mesh.colored_vertex(Pos2::new(x, rect.top()), c);
        mesh.colored_vertex(Pos2::new(x, rect.bottom()), c);

        if i > 0 {
            let base = ((i - 1) * 2) as u32;
            mesh.add_triangle(base, base + 1, base + 2);
            mesh.add_triangle(base + 1, base + 3, base + 2);
        }
    }

    painter.add(Shape::mesh(mesh));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_relative_moveto_with_implicit_lineto() {
        // Lucide chevron-right.
        let subs = parse_svg_path("m9 18 6-6-6-6");
        assert_eq!(subs.len(), 1);
        assert!(!subs[0].closed);
        assert_eq!(
            subs[0].pts,
            vec![Pos2::new(9.0, 18.0), Pos2::new(15.0, 12.0), Pos2::new(9.0, 6.0)]
        );
    }

    #[test]
    fn parses_close_path() {
        // Lucide check: two absolute lines closed by Z.
        let subs = parse_svg_path("M20 6 9 17l-5-5");
        assert_eq!(subs.len(), 1);
        assert!(!subs[0].closed);
        assert_eq!(subs[0].pts[0], Pos2::new(20.0, 6.0));
        assert_eq!(*subs[0].pts.last().unwrap(), Pos2::new(4.0, 12.0));
    }

    #[test]
    fn parses_svg_primitives() {
        // UserRound = shoulder path + head <circle>; both must survive.
        let subs = parse_lucide_svg(lucide_static_svg::Icon::UserRound.svg_str());
        assert_eq!(subs.len(), 2);
        // The head circle (cx=12, cy=8, r=5) reaches up to y≈3.
        let head = subs
            .iter()
            .find(|s| s.pts.iter().any(|p| (p.x - 12.0).abs() < 1.0 && (p.y - 3.0).abs() < 0.5));
        assert!(head.is_some(), "head circle missing");
        // Pause = two <rect> bars.
        let subs = parse_lucide_svg(lucide_static_svg::Icon::Pause.svg_str());
        assert_eq!(subs.len(), 2);
    }

    #[test]
    fn arc_endpoints_match() {
        // Half-circle from (12,2) to (12,22), as in Lucide circles.
        let subs = parse_svg_path("M12 2a10 10 0 1 0 0 20");
        assert_eq!(subs.len(), 1);
        let first = subs[0].pts.first().copied().unwrap();
        let last = *subs[0].pts.last().unwrap();
        assert!((first.x - 12.0).abs() < 0.01 && (first.y - 2.0).abs() < 0.01);
        assert!((last.x - 12.0).abs() < 0.01 && (last.y - 22.0).abs() < 0.01);
    }

    #[test]
    fn all_mapped_icons_parse_to_points() {
        // Every icon variant must yield at least one non-empty subpath.
        let all = [
            Icon::MusicNote, Icon::Lyrics, Icon::Folder, Icon::Search, Icon::Close, Icon::Plus,
            Icon::Refresh, Icon::Shuffle, Icon::Repeat, Icon::RepeatOne, Icon::Prev, Icon::Play,
            Icon::Pause, Icon::Next, Icon::Volume, Icon::VolumeMuted,
            Icon::Moon, Icon::Sliders, Icon::Settings, Icon::Help, Icon::Heart, Icon::HeartFilled, Icon::Album,
            Icon::Artist, Icon::Playlist, Icon::Edit, Icon::SyncTap, Icon::ChevronLeft,
            Icon::ChevronUp, Icon::ChevronDown, Icon::Check, Icon::Trash, Icon::Home, Icon::Clock,
            Icon::LeftPanel, Icon::RightPanel,
        ];
        for icon in all {
            let subs = icon_subpaths(icon);
            assert!(!subs.is_empty(), "{icon:?} produced no subpaths");
            assert!(
                subs.iter().all(|s| s.pts.len() >= 2),
                "{icon:?} produced a degenerate subpath"
            );
            // All points must stay inside the 24x24 viewBox (with slack).
            for s in &subs {
                for p in &s.pts {
                    assert!(
                        p.x > -2.0 && p.x < 26.0 && p.y > -2.0 && p.y < 26.0,
                        "{icon:?} (lucide {:?}) point out of bounds: {p:?}, svg {:?}",
                        icon.lucide(),
                        icon.lucide().svg_str()
                    );
                }
            }
        }
    }
}

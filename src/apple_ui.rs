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
            bg_shell: Color32::from_rgb(17, 17, 21),
            bg_surface: Color32::from_rgb(24, 24, 30),
            bg_elevated: Color32::from_rgb(33, 33, 41),
            bg_lyrics: Color32::from_rgb(20, 20, 26),
            bg_input: Color32::from_rgb(30, 30, 38),
            hover_fill: Color32::from_rgba_unmultiplied(255, 255, 255, 16),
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
            bg_shell: Color32::from_rgb(243, 243, 247),
            bg_surface: Color32::from_rgb(255, 255, 255),
            bg_elevated: Color32::from_rgb(247, 247, 250),
            bg_lyrics: Color32::from_rgb(249, 249, 252),
            bg_input: Color32::from_rgb(236, 236, 242),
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
    FileAudio,
    Shuffle,
    Repeat,
    RepeatOne,
    Prev,
    Play,
    Pause,
    Next,
    Volume,
    VolumeMuted,
    Pin,
    MiniMode,
    Sun,
    Moon,
    Sliders,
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
    LeftPanel,
    RightPanel,
}

/// Crisp vector icon painter (zero emoji dependency)
pub fn paint_icon(painter: &egui::Painter, center: Pos2, size: f32, icon: Icon, color: Color32) {
    let r = size * 0.5;
    let sw = (size * 0.11).clamp(1.2, 2.0);
    let st = Stroke::new(sw, color);

    match icon {
        Icon::MusicNote => {
            // Double beamed eighth notes
            let x1 = center.x - r * 0.42;
            let x2 = center.x + r * 0.42;
            let y_top1 = center.y - r * 0.55;
            let y_top2 = center.y - r * 0.72;
            let y_bot1 = center.y + r * 0.48;
            let y_bot2 = center.y + r * 0.32;
            painter.line_segment([Pos2::new(x1, y_bot1), Pos2::new(x1, y_top1)], st);
            painter.line_segment([Pos2::new(x2, y_bot2), Pos2::new(x2, y_top2)], st);
            painter.line_segment(
                [Pos2::new(x1, y_top1), Pos2::new(x2, y_top2)],
                Stroke::new((sw * 1.45).max(2.0), color),
            );
            painter.circle_filled(Pos2::new(x1 - r * 0.14, y_bot1 + r * 0.06), r * 0.23, color);
            painter.circle_filled(Pos2::new(x2 - r * 0.14, y_bot2 + r * 0.06), r * 0.23, color);
        }
        Icon::Lyrics => {
            // 3 clean staggered lyrics lines
            let x0 = center.x - r * 0.65;
            painter.line_segment(
                [Pos2::new(x0, center.y - r * 0.45), Pos2::new(center.x + r * 0.65, center.y - r * 0.45)],
                st,
            );
            painter.line_segment(
                [Pos2::new(x0, center.y), Pos2::new(center.x + r * 0.38, center.y)],
                st,
            );
            painter.line_segment(
                [Pos2::new(x0, center.y + r * 0.45), Pos2::new(center.x + r * 0.55, center.y + r * 0.45)],
                st,
            );
        }
        Icon::Folder => {
            let body = Rect::from_min_max(
                Pos2::new(center.x - r * 0.72, center.y - r * 0.32),
                Pos2::new(center.x + r * 0.72, center.y + r * 0.56),
            );
            painter.rect_stroke(body, CornerRadius::same(2), st, StrokeKind::Inside);
            // Folder tab
            let pts = vec![
                Pos2::new(center.x - r * 0.72, center.y - r * 0.30),
                Pos2::new(center.x - r * 0.72, center.y - r * 0.56),
                Pos2::new(center.x - r * 0.15, center.y - r * 0.56),
                Pos2::new(center.x + r * 0.02, center.y - r * 0.32),
            ];
            painter.add(Shape::line(pts, st));
        }
        Icon::Search => {
            let c = Pos2::new(center.x - r * 0.12, center.y - r * 0.12);
            let rad = r * 0.50;
            painter.circle_stroke(c, rad, st);
            painter.line_segment(
                [
                    Pos2::new(c.x + rad * 0.72, c.y + rad * 0.72),
                    Pos2::new(center.x + r * 0.68, center.y + r * 0.68),
                ],
                Stroke::new(sw * 1.15, color),
            );
        }
        Icon::Close => {
            let d = r * 0.52;
            painter.line_segment([center + Vec2::new(-d, -d), center + Vec2::new(d, d)], st);
            painter.line_segment([center + Vec2::new(d, -d), center + Vec2::new(-d, d)], st);
        }
        Icon::Plus => {
            let d = r * 0.58;
            painter.line_segment([center + Vec2::new(-d, 0.0), center + Vec2::new(d, 0.0)], st);
            painter.line_segment([center + Vec2::new(0.0, -d), center + Vec2::new(0.0, d)], st);
        }
        Icon::Refresh => {
            let rad = r * 0.58;
            let mut pts = Vec::with_capacity(14);
            for i in 0..=12 {
                let a = -std::f32::consts::FRAC_PI_4 + (i as f32 / 12.0) * std::f32::consts::PI * 1.55;
                pts.push(Pos2::new(center.x + rad * a.cos(), center.y + rad * a.sin()));
            }
            painter.add(Shape::line(pts, st));
            // Arrowhead at start
            let tip = Pos2::new(
                center.x + rad * (-std::f32::consts::FRAC_PI_4).cos(),
                center.y + rad * (-std::f32::consts::FRAC_PI_4).sin(),
            );
            painter.line_segment([tip, tip + Vec2::new(-r * 0.34, 0.0)], st);
            painter.line_segment([tip, tip + Vec2::new(0.0, -r * 0.34)], st);
        }
        Icon::FileAudio => {
            let box_r = Rect::from_center_size(center, Vec2::new(r * 1.15, r * 1.4));
            painter.rect_stroke(box_r, CornerRadius::same(2), st, StrokeKind::Inside);
            painter.circle_filled(Pos2::new(center.x - r * 0.08, center.y + r * 0.24), r * 0.16, color);
            painter.line_segment(
                [Pos2::new(center.x + r * 0.06, center.y + r * 0.24), Pos2::new(center.x + r * 0.06, center.y - r * 0.28)],
                st,
            );
            painter.line_segment(
                [Pos2::new(center.x + r * 0.06, center.y - r * 0.28), Pos2::new(center.x + r * 0.30, center.y - r * 0.18)],
                st,
            );
        }
        Icon::Shuffle => {
            let x0 = center.x - r * 0.68;
            let x1 = center.x + r * 0.68;
            let y0 = center.y - r * 0.42;
            let y1 = center.y + r * 0.42;
            painter.add(Shape::line(
                vec![
                    Pos2::new(x0, y0),
                    Pos2::new(center.x - r * 0.15, y0),
                    Pos2::new(center.x + r * 0.18, y1),
                    Pos2::new(x1, y1),
                ],
                st,
            ));
            painter.add(Shape::line(
                vec![
                    Pos2::new(x0, y1),
                    Pos2::new(center.x - r * 0.15, y1),
                    Pos2::new(center.x + r * 0.18, y0),
                    Pos2::new(x1, y0),
                ],
                st,
            ));
            // Arrow tips
            let a = r * 0.22;
            painter.line_segment([Pos2::new(x1, y0), Pos2::new(x1 - a, y0 - a)], st);
            painter.line_segment([Pos2::new(x1, y0), Pos2::new(x1 - a, y0 + a)], st);
            painter.line_segment([Pos2::new(x1, y1), Pos2::new(x1 - a, y1 - a)], st);
            painter.line_segment([Pos2::new(x1, y1), Pos2::new(x1 - a, y1 + a)], st);
        }
        Icon::Repeat | Icon::RepeatOne => {
            let rect = Rect::from_center_size(center, Vec2::new(r * 1.35, r * 0.92));
            painter.rect_stroke(rect, CornerRadius::same(4), st, StrokeKind::Inside);
            // Small arrowhead on top-right
            let a = r * 0.22;
            let top_tip = Pos2::new(rect.right() - r * 0.18, rect.top());
            painter.line_segment([top_tip, top_tip + Vec2::new(-a, -a * 0.85)], st);
            painter.line_segment([top_tip, top_tip + Vec2::new(-a, a * 0.85)], st);
            if icon == Icon::RepeatOne {
                painter.text(
                    center,
                    Align2::CENTER_CENTER,
                    "1",
                    FontId::proportional((size * 0.48).max(8.0)),
                    color,
                );
            }
        }
        Icon::Play => {
            let pts = vec![
                Pos2::new(center.x - r * 0.42 + 1.0, center.y - r * 0.62),
                Pos2::new(center.x + r * 0.64 + 1.0, center.y),
                Pos2::new(center.x - r * 0.42 + 1.0, center.y + r * 0.62),
            ];
            painter.add(Shape::convex_polygon(pts, color, Stroke::NONE));
        }
        Icon::Pause => {
            let bar_w = (r * 0.34).max(2.6);
            let bar_h = r * 1.15;
            let left = Rect::from_center_size(Pos2::new(center.x - r * 0.32, center.y), Vec2::new(bar_w, bar_h));
            let right = Rect::from_center_size(Pos2::new(center.x + r * 0.32, center.y), Vec2::new(bar_w, bar_h));
            painter.rect_filled(left, CornerRadius::same(1), color);
            painter.rect_filled(right, CornerRadius::same(1), color);
        }
        Icon::Prev => {
            let bar = Rect::from_center_size(Pos2::new(center.x - r * 0.52, center.y), Vec2::new(2.0, r * 1.05));
            painter.rect_filled(bar, CornerRadius::same(1), color);
            let pts = vec![
                Pos2::new(center.x + r * 0.56, center.y - r * 0.54),
                Pos2::new(center.x - r * 0.34, center.y),
                Pos2::new(center.x + r * 0.56, center.y + r * 0.54),
            ];
            painter.add(Shape::convex_polygon(pts, color, Stroke::NONE));
        }
        Icon::Next => {
            let bar = Rect::from_center_size(Pos2::new(center.x + r * 0.52, center.y), Vec2::new(2.0, r * 1.05));
            painter.rect_filled(bar, CornerRadius::same(1), color);
            let pts = vec![
                Pos2::new(center.x - r * 0.56, center.y - r * 0.54),
                Pos2::new(center.x + r * 0.34, center.y),
                Pos2::new(center.x - r * 0.56, center.y + r * 0.54),
            ];
            painter.add(Shape::convex_polygon(pts, color, Stroke::NONE));
        }
        Icon::Volume | Icon::VolumeMuted => {
            let pts = vec![
                Pos2::new(center.x - r * 0.68, center.y - r * 0.24),
                Pos2::new(center.x - r * 0.34, center.y - r * 0.24),
                Pos2::new(center.x + r * 0.04, center.y - r * 0.58),
                Pos2::new(center.x + r * 0.04, center.y + r * 0.58),
                Pos2::new(center.x - r * 0.34, center.y + r * 0.24),
                Pos2::new(center.x - r * 0.68, center.y + r * 0.24),
            ];
            painter.add(Shape::convex_polygon(pts, color, Stroke::NONE));
            if icon == Icon::Volume {
                let wx1 = center.x + r * 0.30;
                painter.add(Shape::line(
                    vec![
                        Pos2::new(wx1, center.y - r * 0.28),
                        Pos2::new(wx1 + r * 0.12, center.y),
                        Pos2::new(wx1, center.y + r * 0.28),
                    ],
                    st,
                ));
                let wx2 = center.x + r * 0.54;
                painter.add(Shape::line(
                    vec![
                        Pos2::new(wx2, center.y - r * 0.50),
                        Pos2::new(wx2 + r * 0.16, center.y),
                        Pos2::new(wx2, center.y + r * 0.50),
                    ],
                    st,
                ));
            } else {
                let xc = Pos2::new(center.x + r * 0.44, center.y);
                let d = r * 0.26;
                painter.line_segment([xc + Vec2::new(-d, -d), xc + Vec2::new(d, d)], st);
                painter.line_segment([xc + Vec2::new(d, -d), xc + Vec2::new(-d, d)], st);
            }
        }
        Icon::Pin => {
            // Minimalist pin icon
            painter.line_segment(
                [Pos2::new(center.x - r * 0.35, center.y - r * 0.55), Pos2::new(center.x + r * 0.35, center.y - r * 0.55)],
                st,
            );
            painter.line_segment(
                [Pos2::new(center.x - r * 0.24, center.y - r * 0.55), Pos2::new(center.x - r * 0.40, center.y + r * 0.08)],
                st,
            );
            painter.line_segment(
                [Pos2::new(center.x + r * 0.24, center.y - r * 0.55), Pos2::new(center.x + r * 0.40, center.y + r * 0.08)],
                st,
            );
            painter.line_segment(
                [Pos2::new(center.x - r * 0.48, center.y + r * 0.08), Pos2::new(center.x + r * 0.48, center.y + r * 0.08)],
                st,
            );
            painter.line_segment(
                [Pos2::new(center.x, center.y + r * 0.08), Pos2::new(center.x, center.y + r * 0.68)],
                st,
            );
        }
        Icon::MiniMode => {
            let outer = Rect::from_center_size(center, Vec2::new(r * 1.45, r * 1.10));
            painter.rect_stroke(outer, CornerRadius::same(2), st, StrokeKind::Inside);
            let pip = Rect::from_min_max(
                Pos2::new(outer.center().x - r * 0.04, outer.center().y - r * 0.06),
                Pos2::new(outer.right() - r * 0.22, outer.bottom() - r * 0.20),
            );
            painter.rect_filled(pip, CornerRadius::same(1), color);
        }
        Icon::Sun => {
            painter.circle_stroke(center, r * 0.36, st);
            for i in 0..8 {
                let a = (i as f32) * std::f32::consts::FRAC_PI_4;
                let p0 = Pos2::new(center.x + r * 0.56 * a.cos(), center.y + r * 0.56 * a.sin());
                let p1 = Pos2::new(center.x + r * 0.78 * a.cos(), center.y + r * 0.78 * a.sin());
                painter.line_segment([p0, p1], st);
            }
        }
        Icon::Moon => {
            let rad = r * 0.62;
            let mut pts = Vec::with_capacity(14);
            for i in 0..=12 {
                let a = -0.5 + (i as f32 / 12.0) * std::f32::consts::PI * 1.35;
                pts.push(Pos2::new(center.x + rad * a.cos(), center.y + rad * a.sin()));
            }
            painter.add(Shape::line(pts, st));
            // Inner arc
            let mut inner = Vec::with_capacity(8);
            for i in 0..=6 {
                let a = -0.3 + (i as f32 / 6.0) * std::f32::consts::PI * 0.95;
                inner.push(Pos2::new(
                    center.x + r * 0.26 + rad * 0.72 * a.cos(),
                    center.y - r * 0.14 + rad * 0.72 * a.sin(),
                ));
            }
            painter.add(Shape::line(inner, st));
        }
        Icon::Sliders => {
            let x0 = center.x - r * 0.64;
            let x1 = center.x + r * 0.64;
            for (dy, kx) in [(-r * 0.44, -r * 0.20), (0.0, r * 0.24), (r * 0.44, -r * 0.08)] {
                let y = center.y + dy;
                painter.line_segment([Pos2::new(x0, y), Pos2::new(x1, y)], st);
                painter.circle_filled(Pos2::new(center.x + kx, y), r * 0.17, color);
            }
        }
        Icon::Help => {
            painter.circle_stroke(center, r * 0.72, st);
            painter.text(
                center,
                Align2::CENTER_CENTER,
                "?",
                FontId::proportional((size * 0.64).max(9.0)),
                color,
            );
        }
        Icon::Heart | Icon::HeartFilled => {
            let lr = r * 0.35;
            let lc = Pos2::new(center.x - r * 0.32, center.y - r * 0.22);
            let rc = Pos2::new(center.x + r * 0.32, center.y - r * 0.22);
            let tip = Pos2::new(center.x, center.y + r * 0.62);
            if icon == Icon::HeartFilled {
                painter.circle_filled(lc, lr, color);
                painter.circle_filled(rc, lr, color);
                let body = vec![
                    Pos2::new(lc.x - lr * 0.94, lc.y + lr * 0.30),
                    Pos2::new(center.x, center.y - r * 0.30),
                    Pos2::new(rc.x + lr * 0.94, rc.y + lr * 0.30),
                    tip,
                ];
                painter.add(Shape::convex_polygon(body, color, Stroke::NONE));
            } else {
                // Start and end at the top dip so no closing chord cuts across the heart.
                let dip = Pos2::new(center.x, center.y - r * 0.12);
                let mut pts = Vec::with_capacity(20);
                pts.push(dip);
                // Left arc from center dip around to left-bottom
                for i in 0..=7 {
                    let t = i as f32 / 7.0;
                    let a = -0.15 - t * (std::f32::consts::PI * 0.95);
                    pts.push(Pos2::new(lc.x + lr * a.cos(), lc.y + lr * a.sin()));
                }
                pts.push(tip);
                // Right arc from right-bottom up to center dip
                for i in 0..=7 {
                    let t = i as f32 / 7.0;
                    let a = std::f32::consts::PI * 0.10 - t * (std::f32::consts::PI * 0.95);
                    pts.push(Pos2::new(rc.x + lr * a.cos(), rc.y + lr * a.sin()));
                }
                pts.push(dip);
                painter.add(Shape::line(pts, st));
            }
        }
        Icon::Album => {
            painter.circle_stroke(center, r * 0.72, st);
            painter.circle_stroke(center, r * 0.24, st);
        }
        Icon::Artist => {
            let head_c = Pos2::new(center.x, center.y - r * 0.28);
            painter.circle_stroke(head_c, r * 0.30, st);
            let mut arc = Vec::with_capacity(11);
            for i in 0..=10 {
                let a = std::f32::consts::PI + (i as f32 / 10.0) * std::f32::consts::PI;
                arc.push(Pos2::new(
                    center.x + r * 0.62 * a.cos(),
                    center.y + r * 0.62 + r * 0.42 * a.sin(),
                ));
            }
            painter.add(Shape::line(arc, st));
        }
        Icon::Playlist => {
            let x0 = center.x - r * 0.66;
            painter.line_segment(
                [Pos2::new(x0, center.y - r * 0.46), Pos2::new(center.x + r * 0.66, center.y - r * 0.46)],
                st,
            );
            painter.line_segment(
                [Pos2::new(x0, center.y), Pos2::new(center.x + r * 0.66, center.y)],
                st,
            );
            painter.line_segment(
                [Pos2::new(x0, center.y + r * 0.46), Pos2::new(center.x + r * 0.10, center.y + r * 0.46)],
                st,
            );
            let nc = Pos2::new(center.x + r * 0.42, center.y + r * 0.48);
            painter.circle_filled(nc, r * 0.18, color);
            painter.line_segment(
                [Pos2::new(nc.x + r * 0.14, nc.y), Pos2::new(nc.x + r * 0.14, center.y + r * 0.08)],
                st,
            );
        }
        Icon::Edit => {
            let pts = vec![
                Pos2::new(center.x - r * 0.58, center.y + r * 0.58),
                Pos2::new(center.x - r * 0.52, center.y + r * 0.24),
                Pos2::new(center.x + r * 0.30, center.y - r * 0.58),
                Pos2::new(center.x + r * 0.58, center.y - r * 0.30),
                Pos2::new(center.x - r * 0.24, center.y + r * 0.52),
                Pos2::new(center.x - r * 0.58, center.y + r * 0.58),
            ];
            painter.add(Shape::line(pts, st));
            painter.line_segment(
                [
                    Pos2::new(center.x + r * 0.12, center.y - r * 0.40),
                    Pos2::new(center.x + r * 0.40, center.y - r * 0.12),
                ],
                st,
            );
        }
        Icon::SyncTap => {
            painter.circle_stroke(center, r * 0.68, st);
            painter.circle_filled(center, r * 0.26, color);
        }
        Icon::ChevronLeft => {
            let pts = vec![
                Pos2::new(center.x + r * 0.26, center.y - r * 0.48),
                Pos2::new(center.x - r * 0.26, center.y),
                Pos2::new(center.x + r * 0.26, center.y + r * 0.48),
            ];
            painter.add(Shape::line(pts, st));
        }
        Icon::ChevronUp => {
            let pts = vec![
                Pos2::new(center.x - r * 0.48, center.y + r * 0.24),
                Pos2::new(center.x, center.y - r * 0.26),
                Pos2::new(center.x + r * 0.48, center.y + r * 0.24),
            ];
            painter.add(Shape::line(pts, st));
        }
        Icon::ChevronDown => {
            let pts = vec![
                Pos2::new(center.x - r * 0.48, center.y - r * 0.24),
                Pos2::new(center.x, center.y + r * 0.26),
                Pos2::new(center.x + r * 0.48, center.y - r * 0.24),
            ];
            painter.add(Shape::line(pts, st));
        }
        Icon::Check => {
            let pts = vec![
                Pos2::new(center.x - r * 0.54, center.y + r * 0.04),
                Pos2::new(center.x - r * 0.14, center.y + r * 0.44),
                Pos2::new(center.x + r * 0.56, center.y - r * 0.42),
            ];
            painter.add(Shape::line(pts, st));
        }
        Icon::Trash => {
            let top_y = center.y - r * 0.40;
            painter.line_segment(
                [Pos2::new(center.x - r * 0.62, top_y), Pos2::new(center.x + r * 0.62, top_y)],
                st,
            );
            painter.line_segment(
                [
                    Pos2::new(center.x - r * 0.24, top_y),
                    Pos2::new(center.x - r * 0.18, center.y - r * 0.62),
                ],
                st,
            );
            painter.line_segment(
                [
                    Pos2::new(center.x - r * 0.18, center.y - r * 0.62),
                    Pos2::new(center.x + r * 0.18, center.y - r * 0.62),
                ],
                st,
            );
            painter.line_segment(
                [
                    Pos2::new(center.x + r * 0.18, center.y - r * 0.62),
                    Pos2::new(center.x + r * 0.24, top_y),
                ],
                st,
            );
            let body = Rect::from_min_max(
                Pos2::new(center.x - r * 0.46, top_y),
                Pos2::new(center.x + r * 0.46, center.y + r * 0.60),
            );
            painter.rect_stroke(body, CornerRadius::same(2), st, StrokeKind::Inside);
        }
        Icon::Home => {
            let roof = vec![
                Pos2::new(center.x - r * 0.64, center.y - r * 0.04),
                Pos2::new(center.x, center.y - r * 0.62),
                Pos2::new(center.x + r * 0.64, center.y - r * 0.04),
            ];
            painter.add(Shape::line(roof, st));
            let body = Rect::from_min_max(
                Pos2::new(center.x - r * 0.44, center.y - r * 0.04),
                Pos2::new(center.x + r * 0.44, center.y + r * 0.58),
            );
            painter.rect_stroke(body, CornerRadius::same(1), st, StrokeKind::Inside);
            let door = Rect::from_min_max(
                Pos2::new(center.x - r * 0.13, center.y + r * 0.2),
                Pos2::new(center.x + r * 0.13, center.y + r * 0.58),
            );
            painter.rect_stroke(door, CornerRadius::same(1), st, StrokeKind::Inside);
        }
        Icon::LeftPanel | Icon::RightPanel => {
            let outer = Rect::from_center_size(center, Vec2::new(r * 1.6, r * 1.25));
            painter.rect_stroke(outer, CornerRadius::same(2), st, StrokeKind::Inside);
            let is_left = icon == Icon::LeftPanel;
            let split_x = if is_left {
                outer.left() + outer.width() * 0.36
            } else {
                outer.right() - outer.width() * 0.36
            };
            painter.line_segment(
                [Pos2::new(split_x, outer.top()), Pos2::new(split_x, outer.bottom())],
                st,
            );
            let pane = if is_left {
                Rect::from_min_max(
                    Pos2::new(outer.left() + sw * 0.5, outer.top() + sw * 0.5),
                    Pos2::new(split_x - sw * 0.5, outer.bottom() - sw * 0.5),
                )
            } else {
                Rect::from_min_max(
                    Pos2::new(split_x + sw * 0.5, outer.top() + sw * 0.5),
                    Pos2::new(outer.right() - sw * 0.5, outer.bottom() - sw * 0.5),
                )
            };
            painter.rect_filled(pane, CornerRadius::same(1), color);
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
        let mut x = rect.center().x - content_w * 0.5;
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

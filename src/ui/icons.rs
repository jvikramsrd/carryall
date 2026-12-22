//! Crisp vector icons drawn with the painter on a 24-unit grid (Lucide-style
//! outlines), so they scale cleanly and need no icon font.

use eframe::egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, pos2};
use std::f32::consts::{PI, TAU};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icon {
    Home,
    Backup,
    Restore,
    Shield,
    ShieldCheck,
    Clock,
    Sliders,
    Folder,
    File,
    ChevronRight,
    ChevronDown,
    Disk,
    Cloud,
    Lock,
    Check,
    X,
    Plus,
    Sun,
    Moon,
    Monitor,
    Alert,
    Trash,
    Reveal,
    Archive,
    Info,
    Keyboard,
    Linux,
    Windows,
}

struct Pen<'a> {
    p: &'a Painter,
    r: Rect,
    s: f32,
    stroke: Stroke,
    color: Color32,
}

impl Pen<'_> {
    fn pt(&self, x: f32, y: f32) -> Pos2 {
        pos2(self.r.left() + x * self.s, self.r.top() + y * self.s)
    }
    fn line(&self, pts: &[(f32, f32)]) {
        let v: Vec<Pos2> = pts.iter().map(|&(x, y)| self.pt(x, y)).collect();
        self.p.add(Shape::line(v, self.stroke));
    }
    fn closed(&self, pts: &[(f32, f32)]) {
        let v: Vec<Pos2> = pts.iter().map(|&(x, y)| self.pt(x, y)).collect();
        self.p.add(Shape::closed_line(v, self.stroke));
    }
    fn arc(&self, cx: f32, cy: f32, rad: f32, a0: f32, a1: f32) -> Vec<(f32, f32)> {
        let n = (((a1 - a0).abs() / TAU) * 40.0).ceil().max(6.0) as usize;
        (0..=n)
            .map(|i| {
                let a = a0 + (a1 - a0) * i as f32 / n as f32;
                (cx + rad * a.cos(), cy + rad * a.sin())
            })
            .collect()
    }
    fn circle(&self, cx: f32, cy: f32, rad: f32) {
        self.p.circle_stroke(self.pt(cx, cy), rad * self.s, self.stroke);
    }
    fn dot(&self, cx: f32, cy: f32, rad: f32) {
        self.p.circle_filled(self.pt(cx, cy), rad * self.s, self.color);
    }
    fn rrect(&self, x0: f32, y0: f32, x1: f32, y1: f32, rad: f32) {
        let mut pts = Vec::new();
        pts.extend(self.arc(x1 - rad, y0 + rad, rad, -PI / 2.0, 0.0));
        pts.extend(self.arc(x1 - rad, y1 - rad, rad, 0.0, PI / 2.0));
        pts.extend(self.arc(x0 + rad, y1 - rad, rad, PI / 2.0, PI));
        pts.extend(self.arc(x0 + rad, y0 + rad, rad, PI, PI * 1.5));
        self.closed(&pts);
    }
}

/// Paint `icon` centred in `rect`. `bg` is used for knock-out details.
pub fn paint(p: &Painter, rect: Rect, icon: Icon, color: Color32, bg: Color32) {
    let size = rect.width().min(rect.height());
    let r = Rect::from_center_size(rect.center(), eframe::egui::vec2(size, size));
    let s = size / 24.0;
    let w = (1.75 * s).max(1.2);
    let pen = Pen { p, r, s, stroke: Stroke::new(w, color), color };
    match icon {
        Icon::Home => {
            pen.line(&[(3.0, 10.5), (12.0, 3.0), (21.0, 10.5)]);
            pen.line(&[(5.0, 9.0), (5.0, 20.0), (19.0, 20.0), (19.0, 9.0)]);
            pen.line(&[(10.0, 20.0), (10.0, 14.0), (14.0, 14.0), (14.0, 20.0)]);
        }
        Icon::Backup => {
            pen.line(&[(4.0, 14.0), (4.0, 19.0), (20.0, 19.0), (20.0, 14.0)]);
            pen.line(&[(12.0, 15.0), (12.0, 4.0)]);
            pen.line(&[(7.0, 9.0), (12.0, 4.0), (17.0, 9.0)]);
        }
        Icon::Restore => {
            pen.line(&[(4.0, 14.0), (4.0, 19.0), (20.0, 19.0), (20.0, 14.0)]);
            pen.line(&[(12.0, 4.0), (12.0, 15.0)]);
            pen.line(&[(7.0, 10.0), (12.0, 15.0), (17.0, 10.0)]);
        }
        Icon::Shield | Icon::ShieldCheck => {
            let mut pts = vec![(12.0, 2.5), (20.0, 5.5), (20.0, 11.0)];
            pts.extend([(19.2, 14.5), (16.5, 18.0), (12.0, 21.5), (7.5, 18.0), (4.8, 14.5), (4.0, 11.0), (4.0, 5.5)]);
            pen.closed(&pts);
            if icon == Icon::ShieldCheck {
                pen.line(&[(8.5, 12.0), (11.0, 14.5), (15.5, 9.5)]);
            }
        }
        Icon::Clock => {
            pen.circle(12.0, 12.0, 9.0);
            pen.line(&[(12.0, 7.0), (12.0, 12.0), (15.5, 14.0)]);
        }
        Icon::Sliders => {
            for (y, k) in [(7.0, 9.0), (12.0, 15.0), (17.0, 8.0)] {
                pen.line(&[(4.0, y), (20.0, y)]);
                p.circle_filled(pen.pt(k, y), 2.6 * s, bg);
                pen.circle(k, y, 2.2);
            }
        }
        Icon::Folder => {
            pen.closed(&[(3.0, 6.5), (9.5, 6.5), (11.5, 9.0), (21.0, 9.0), (21.0, 19.0), (3.0, 19.0)]);
        }
        Icon::File => {
            pen.closed(&[(6.0, 3.0), (14.0, 3.0), (18.5, 7.5), (18.5, 21.0), (6.0, 21.0)]);
            pen.line(&[(14.0, 3.0), (14.0, 7.5), (18.5, 7.5)]);
        }
        Icon::ChevronRight => pen.line(&[(9.0, 6.0), (15.0, 12.0), (9.0, 18.0)]),
        Icon::ChevronDown => pen.line(&[(6.0, 9.0), (12.0, 15.0), (18.0, 9.0)]),
        Icon::Disk => {
            pen.rrect(3.0, 6.0, 21.0, 18.0, 2.5);
            pen.line(&[(3.0, 13.5), (21.0, 13.5)]);
            pen.line(&[(16.5, 15.8), (17.5, 15.8)]);
        }
        Icon::Cloud => {
            let mut c = pen.arc(8.0, 14.0, 4.5, PI * 0.5, PI * 1.4);
            c.extend(pen.arc(12.5, 10.0, 5.0, PI * 1.1, PI * 1.85));
            c.extend(pen.arc(17.5, 14.75, 3.75, -PI * 0.5, PI * 0.5));
            pen.closed(&c);
        }
        Icon::Lock => {
            pen.rrect(5.0, 11.0, 19.0, 21.0, 2.0);
            let mut sh = vec![(8.0, 11.0)];
            sh.extend(pen.arc(12.0, 7.5, 4.0, PI, TAU));
            sh.push((16.0, 11.0));
            pen.line(&sh);
            pen.dot(12.0, 16.0, 1.2);
        }
        Icon::Check => pen.line(&[(5.0, 12.5), (10.0, 17.5), (19.0, 7.0)]),
        Icon::X => {
            pen.line(&[(6.0, 6.0), (18.0, 18.0)]);
            pen.line(&[(18.0, 6.0), (6.0, 18.0)]);
        }
        Icon::Plus => {
            pen.line(&[(12.0, 5.0), (12.0, 19.0)]);
            pen.line(&[(5.0, 12.0), (19.0, 12.0)]);
        }
        Icon::Sun => {
            pen.circle(12.0, 12.0, 4.0);
            for i in 0..8 {
                let a = i as f32 * TAU / 8.0;
                pen.line(&[(12.0 + 6.5 * a.cos(), 12.0 + 6.5 * a.sin()), (12.0 + 9.0 * a.cos(), 12.0 + 9.0 * a.sin())]);
            }
        }
        Icon::Moon => {
            p.circle_filled(pen.pt(12.0, 12.0), 8.0 * s, color);
            p.circle_filled(pen.pt(16.0, 8.5), 6.8 * s, bg);
        }
        Icon::Monitor => {
            pen.rrect(3.0, 4.0, 21.0, 16.0, 2.0);
            pen.line(&[(12.0, 16.0), (12.0, 20.0)]);
            pen.line(&[(8.0, 20.0), (16.0, 20.0)]);
        }
        Icon::Alert => {
            pen.closed(&[(12.0, 3.5), (21.5, 20.0), (2.5, 20.0)]);
            pen.line(&[(12.0, 9.5), (12.0, 14.0)]);
            pen.dot(12.0, 17.0, 1.1);
        }
        Icon::Trash => {
            pen.line(&[(4.0, 6.5), (20.0, 6.5)]);
            pen.line(&[(9.0, 6.5), (9.0, 4.0), (15.0, 4.0), (15.0, 6.5)]);
            pen.line(&[(6.0, 6.5), (7.0, 20.0), (17.0, 20.0), (18.0, 6.5)]);
        }
        Icon::Reveal => {
            pen.line(&[(14.0, 4.0), (20.0, 4.0), (20.0, 10.0)]);
            pen.line(&[(20.0, 4.0), (11.0, 13.0)]);
            pen.line(&[(18.0, 14.0), (18.0, 20.0), (4.0, 20.0), (4.0, 6.0), (10.0, 6.0)]);
        }
        Icon::Archive => {
            pen.rrect(3.0, 4.0, 21.0, 8.5, 1.0);
            pen.line(&[(5.0, 8.5), (5.0, 20.0), (19.0, 20.0), (19.0, 8.5)]);
            pen.line(&[(10.0, 12.5), (14.0, 12.5)]);
        }
        Icon::Info => {
            pen.circle(12.0, 12.0, 9.0);
            pen.line(&[(12.0, 11.0), (12.0, 16.5)]);
            pen.dot(12.0, 7.8, 1.1);
        }
        Icon::Keyboard => {
            pen.rrect(2.5, 6.0, 21.5, 18.0, 2.0);
            for x in [6.5, 10.0, 13.5, 17.0] {
                pen.dot(x, 10.0, 0.9);
            }
            pen.line(&[(7.5, 14.0), (16.5, 14.0)]);
        }
        Icon::Windows => {
            let q = |x0: f32, y0: f32| {
                p.rect_filled(Rect::from_min_max(pen.pt(x0, y0), pen.pt(x0 + 7.6, y0 + 7.6)), 1.0, color);
            };
            q(3.5, 3.5);
            q(12.9, 3.5);
            q(3.5, 12.9);
            q(12.9, 12.9);
        }
        Icon::Linux => {
            // A friendly penguin silhouette.
            let mut body = pen.arc(12.0, 13.5, 7.0, PI * 0.15, PI * 0.85);
            body.extend(pen.arc(12.0, 8.0, 5.0, PI * 0.95, PI * 2.05));
            pen.closed(&body);
            p.circle_filled(pen.pt(10.2, 8.0), 1.0 * s, color);
            p.circle_filled(pen.pt(13.8, 8.0), 1.0 * s, color);
            pen.line(&[(10.5, 10.5), (12.0, 11.5), (13.5, 10.5)]);
        }
    }
}

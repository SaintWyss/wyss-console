//! Line icons drawn with GSK paths (no icon theme, no files, no fonts): a 24x24 grid scaled to the
//! widget, stroked in the widget's CSS `color` so hover and active states recolor them.

use gtk::prelude::*;
use gtk::{graphene, gsk};

use crate::view::TermView;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icon {
    Terminal,
    Report,
    Grid,
    Palette,
    Settings,
    Folder,
    Keyboard,
    Sidebar,
    Windows,
    Package,
    #[cfg_attr(windows, allow(dead_code))]
    Phone,
    Key,
    Sync,
    Info,
    Map,
    FolderOpen,
    File,
    Chevron,
    Check,
    Close,
    Plus,
    Minus,
}

fn line(b: &gsk::PathBuilder, pts: &[(f32, f32)], k: f32) {
    b.move_to(pts[0].0 * k, pts[0].1 * k);
    for p in &pts[1..] {
        b.line_to(p.0 * k, p.1 * k);
    }
}

fn rrect(b: &gsk::PathBuilder, x: f32, y: f32, w: f32, h: f32, r: f32, k: f32) {
    b.add_rounded_rect(&gsk::RoundedRect::from_rect(graphene::Rect::new(x * k, y * k, w * k, h * k), r * k));
}

/// A slider line with a knob: the line stops at the knob.
fn slider(b: &gsk::PathBuilder, y: f32, knob: f32, k: f32) {
    line(b, &[(4.0, y), (knob - 2.6, y)], k);
    line(b, &[(knob + 2.6, y), (20.0, y)], k);
    b.add_circle(&graphene::Point::new(knob * k, y * k), 2.4 * k);
}

/// (stroked path, dots to fill) for an icon on the 24-unit grid scaled by `k`.
fn paths(icon: Icon, k: f32) -> (gsk::Path, Option<gsk::Path>) {
    let b = gsk::PathBuilder::new();
    let mut dots = None;
    match icon {
        Icon::Terminal => {
            line(&b, &[(5.0, 7.0), (10.5, 12.0), (5.0, 17.0)], k);
            line(&b, &[(13.0, 18.0), (19.0, 18.0)], k);
        }
        Icon::Report => {
            line(&b, &[(3.0, 7.0), (3.0, 19.0), (21.0, 19.0), (21.0, 8.0), (11.5, 8.0), (9.5, 5.0), (3.0, 5.0), (3.0, 7.0)], k);
            line(&b, &[(7.5, 12.0), (16.5, 12.0)], k);
            line(&b, &[(7.5, 15.5), (13.0, 15.5)], k);
        }
        Icon::Grid => {
            for (x, y) in [(4.0, 4.0), (13.5, 4.0), (4.0, 13.5), (13.5, 13.5)] {
                rrect(&b, x, y, 6.5, 6.5, 1.8, k);
            }
        }
        Icon::Settings => {
            slider(&b, 8.0, 15.0, k);
            slider(&b, 16.0, 9.0, k);
        }
        Icon::Palette => {
            b.add_circle(&graphene::Point::new(12.0 * k, 12.0 * k), 8.5 * k);
            let d = gsk::PathBuilder::new();
            for (x, y) in [(8.0, 10.5), (12.0, 7.5), (16.0, 10.5), (8.5, 15.0)] {
                d.add_circle(&graphene::Point::new(x * k, y * k), 1.1 * k);
            }
            dots = Some(d);
        }
        Icon::Folder => line(&b, &[(3.0, 7.0), (3.0, 18.0), (21.0, 18.0), (21.0, 9.0), (11.5, 9.0), (9.5, 6.0), (3.0, 6.0), (3.0, 7.0)], k),
        Icon::Keyboard => {
            rrect(&b, 2.0, 6.0, 20.0, 12.0, 2.5, k);
            for x in [6.0, 10.0, 14.0, 18.0] {
                line(&b, &[(x, 10.0), (x + 0.01, 10.0)], k);
            }
            line(&b, &[(6.0, 14.0), (6.01, 14.0)], k);
            line(&b, &[(9.5, 14.0), (14.5, 14.0)], k);
            line(&b, &[(18.0, 14.0), (18.01, 14.0)], k);
        }
        Icon::Sidebar => {
            rrect(&b, 3.0, 4.5, 18.0, 15.0, 2.5, k);
            line(&b, &[(9.5, 4.5), (9.5, 19.5)], k);
        }
        Icon::Windows => {
            rrect(&b, 3.5, 8.5, 13.0, 11.0, 2.0, k);
            line(&b, &[(8.0, 4.5), (18.5, 4.5), (20.5, 6.5), (20.5, 15.5)], k);
        }
        Icon::Package => {
            line(&b, &[(12.0, 3.5), (20.0, 7.8), (20.0, 16.2), (12.0, 20.5), (4.0, 16.2), (4.0, 7.8), (12.0, 3.5)], k);
            line(&b, &[(4.0, 7.8), (12.0, 12.0), (20.0, 7.8)], k);
            line(&b, &[(12.0, 12.0), (12.0, 20.5)], k);
        }
        Icon::Phone => {
            rrect(&b, 6.5, 3.0, 11.0, 18.0, 2.5, k);
            line(&b, &[(11.0, 17.5), (13.0, 17.5)], k);
        }
        Icon::Key => {
            b.add_circle(&graphene::Point::new(8.0 * k, 15.5 * k), 4.2 * k);
            line(&b, &[(11.0, 12.5), (19.5, 4.0)], k);
            line(&b, &[(16.0, 7.5), (19.0, 10.5)], k);
        }
        Icon::Sync => {
            b.move_to(19.5 * k, 10.0 * k);
            b.svg_arc_to(7.8 * k, 7.8 * k, 0.0, false, false, 5.6 * k, 7.6 * k);
            line(&b, &[(5.2, 3.6), (5.2, 8.0), (9.6, 8.0)], k);
            b.move_to(4.5 * k, 14.0 * k);
            b.svg_arc_to(7.8 * k, 7.8 * k, 0.0, false, false, 18.4 * k, 16.4 * k);
            line(&b, &[(18.8, 20.4), (18.8, 16.0), (14.4, 16.0)], k);
        }
        Icon::Info => {
            b.add_circle(&graphene::Point::new(12.0 * k, 12.0 * k), 8.5 * k);
            line(&b, &[(12.0, 11.5), (12.0, 16.0)], k);
            line(&b, &[(12.0, 8.0), (12.01, 8.0)], k);
        }
        Icon::Map => {
            line(&b, &[(12.0, 3.0), (19.8, 7.5), (19.8, 16.5), (12.0, 21.0), (4.2, 16.5), (4.2, 7.5), (12.0, 3.0)], k);
            b.add_circle(&graphene::Point::new(12.0 * k, 12.0 * k), 3.2 * k);
        }
        Icon::FolderOpen => {
            line(&b, &[(3.5, 18.0), (3.5, 6.5), (9.5, 6.5), (11.5, 9.0), (18.5, 9.0), (18.5, 11.0)], k);
            line(&b, &[(3.5, 18.0), (6.5, 11.0), (22.0, 11.0), (19.0, 18.0), (3.5, 18.0)], k);
        }
        Icon::File => {
            line(&b, &[(6.0, 3.5), (14.0, 3.5), (18.0, 7.5), (18.0, 20.5), (6.0, 20.5), (6.0, 3.5)], k);
            line(&b, &[(14.0, 3.5), (14.0, 7.5), (18.0, 7.5)], k);
        }
        Icon::Chevron => line(&b, &[(9.0, 6.0), (15.0, 12.0), (9.0, 18.0)], k),
        Icon::Check => line(&b, &[(5.0, 12.5), (9.5, 17.0), (19.0, 7.5)], k),
        Icon::Close => {
            line(&b, &[(6.5, 6.5), (17.5, 17.5)], k);
            line(&b, &[(17.5, 6.5), (6.5, 17.5)], k);
        }
        Icon::Plus => {
            line(&b, &[(12.0, 5.5), (12.0, 18.5)], k);
            line(&b, &[(5.5, 12.0), (18.5, 12.0)], k);
        }
        Icon::Minus => line(&b, &[(5.5, 12.0), (18.5, 12.0)], k),
    }
    (b.to_path(), dots.map(|d| d.to_path()))
}

/// An icon widget `size` pixels square.
pub fn widget(icon: Icon, size: i32) -> TermView {
    let v = TermView::plain(move |me, snap, w, h| {
        let k = w.min(h) / 24.0;
        let (path, dots) = paths(icon, k);
        let color = me.color();
        let stroke = gsk::Stroke::new(1.6 * k);
        stroke.set_line_cap(gsk::LineCap::Round);
        stroke.set_line_join(gsk::LineJoin::Round);
        snap.append_stroke(&path, &stroke, &color);
        if let Some(d) = dots {
            snap.append_fill(&d, gsk::FillRule::Winding, &color);
        }
    });
    v.set_size_request(size, size);
    v.set_halign(gtk::Align::Center);
    v.set_valign(gtk::Align::Center);
    v
}

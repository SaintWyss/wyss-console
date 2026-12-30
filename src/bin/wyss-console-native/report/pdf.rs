//! The report on paper: A4 pages with the same drawings, in black on white. The text stays text.
use super::{changed_files, chapter_name, graph, title, with_source};
use crate::i18n::tr;
use crate::t;
use gtk::{gdk, glib, graphene, pango, prelude::*};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use wyss_console::project::report::{Block, Chapter, Cite, Colors, Operation, Table};

const PAPER: (f64, f64) = (595.0, 842.0);
const SIDE: f64 = 48.0;
const TOP: f64 = 48.0;
const WIDE: f64 = PAPER.0 - 2.0 * SIDE;
const TALL: f64 = PAPER.1 - TOP - 56.0;
/// The room of a diagram drawn for an upright page.
const ROOM: (f64, f64) = (800.0, 900.0);
/// The most a drawing takes, so that its heading stays with it.
const DRAWING: f64 = 620.0;
const SANS: &str = "IBM Plex Sans, Inter, Segoe UI, sans-serif";
const MONO: &str = "IBM Plex Mono, Cascadia Mono, Consolas, monospace";

type Draw = Box<dyn Fn(&gtk::Snapshot)>;

/// Something that is never split between two pages. `y` starts at 0.
struct Piece {
    height: f64,
    /// Stays on the page of the next one.
    keep: bool,
    /// Starts a page.
    fresh: bool,
    draw: Draw,
}

/// The page and the height at which each piece goes: (height, keep, fresh).
fn paginate(pieces: &[(f64, bool, bool)], tall: f64) -> Vec<(usize, f64)> {
    let (mut page, mut y) = (0, 0.0);
    let mut together = false;
    pieces.iter().enumerate().map(|(i, &(height, keep, fresh))| {
        let chain = pieces[i..].iter().position(|p| !p.1).map_or(pieces.len(), |n| i + n + 1);
        let needed: f64 = pieces[i..chain].iter().map(|p| p.0).sum();
        if y > 0.0 && (fresh || y + height > tall || (!together && needed <= tall && y + needed > tall)) {
            page += 1;
            y = 0.0;
        }
        together = keep;
        let at = (page, y);
        y += height;
        at
    }).collect()
}

fn black(alpha: f32) -> gdk::RGBA {
    gdk::RGBA::new(0.0, 0.0, 0.0, alpha)
}

fn write(snap: &gtk::Snapshot, layout: &pango::Layout, x: f64, y: f64, color: &gdk::RGBA) {
    snap.save();
    snap.translate(&graphene::Point::new(x as f32, y as f32));
    snap.append_layout(layout, color);
    snap.restore();
}

fn rule(snap: &gtk::Snapshot, y: f64, alpha: f32) {
    snap.append_color(&black(alpha), &graphene::Rect::new(0.0, y as f32, WIDE as f32, 0.6));
}

struct Paper {
    context: pango::Context,
    pieces: Vec<Piece>,
}

impl Paper {
    fn layout(&self, markup: &str, family: &str, size: f64, bold: bool, width: f64) -> pango::Layout {
        let mut font = pango::FontDescription::new();
        font.set_family(family);
        font.set_absolute_size(size * f64::from(pango::SCALE));
        if bold {
            font.set_weight(pango::Weight::Bold);
        }
        let layout = pango::Layout::new(&self.context);
        layout.set_font_description(Some(&font));
        layout.set_width((width * f64::from(pango::SCALE)) as i32);
        layout.set_wrap(pango::WrapMode::WordChar);
        layout.set_markup(markup);
        layout
    }

    fn plain(&self, text: &str, family: &str, size: f64, bold: bool, width: f64) -> pango::Layout {
        self.layout(&glib::markup_escape_text(text), family, size, bold, width)
    }

    fn add(&mut self, height: f64, keep: bool, draw: impl Fn(&gtk::Snapshot) + 'static) {
        self.pieces.push(Piece { height, keep, fresh: false, draw: Box::new(draw) });
    }

    /// A line or paragraph with `after` points below.
    fn line(&mut self, layout: pango::Layout, x: f64, after: f64, keep: bool, alpha: f32) {
        self.add(tall(&layout) + after, keep, move |snap| write(snap, &layout, x, 0.0, &black(alpha)));
    }

    fn chapter(&mut self, chapter: &Chapter, changed: &[String]) {
        let from = self.pieces.len();
        self.line(self.plain(&chapter_name(&chapter.name), SANS, 19.0, true, WIDE), 0.0, 10.0, true, 1.0);
        self.pieces[from].fresh = true;
        if !changed.is_empty() {
            let note = format!("{}: {}", changed_files(changed.len()), changed.join(", "));
            let note = self.plain(&note, SANS, 8.5, false, WIDE);
            note.set_height(-4);
            note.set_ellipsize(pango::EllipsizeMode::End);
            self.line(note, 0.0, 10.0, true, 0.7);
        }
        for (i, block) in chapter.blocks.iter().enumerate() {
            // Not after the last one: at the bottom of a full page it would start an empty one.
            if i > 0 {
                self.add(14.0, false, |_| {});
            }
            self.line(self.plain(title(block), SANS, 12.0, true, WIDE), 0.0, 6.0, true, 1.0);
            match block {
                Block::Text(b) => {
                    if !b.paragraph.is_empty() {
                        self.line(self.plain(&b.paragraph, SANS, 10.0, false, WIDE), 0.0, 6.0, false, 1.0);
                    }
                    for point in &b.points {
                        let markup = with_source(&point.text, &whole(point.cite.as_ref()), point.cite.is_some());
                        let (mark, said) = (self.plain("•", SANS, 10.0, false, 12.0), self.layout(&markup, SANS, 10.0, false, WIDE - 12.0));
                        self.add(tall(&said) + 4.0, false, move |snap| {
                            write(snap, &mark, 0.0, 0.0, &black(1.0));
                            write(snap, &said, 12.0, 0.0, &black(1.0));
                        });
                    }
                }
                Block::Table(b) => self.table(b),
                Block::Graph(b) => self.drawing(graph::graph(&self.context, b, chapter.name == "states", ROOM)),
                Block::Sequence(b) => self.drawing(graph::sequence(&self.context, b)),
                Block::Api(b) => {
                    for fact in &b.protocol {
                        let markup = format!("<b>{}</b>  {}", glib::markup_escape_text(&fact.name), glib::markup_escape_text(&fact.value));
                        self.line(self.layout(&markup, SANS, 9.5, false, WIDE), 0.0, 3.0, false, 1.0);
                    }
                    let mut group = "";
                    for op in &b.operations {
                        if op.group != group {
                            group = &op.group;
                            self.add(8.0, true, |_| {});
                            self.line(self.plain(group, SANS, 11.0, true, WIDE), 0.0, 5.0, true, 1.0);
                        }
                        self.operation(op);
                    }
                }
                Block::Colors(b) => self.colors(b),
            }
        }
    }

    fn table(&mut self, data: &Table) {
        const GAP: f64 = 10.0;
        const SOURCE: f64 = 112.0;
        let own = data.columns.len();
        let first = (WIDE - SOURCE) * if own > 2 { 0.27 } else { 0.34 };
        let rest = (WIDE - SOURCE - first) / (own - 1).max(1) as f64;
        let place = move |column: usize| -> (f64, f64) {
            match column {
                0 => (0.0, first),
                c if c < own => (first + rest * (c - 1) as f64, rest),
                _ => (WIDE - SOURCE, SOURCE),
            }
        };
        let source_name = tr("Source");
        let head: Vec<_> = data.columns.iter().chain([&source_name]).enumerate()
            .map(|(i, name)| self.plain(name, SANS, 9.0, true, place(i).1 - GAP)).collect();
        self.row(head, place, true);
        for (line, row) in data.rows.iter().enumerate() {
            let mut cells: Vec<_> = row.cells.iter().enumerate()
                .map(|(i, cell)| self.plain(cell, SANS, 9.0, i == 0, place(i).1 - GAP)).collect();
            cells.push(self.plain(&whole(row.cite.as_ref()), if row.cite.is_some() { MONO } else { SANS }, 7.0, false, SOURCE));
            self.row(cells, place, false);
            // Nine rows at most: the table goes whole to the next page, under its heading.
            if line + 1 < data.rows.len() && let Some(last) = self.pieces.last_mut() {
                last.keep = true;
            }
        }
    }

    fn row(&mut self, cells: Vec<pango::Layout>, place: impl Fn(usize) -> (f64, f64) + 'static, head: bool) {
        let height = cells.iter().map(tall).fold(0.0, f64::max) + 9.0;
        self.add(height, head, move |snap| {
            for (i, cell) in cells.iter().enumerate() {
                write(snap, cell, place(i).0, 4.0, &black(1.0));
            }
            rule(snap, height - 0.6, if head { 0.7 } else { 0.2 });
        });
    }

    fn operation(&mut self, op: &Operation) {
        let escape = |text: &str| glib::markup_escape_text(text).to_string();
        let mut markup = format!("<span font_family=\"{MONO}\"><b>{}</b></span>\n{}", escape(&op.name), escape(&op.summary));
        for (heading, lines) in [(t!("Parameters"), &op.parameters), (t!("Response"), &op.response), (t!("Errors"), &op.errors)] {
            if !lines.is_empty() {
                markup += &format!("\n<b>{}:</b> {}", escape(&tr(heading)), escape(&lines.join("; ")));
            }
        }
        markup += &format!("\n<span alpha=\"70%\" size=\"smaller\" font_family=\"{MONO}\">{}</span>", escape(&whole(Some(&op.cite))));
        self.line(self.layout(&markup, SANS, 9.0, false, WIDE), 0.0, 8.0, false, 1.0);
    }

    fn colors(&mut self, data: &Colors) {
        for color in &data.colors {
            let value = gdk::RGBA::parse(&color.value).unwrap_or(gdk::RGBA::TRANSPARENT);
            let texts = [
                (24.0, self.plain(&color.name, SANS, 9.5, false, 150.0)),
                (180.0, self.plain(&color.value, MONO, 9.0, false, 70.0)),
                (255.0, self.plain(&whole(Some(&color.cite)), MONO, 7.5, false, WIDE - 255.0)),
            ];
            let height = texts.iter().map(|(_, text)| tall(text)).fold(14.0, f64::max) + 5.0;
            self.add(height, false, move |snap| {
                snap.append_color(&black(0.4), &graphene::Rect::new(0.0, 0.0, 14.0, 14.0));
                snap.append_color(&value, &graphene::Rect::new(0.6, 0.6, 12.8, 12.8));
                for (x, text) in &texts {
                    write(snap, text, *x, 0.0, &black(1.0));
                }
            });
        }
    }

    fn drawing(&mut self, sketch: graph::Sketch) {
        let scale = sketch.scale(WIDE, DRAWING).min(0.8);
        let context = self.context.clone();
        self.add(sketch.height * scale, false, move |snap| {
            snap.save();
            snap.translate(&graphene::Point::new(((WIDE - sketch.width * scale) / 2.0) as f32, 0.0));
            snap.scale(scale as f32, scale as f32);
            (sketch.paint)(&context, snap, &black(1.0));
            snap.restore();
        });
    }
}

fn tall(layout: &pango::Layout) -> f64 {
    f64::from(layout.size().1) / f64::from(pango::SCALE)
}

/// On paper there is nothing to point at: the whole path is written, or the end of a huge one.
fn whole(cite: Option<&Cite>) -> String {
    let Some(cite) = cite else { return tr("Inferred") };
    let hidden = cite.file.chars().count().saturating_sub(200);
    let shown: String = cite.file.chars().skip(hidden).collect();
    format!("{}{shown}:{}", if hidden > 0 { "…" } else { "" }, cite.line)
}

/// GTK does not say when the disk filled up: a complete PDF ends with its mark.
fn complete(path: &Path) -> std::io::Result<bool> {
    let mut file = std::fs::File::open(path)?;
    let length = file.metadata()?.len();
    file.seek(SeekFrom::Start(length.saturating_sub(64)))?;
    let mut end = Vec::new();
    file.take(64).read_to_end(&mut end)?;
    Ok(end.windows(5).any(|w| w == b"%%EOF"))
}

pub fn export(
    owner: &impl IsA<gtk::Widget>, window: Option<&gtk::Window>, name: &str, subtitle: &str,
    chapters: &[Chapter], changed: &[Vec<String>], path: &Path,
) -> Result<(), String> {
    // Its own context: letters go where the font says, not where the screen has a pixel.
    let context = owner.create_pango_context();
    context.set_round_glyph_positions(false);
    let mut paper = Paper { context, pieces: Vec::new() };
    paper.line(paper.plain(name, SANS, 26.0, true, WIDE), 0.0, 2.0, true, 1.0);
    paper.line(paper.plain(subtitle, SANS, 10.0, false, WIDE), 0.0, 22.0, true, 0.7);
    for (i, chapter) in chapters.iter().enumerate() {
        let from = paper.pieces.len();
        paper.chapter(chapter, changed.get(i).map(Vec::as_slice).unwrap_or_default());
        // The first one goes below the name of the project.
        paper.pieces[from].fresh = i > 0;
    }
    let sizes: Vec<_> = paper.pieces.iter().map(|p| (p.height, p.keep, p.fresh)).collect();
    let places = paginate(&sizes, TALL);
    let pages = places.last().map_or(1, |p| p.0 + 1);

    let setup = gtk::PageSetup::new();
    setup.set_paper_size(&gtk::PaperSize::new(Some("iso_a4")));
    let print = gtk::PrintOperation::new();
    print.set_default_page_setup(Some(&setup));
    print.set_use_full_page(true);
    print.set_unit(gtk::Unit::Points);
    print.set_n_pages(pages as i32);
    print.set_export_filename(path);
    let name = name.to_string();
    print.connect_draw_page(move |_, context, page| {
        let snap = gtk::Snapshot::new();
        snap.translate(&graphene::Point::new(SIDE as f32, TOP as f32));
        for (piece, (_, y)) in paper.pieces.iter().zip(&places).filter(|(_, place)| place.0 == page as usize) {
            snap.save();
            snap.translate(&graphene::Point::new(0.0, *y as f32));
            (piece.draw)(&snap);
            snap.restore();
        }
        let foot = paper.plain(&name, SANS, 8.0, false, WIDE / 2.0);
        write(&snap, &foot, 0.0, TALL + 20.0, &black(0.6));
        let number = paper.plain(&format!("{} / {pages}", page + 1), SANS, 8.0, false, 60.0);
        write(&snap, &number, WIDE - f64::from(number.pixel_size().0), TALL + 20.0, &black(0.6));
        if let Some(node) = snap.to_node() {
            node.draw(&context.cairo_context());
        }
    });
    let done = print.run(gtk::PrintOperationAction::Export, window).map_err(|e| e.message().to_string())?;
    if done != gtk::PrintOperationResult::Apply || !complete(path).map_err(|e| e.to_string())? {
        return Err(tr("the file is incomplete"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{complete, paginate};

    #[test]
    fn a_pdf_cut_short_is_not_taken_as_saved() {
        let path = std::env::temp_dir().join(format!("wyss-report-{}.pdf", std::process::id()));
        std::fs::write(&path, b"%PDF-1.7 content\nstartxref\n9\n%%EOF\n").unwrap();
        assert!(complete(&path).unwrap());
        std::fs::write(&path, b"%PDF-1.7 cont").unwrap();
        assert!(!complete(&path).unwrap());
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_heading_stays_with_what_it_names() {
        // It would fit alone at the bottom of the page, but not with the next piece.
        assert_eq!(paginate(&[(70.0, false, false), (20.0, true, false), (30.0, false, false)], 100.0), [(0, 0.0), (1, 0.0), (1, 20.0)]);
        assert_eq!(paginate(&[(50.0, false, false), (20.0, true, false), (30.0, false, false)], 100.0), [(0, 0.0), (0, 50.0), (0, 70.0)]);
        // A chapter starts a page, except where one already starts.
        assert_eq!(paginate(&[(10.0, false, true), (10.0, false, true)], 100.0), [(0, 0.0), (1, 0.0)]);
        // What does not fit together is split, never drawn past the edge.
        assert_eq!(paginate(&[(60.0, true, false), (60.0, false, false)], 100.0), [(0, 0.0), (1, 0.0)]);
    }
}

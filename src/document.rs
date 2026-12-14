use anyhow::{Context as _, Result};
use cairo::{Context, FillRule, Format, ImageSurface, LineCap, LineJoin};
use gtk::pango;

use crate::geometry::{Point, Rect, View};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tool {
    Select,
    Arrow,
    Pen,
    Rectangle,
    Marker,
    Text,
}

pub const COLORS: [(f64, f64, f64); 6] = [
    (1., 0.26, 0.31),
    (1., 0.78, 0.18),
    (0.18, 0.83, 0.57),
    (0.32, 0.64, 1.),
    (1., 1., 1.),
    (0.10, 0.12, 0.15),
];

#[derive(Clone, Copy)]
struct Ink {
    color: usize,
    width: f64,
}

enum Shape {
    Arrow(Point, Point),
    Rectangle(Point, Point),
    Stroke(Vec<Point>, bool),
    Text(Point, String),
}

struct Mark {
    shape: Shape,
    ink: Ink,
}

impl Mark {
    fn draw(&self, cr: &Context) -> Result<()> {
        let (r, g, b) = COLORS[self.ink.color];
        let width = self.ink.width;
        cr.set_source_rgb(r, g, b);
        cr.set_line_width(width);
        cr.set_line_cap(LineCap::Round);
        cr.set_line_join(LineJoin::Round);
        match &self.shape {
            Shape::Arrow(start, tip) => {
                let length = start.distance(*tip);
                if length < 1. {
                    return Ok(());
                }
                let dx = (tip.x - start.x) / length;
                let dy = (tip.y - start.y) / length;
                let head = (width * 4.).clamp(10., 95.).min(length * 0.7);
                let base = Point::new(tip.x - dx * head, tip.y - dy * head);
                let half = head * 0.4;
                cr.move_to(start.x, start.y);
                cr.line_to(
                    base.x + dx * width.min(head) * 0.4,
                    base.y + dy * width.min(head) * 0.4,
                );
                cr.stroke()?;
                cr.move_to(tip.x, tip.y);
                cr.line_to(base.x - dy * half, base.y + dx * half);
                cr.line_to(base.x + dy * half, base.y - dx * half);
                cr.close_path();
                cr.fill()?;
            }
            Shape::Rectangle(a, b) => {
                let rect = Rect::from_points(*a, *b);
                cr.rectangle(rect.x, rect.y, rect.w, rect.h);
                cr.stroke()?;
            }
            Shape::Stroke(points, marker) => {
                if *marker {
                    cr.set_source_rgba(r, g, b, 0.43);
                    cr.set_line_width(width * 3.5);
                }
                let first = points[0];
                cr.move_to(first.x, first.y);
                // A zero-length segment with round caps renders a dot.
                cr.line_to(first.x, first.y);
                for point in &points[1..] {
                    cr.line_to(point.x, point.y);
                }
                cr.stroke()?;
            }
            Shape::Text(at, text) => {
                let layout = pangocairo::functions::create_layout(cr);
                let mut font = pango::FontDescription::from_string("Sans Bold");
                font.set_absolute_size((width * 4.5).clamp(15., 144.) * f64::from(pango::SCALE));
                layout.set_font_description(Some(&font));
                layout.set_text(text);
                cr.move_to(at.x, at.y);
                pangocairo::functions::layout_path(cr, &layout);
                cr.set_source_rgba(0., 0., 0., 0.8);
                cr.set_line_width(3.);
                cr.stroke_preserve()?;
                cr.set_source_rgb(r, g, b);
                cr.fill()?;
            }
        }
        Ok(())
    }

    fn move_to(&mut self, to: Point) {
        match &mut self.shape {
            Shape::Arrow(_, end) | Shape::Rectangle(_, end) => *end = to,
            Shape::Stroke(points, _) if points.last().is_some_and(|p| p.distance(to) >= 0.75) => {
                points.push(to);
            }
            _ => {}
        }
    }
}

pub struct Document {
    image: ImageSurface,
    pub bounds: Rect,
    pub selection: Option<Rect>,
    pub tool: Tool,
    pub color: usize,
    pub width: f64,
    selection_drag: Option<(Point, Point)>,
    draft: Option<Mark>,
    marks: Vec<Mark>,
    redo: Vec<Mark>,
}

impl Document {
    pub fn new(image: ImageSurface, select_all: bool) -> Self {
        let bounds = Rect::from_size(image.width().into(), image.height().into());
        Self {
            image,
            bounds,
            selection: select_all.then_some(bounds),
            tool: if select_all {
                Tool::Arrow
            } else {
                Tool::Select
            },
            color: 0,
            width: 7.,
            selection_drag: None,
            draft: None,
            marks: Vec::new(),
            redo: Vec::new(),
        }
    }

    pub fn begin(&mut self, point: Point) -> bool {
        if !self.bounds.contains(point) {
            return false;
        }
        if self.tool == Tool::Select {
            self.selection_drag = Some((point, point));
            return true;
        }
        if !self.selection.is_some_and(|rect| rect.contains(point)) {
            return false;
        }
        let shape = match self.tool {
            Tool::Arrow => Shape::Arrow(point, point),
            Tool::Rectangle => Shape::Rectangle(point, point),
            Tool::Pen => Shape::Stroke(vec![point], false),
            Tool::Marker => Shape::Stroke(vec![point], true),
            _ => return false,
        };
        self.draft = Some(Mark {
            shape,
            ink: self.ink(),
        });
        true
    }

    pub fn update(&mut self, point: Point) {
        let point = self.bounds.clamp(point);
        if let Some((_, end)) = &mut self.selection_drag {
            *end = point;
        }
        if let Some(draft) = &mut self.draft {
            draft.move_to(point);
        }
    }

    pub fn finish(&mut self, point: Point) {
        self.update(point);
        if let Some((start, end)) = self.selection_drag.take() {
            let rect = Rect::from_points(start, end);
            if rect.w >= 2. && rect.h >= 2. {
                self.replace_selection(rect.pixels());
            }
        }
        if let Some(mark) = self.draft.take() {
            match &mark.shape {
                Shape::Arrow(a, b) | Shape::Rectangle(a, b) if a.distance(*b) < 2. => {}
                _ => self.commit(mark),
            }
        }
    }

    pub fn cancel_drag(&mut self) {
        self.selection_drag = None;
        self.draft = None;
    }

    pub fn select_all(&mut self) {
        self.replace_selection(self.bounds);
    }

    pub fn select_tool(&mut self, tool: Tool) {
        if self.selection.is_none() && tool != Tool::Select {
            return;
        }
        self.cancel_drag();
        if tool == Tool::Select {
            self.clear_marks();
        }
        self.tool = tool;
    }

    fn replace_selection(&mut self, rect: Rect) {
        self.cancel_drag();
        self.clear_marks();
        self.selection = Some(rect);
        self.tool = Tool::Arrow;
    }

    fn clear_marks(&mut self) {
        self.marks.clear();
        self.redo.clear();
    }

    pub fn add_text(&mut self, point: Point, text: &str) {
        let text = text.trim();
        if self.tool == Tool::Text
            && self.selection.is_some_and(|rect| rect.contains(point))
            && !text.is_empty()
        {
            self.commit(Mark {
                shape: Shape::Text(point, text.to_owned()),
                ink: self.ink(),
            });
        }
    }

    fn ink(&self) -> Ink {
        Ink {
            color: self.color,
            width: self.width,
        }
    }

    fn commit(&mut self, mark: Mark) {
        self.marks.push(mark);
        self.redo.clear();
    }

    pub fn undo(&mut self) {
        if let Some(mark) = self.marks.pop() {
            self.redo.push(mark);
        }
    }

    pub fn redo(&mut self) {
        if let Some(mark) = self.redo.pop() {
            self.marks.push(mark);
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.marks.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    fn paint_image(&self, cr: &Context) -> Result<()> {
        cr.set_source_surface(&self.image, 0., 0.)?;
        cr.paint()?;
        Ok(())
    }

    pub fn preview(&self, cr: &Context, view: View) -> Result<()> {
        let View { image, widget } = view;
        cr.set_source_rgb(0.06, 0.07, 0.09);
        cr.paint()?;
        cr.rectangle(widget.x, widget.y, widget.w, widget.h);
        cr.clip();
        cr.translate(widget.x, widget.y);
        cr.scale(widget.w / image.w, widget.h / image.h);
        cr.translate(-image.x, -image.y);
        self.paint_image(cr)?;

        let selection = self
            .selection_drag
            .map(|(a, b)| Rect::from_points(a, b))
            .or(self.selection);
        cr.set_source_rgba(0.02, 0.03, 0.05, 0.54);
        cr.rectangle(0., 0., self.bounds.w, self.bounds.h);
        if let Some(rect) = selection {
            cr.rectangle(rect.x, rect.y, rect.w, rect.h);
        }
        cr.set_fill_rule(FillRule::EvenOdd);
        cr.fill()?;
        cr.set_fill_rule(FillRule::Winding);
        if let Some(rect) = selection {
            cr.save()?;
            cr.rectangle(rect.x, rect.y, rect.w, rect.h);
            cr.clip();
            for mark in self.marks.iter().chain(&self.draft) {
                mark.draw(cr)?;
            }
            cr.restore()?;
            if rect != self.bounds || self.selection_drag.is_some() {
                cr.set_source_rgb(0.42, 0.86, 1.);
                cr.set_line_width(1.5 * image.w / widget.w);
                cr.rectangle(rect.x, rect.y, rect.w, rect.h);
                cr.stroke()?;
            }
        }
        Ok(())
    }

    pub fn png(&self) -> Result<Vec<u8>> {
        let rect = self.selection.context("Сначала выделите область")?;
        let surface = ImageSurface::create(Format::ARgb32, rect.w as i32, rect.h as i32)?;
        let cr = Context::new(&surface)?;
        cr.translate(-rect.x, -rect.y);
        self.paint_image(&cr)?;
        for mark in &self.marks {
            mark.draw(&cr)?;
        }
        let mut bytes = Vec::new();
        surface.write_to_png(&mut bytes)?;
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn crop_includes_marks_across_the_monitor_seam_and_undo_restores_pixels() {
        let image = ImageSurface::create(Format::Rgb24, 200, 80).unwrap();
        let cr = Context::new(&image).unwrap();
        cr.set_source_rgb(0., 0., 1.);
        cr.paint().unwrap();
        cr.set_source_rgb(0., 1., 0.);
        cr.rectangle(100., 0., 100., 80.);
        cr.fill().unwrap();
        let mut doc = Document::new(image, false);
        assert!(doc.begin(Point::new(80., 20.)));
        doc.finish(Point::new(120., 60.));
        let original = doc.png().unwrap();
        assert!(doc.begin(Point::new(83., 36.)));
        doc.finish(Point::new(117., 36.));
        let annotated = doc.png().unwrap();
        let mut cropped = ImageSurface::create_from_png(&mut Cursor::new(&annotated)).unwrap();
        assert_eq!((cropped.width(), cropped.height()), (40, 40));
        let stride = cropped.stride() as usize;
        let pixels = cropped.data().unwrap();
        let pixel = |x: usize, y: usize| {
            let i = y * stride + x * 4;
            u32::from_ne_bytes(pixels[i..i + 4].try_into().unwrap()) & 0x00ff_ffff
        };
        assert_eq!(pixel(0, 0), 0x0000ff);
        assert_eq!(pixel(39, 0), 0x00ff00);
        assert_eq!(pixel(20, 16) >> 16, 255);
        doc.undo();
        assert_eq!(doc.png().unwrap(), original);
        doc.redo();
        assert_eq!(doc.png().unwrap(), annotated);
    }

    #[test]
    fn overlapping_selection_starts_with_clean_pixels_and_history() {
        let image = ImageSurface::create(Format::Rgb24, 120, 80).unwrap();
        let mut doc = Document::new(image.clone(), false);
        assert!(doc.begin(Point::new(10., 10.)));
        doc.finish(Point::new(90., 60.));
        let original = doc.png().unwrap();
        assert!(doc.begin(Point::new(30., 30.)));
        doc.finish(Point::new(75., 45.));
        let annotated = doc.png().unwrap();
        assert_ne!(annotated, original);

        doc.select_tool(Tool::Pen);
        assert_eq!(doc.png().unwrap(), annotated);
        assert!(doc.begin(Point::new(30., 40.)));
        doc.finish(Point::new(65., 40.));
        doc.undo();
        assert!(doc.can_undo() && doc.can_redo());

        doc.select_tool(Tool::Select);
        assert_eq!(doc.png().unwrap(), original);
        let start = Point::new(20., 15.);
        let end = Point::new(100., 65.);
        assert!(doc.begin(start));
        doc.finish(end);
        doc.redo();

        let mut clean = Document::new(image, false);
        assert!(clean.begin(start));
        clean.finish(end);
        assert_eq!(doc.png().unwrap(), clean.png().unwrap());
        assert!(!doc.can_undo() && !doc.can_redo());
    }

    #[test]
    fn selecting_all_discards_region_annotations_and_redo() {
        let image = ImageSurface::create(Format::Rgb24, 120, 80).unwrap();
        let mut doc = Document::new(image.clone(), false);
        assert!(doc.begin(Point::new(10., 10.)));
        doc.finish(Point::new(90., 60.));
        assert!(doc.begin(Point::new(30., 30.)));
        doc.finish(Point::new(75., 45.));
        doc.select_tool(Tool::Text);
        doc.add_text(Point::new(40., 20.), "Заметка");
        doc.undo();
        assert!(doc.can_undo() && doc.can_redo());

        doc.select_all();
        doc.redo();
        let clean = Document::new(image, true);
        assert_eq!(doc.png().unwrap(), clean.png().unwrap());
        assert!(!doc.can_undo() && !doc.can_redo());
    }
}

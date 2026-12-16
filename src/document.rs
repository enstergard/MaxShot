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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CanvasPointer {
    Default,
    Grab,
    Grabbing,
    Rotate,
}

struct SelectionDrag {
    start: Point,
    end: Point,
    frame: Option<Rect>,
}

impl SelectionDrag {
    fn rect(&self, bounds: Rect) -> Rect {
        match self.frame {
            Some(frame) => Rect {
                x: (frame.x + (self.end.x - self.start.x).round())
                    .clamp(bounds.x, bounds.right() - frame.w),
                y: (frame.y + (self.end.y - self.start.y).round())
                    .clamp(bounds.y, bounds.bottom() - frame.h),
                ..frame
            },
            None => Rect::from_points(self.start, self.end),
        }
    }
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
    Text {
        transform: TextTransform,
        layout: pango::Layout,
    },
}

struct Mark {
    shape: Shape,
    ink: Ink,
}

impl Mark {
    fn draw(&self, cr: &Context, text_transform: Option<TextTransform>) -> Result<()> {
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
            Shape::Text { transform, layout } => {
                let transform = text_transform.unwrap_or(*transform);
                let h = transform.frame.h / 2.;
                let w = transform.frame.w / 2.;
                cr.save()?;
                transform.apply(cr);
                cr.rectangle(-w, -h, 2. * w, 2. * h);
                cr.clip();
                cr.move_to(TEXT_PADDING - w, TEXT_PADDING - h);
                pangocairo::functions::layout_path(cr, layout);
                cr.fill()?;
                cr.restore()?;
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

const TEXT_PADDING: f64 = 2.;
const ROTATION_HANDLE_RADIUS: f64 = 6.;
const ROTATION_HANDLE_OFFSET: f64 = 20.;

#[derive(Clone, Copy, PartialEq)]
struct TextTransform {
    frame: Rect,
    angle: f64,
}

impl TextTransform {
    fn center(self) -> Point {
        Point::new(
            self.frame.x + self.frame.w / 2.,
            self.frame.y + self.frame.h / 2.,
        )
    }

    fn apply(self, cr: &Context) {
        let center = self.center();
        cr.translate(center.x, center.y);
        cr.rotate(self.angle);
    }

    fn pointer_angle(self, point: Point) -> f64 {
        let center = self.center();
        (point.y - center.y).atan2(point.x - center.x)
    }

    fn contains(self, point: Point) -> bool {
        let center = self.center();
        let dx = point.x - center.x;
        let dy = point.y - center.y;
        let (sin, cos) = self.angle.sin_cos();
        (dx * cos + dy * sin).abs() <= self.frame.w / 2.
            && (dy * cos - dx * sin).abs() <= self.frame.h / 2.
    }

    fn rotation_handle(self, bounds: Rect) -> (Point, Point) {
        let center = self.center();
        let (sin, cos) = self.angle.sin_cos();
        // Use the nearest available side when a handle would fall outside the image.
        let w = self.frame.w / 2.;
        let h = self.frame.h / 2.;
        let margin = ROTATION_HANDLE_RADIUS;
        let inside = Rect {
            x: bounds.x + margin,
            y: bounds.y + margin,
            w: bounds.w - 2. * margin,
            h: bounds.h - 2. * margin,
        };
        for (x, y, nx, ny) in [
            (0., -h, 0., -1.),
            (0., h, 0., 1.),
            (w, 0., 1., 0.),
            (-w, 0., -1., 0.),
        ] {
            let edge = Point::new(center.x + x * cos - y * sin, center.y + x * sin + y * cos);
            let handle = Point::new(
                edge.x + ROTATION_HANDLE_OFFSET * (nx * cos - ny * sin),
                edge.y + ROTATION_HANDLE_OFFSET * (nx * sin + ny * cos),
            );
            if inside.contains(handle) {
                return (edge, handle);
            }
        }
        let fallback = Point::new(
            center.x + (h + ROTATION_HANDLE_OFFSET) * sin,
            center.y - (h + ROTATION_HANDLE_OFFSET) * cos,
        );
        (center, inside.clamp(fallback))
    }

    fn translated(self, dx: f64, dy: f64) -> Self {
        Self {
            frame: Rect {
                x: self.frame.x + dx,
                y: self.frame.y + dy,
                ..self.frame
            },
            ..self
        }
    }
}

enum TextDrag {
    Place {
        start: Point,
        frame: Rect,
    },
    Transform {
        index: usize,
        start: Point,
        original: TextTransform,
        preview: TextTransform,
        rotate: bool,
    },
}

// Store inverse operations so undo and redo can transform a mark without duplicating it.
enum Edit {
    Remove(usize),
    Insert {
        index: usize,
        mark: Mark,
    },
    TransformText {
        index: usize,
        transform: TextTransform,
    },
}

pub struct Document {
    image: ImageSurface,
    pub bounds: Rect,
    pub selection: Option<Rect>,
    pub tool: Tool,
    pub color: usize,
    pub width: f64,
    selection_drag: Option<SelectionDrag>,
    draft: Option<Mark>,
    text_drag: Option<TextDrag>,
    text_input: Option<Rect>,
    selected_text: Option<usize>,
    marks: Vec<Mark>,
    undo: Vec<Edit>,
    redo: Vec<Edit>,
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
            text_drag: None,
            text_input: None,
            selected_text: None,
            marks: Vec::new(),
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    pub fn begin(&mut self, point: Point) -> bool {
        if !self.bounds.contains(point) {
            return false;
        }
        if self.tool == Tool::Text {
            if self.text_input.is_some() {
                return false;
            }
            if self.begin_text(point) {
                return true;
            }
        }
        let inside = self.selection.is_some_and(|rect| rect.contains(point));
        if self.tool == Tool::Select || !inside {
            let frame = self.movable_selection_at(point);
            if !inside && self.selection.is_some() {
                self.reset_selection();
            }
            self.selection_drag = Some(SelectionDrag {
                start: point,
                end: point,
                frame,
            });
            return true;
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

    fn begin_text(&mut self, point: Point) -> bool {
        if let Some((index, transform)) = self.rotation_target_at(point) {
            self.text_drag = Some(TextDrag::Transform {
                index,
                start: point,
                original: transform,
                preview: transform,
                rotate: true,
            });
            return true;
        }
        let existing = self.text_target_at(point);
        if existing.is_none() && !self.selection.is_some_and(|rect| rect.contains(point)) {
            return false;
        }
        self.selected_text = existing.map(|(index, _)| index);
        self.text_drag = Some(match existing {
            Some((index, transform)) => TextDrag::Transform {
                index,
                start: point,
                original: transform,
                preview: transform,
                rotate: false,
            },
            None => TextDrag::Place {
                start: point,
                frame: Rect::from_points(point, point),
            },
        });
        true
    }

    fn rotation_target_at(&self, point: Point) -> Option<(usize, TextTransform)> {
        self.active_text().filter(|(_, transform)| {
            let (_, handle) = transform.rotation_handle(self.bounds);
            handle.distance(point) <= ROTATION_HANDLE_RADIUS + 3.
        })
    }

    fn text_target_at(&self, point: Point) -> Option<(usize, TextTransform)> {
        self.marks
            .iter()
            .enumerate()
            .rev()
            .find_map(|(index, mark)| match &mark.shape {
                Shape::Text { transform, .. } if transform.contains(point) => {
                    Some((index, *transform))
                }
                _ => None,
            })
    }

    fn movable_selection_at(&self, point: Point) -> Option<Rect> {
        self.selection
            .filter(|rect| *rect != self.bounds && rect.contains(point))
    }

    pub fn canvas_pointer(&self, point: Option<Point>) -> CanvasPointer {
        if self.tool == Tool::Select {
            return match &self.selection_drag {
                Some(drag) if drag.frame.is_some() => CanvasPointer::Grabbing,
                None if point.is_some_and(|point| self.movable_selection_at(point).is_some()) => {
                    CanvasPointer::Grab
                }
                _ => CanvasPointer::Default,
            };
        }
        if self.tool != Tool::Text || self.text_input.is_some() {
            return CanvasPointer::Default;
        }
        match self.text_drag {
            Some(TextDrag::Transform { rotate: true, .. }) => CanvasPointer::Rotate,
            Some(TextDrag::Transform { .. }) => CanvasPointer::Grabbing,
            None if point.is_some_and(|point| self.rotation_target_at(point).is_some()) => {
                CanvasPointer::Rotate
            }
            None if point.is_some_and(|point| self.text_target_at(point).is_some()) => {
                CanvasPointer::Grab
            }
            _ => CanvasPointer::Default,
        }
    }

    fn active_text(&self) -> Option<(usize, TextTransform)> {
        let index = self.selected_text?;
        if let Some(TextDrag::Transform { preview, .. }) = &self.text_drag {
            return Some((index, *preview));
        }
        match &self.marks.get(index)?.shape {
            Shape::Text { transform, .. } => Some((index, *transform)),
            _ => None,
        }
    }

    pub fn update(&mut self, point: Point) {
        let point = self.bounds.clamp(point);
        if let Some(drag) = &mut self.selection_drag {
            drag.end = point;
        }
        if let Some(draft) = &mut self.draft {
            draft.move_to(point);
        }
        if let (Some(drag), Some(selection)) = (&mut self.text_drag, self.selection) {
            match drag {
                TextDrag::Place { start, frame } => {
                    *frame = Rect::from_points(*start, selection.clamp(point));
                }
                TextDrag::Transform {
                    start,
                    original,
                    preview,
                    rotate,
                    ..
                } => {
                    if point == *start {
                        *preview = *original;
                    } else if *rotate {
                        if original.center().distance(point) >= 1. {
                            let angle = original.angle + original.pointer_angle(point)
                                - original.pointer_angle(*start);
                            preview.angle = angle.sin().atan2(angle.cos());
                        }
                    } else {
                        *preview = original.translated(point.x - start.x, point.y - start.y);
                    }
                }
            }
        }
    }

    pub fn finish(&mut self, point: Point) -> bool {
        self.update(point);
        if let Some(drag) = self.selection_drag.take() {
            let rect = drag.rect(self.bounds);
            if rect.w >= 2. && rect.h >= 2. && self.selection != Some(rect) {
                self.replace_selection(rect.pixels());
            }
        }
        if let Some(mark) = self.draft.take() {
            match &mark.shape {
                Shape::Arrow(a, b) | Shape::Rectangle(a, b) if a.distance(*b) < 2. => {}
                _ => self.commit(mark),
            }
        }
        match self.text_drag.take() {
            Some(TextDrag::Transform {
                index,
                original,
                preview,
                ..
            }) if preview != original => {
                self.apply(Edit::TransformText {
                    index,
                    transform: preview,
                });
            }
            Some(TextDrag::Place { frame, .. }) if frame.w >= 12. && frame.h >= 12. => {
                self.text_input = Some(frame.pixels());
                return true;
            }
            _ => {}
        }
        false
    }

    pub fn cancel_drag(&mut self) {
        self.selection_drag = None;
        self.draft = None;
        self.text_drag = None;
        self.cancel_text_input();
    }

    pub fn select_all(&mut self) {
        self.replace_selection(self.bounds);
        self.tool = Tool::Select;
    }

    pub fn select_tool(&mut self, tool: Tool) {
        if self.selection.is_none() && tool != Tool::Select {
            return;
        }
        self.cancel_drag();
        if tool != Tool::Text {
            self.selected_text = None;
        }
        self.tool = tool;
    }

    fn reset_selection(&mut self) {
        self.select_tool(Tool::Select);
        self.selection = None;
        self.clear_marks();
    }

    fn replace_selection(&mut self, rect: Rect) {
        self.cancel_drag();
        self.clear_marks();
        self.selection = Some(rect);
    }

    fn clear_marks(&mut self) {
        self.selected_text = None;
        self.marks.clear();
        self.undo.clear();
        self.redo.clear();
    }

    pub fn cancel_text_input(&mut self) {
        self.text_input = None;
    }

    pub fn add_text(&mut self, text: &str) -> Result<()> {
        let Some(frame) = self.text_input.take() else {
            return Ok(());
        };
        let text = text.trim();
        if text.is_empty() {
            return Ok(());
        }
        let cr = Context::new(&self.image)?;
        let layout = pangocairo::functions::create_layout(&cr);
        layout.set_text(text);
        layout.set_wrap(pango::WrapMode::WordChar);
        let width = frame.w - 2. * TEXT_PADDING;
        let height = frame.h - 2. * TEXT_PADDING;
        let scale = f64::from(pango::SCALE);
        layout.set_width((width * scale) as i32);
        let mut font = pango::FontDescription::from_string("Sans Bold");
        let mut min_size = 1;
        let mut max_size = ((self.width * 4.5).clamp(15., 144.) * 4.) as i32;
        while min_size < max_size {
            let size = (min_size + max_size + 1) / 2;
            font.set_absolute_size(f64::from(size) * scale / 4.);
            layout.set_font_description(Some(&font));
            let (w, h) = layout.pixel_size();
            if f64::from(w) <= width && f64::from(h) <= height {
                min_size = size;
            } else {
                max_size = size - 1;
            }
        }
        font.set_absolute_size(f64::from(min_size) * scale / 4.);
        layout.set_font_description(Some(&font));
        self.commit(Mark {
            shape: Shape::Text {
                transform: TextTransform { frame, angle: 0. },
                layout,
            },
            ink: self.ink(),
        });
        self.selected_text = Some(self.marks.len() - 1);
        Ok(())
    }

    pub fn delete_selected_text(&mut self) -> bool {
        if self.tool != Tool::Text || self.text_input.is_some() {
            return false;
        }
        let Some(index) = self.selected_text else {
            return false;
        };
        self.text_drag = None;
        self.apply(Edit::Remove(index));
        true
    }

    fn ink(&self) -> Ink {
        Ink {
            color: self.color,
            width: self.width,
        }
    }

    fn commit(&mut self, mark: Mark) {
        self.apply(Edit::Insert {
            index: self.marks.len(),
            mark,
        });
    }

    fn apply(&mut self, edit: Edit) {
        self.redo.clear();
        let inverse = self.apply_edit(edit);
        self.undo.push(inverse);
    }

    fn apply_edit(&mut self, edit: Edit) -> Edit {
        match edit {
            Edit::Remove(index) => {
                let mark = self.marks.remove(index);
                self.selected_text = match self.selected_text {
                    Some(selected) if selected == index => None,
                    Some(selected) if selected > index => Some(selected - 1),
                    selection => selection,
                };
                Edit::Insert { index, mark }
            }
            Edit::Insert { index, mark } => {
                self.marks.insert(index, mark);
                if let Some(selected) = &mut self.selected_text
                    && *selected >= index
                {
                    *selected += 1;
                }
                Edit::Remove(index)
            }
            Edit::TransformText { index, transform } => {
                let Shape::Text {
                    transform: current, ..
                } = &mut self.marks[index].shape
                else {
                    unreachable!("transform edit must refer to a text mark");
                };
                Edit::TransformText {
                    index,
                    transform: std::mem::replace(current, transform),
                }
            }
        }
    }

    pub fn undo(&mut self) {
        self.cancel_drag();
        if let Some(edit) = self.undo.pop() {
            let inverse = self.apply_edit(edit);
            self.redo.push(inverse);
        }
    }

    pub fn redo(&mut self) {
        self.cancel_drag();
        if let Some(edit) = self.redo.pop() {
            let inverse = self.apply_edit(edit);
            self.undo.push(inverse);
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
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
            .as_ref()
            .map(|drag| drag.rect(self.bounds))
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
            let active = (self.tool == Tool::Text)
                .then(|| self.active_text())
                .flatten();
            let scale = image.w / widget.w;
            for (index, mark) in self.marks.iter().chain(&self.draft).enumerate() {
                let transform = active
                    .filter(|(target, _)| *target == index)
                    .map(|(_, transform)| transform);
                if self.tool == Tool::Text && matches!(&mark.shape, Shape::Text { .. }) {
                    mark.draw(cr, transform)?;
                } else {
                    cr.save()?;
                    cr.rectangle(rect.x, rect.y, rect.w, rect.h);
                    cr.clip();
                    mark.draw(cr, None)?;
                    cr.restore()?;
                }
            }
            let placing = match self.text_drag {
                Some(TextDrag::Place { frame, .. }) => Some(frame),
                _ => self.text_input,
            };
            if let Some(frame) = placing {
                cr.save()?;
                cr.set_source_rgb(0.42, 0.86, 1.);
                cr.set_line_width(1.5 * scale);
                cr.set_dash(&[4. * scale, 3. * scale], 0.);
                cr.rectangle(frame.x, frame.y, frame.w, frame.h);
                cr.stroke()?;
                cr.restore()?;
            }
            if rect != self.bounds || self.selection_drag.is_some() {
                cr.set_source_rgb(0.42, 0.86, 1.);
                cr.set_line_width(1.5 * scale);
                cr.rectangle(rect.x, rect.y, rect.w, rect.h);
                cr.stroke()?;
            }
            if let Some((_, transform)) = active {
                self.draw_text_controls(cr, transform, scale)?;
            }
        }
        Ok(())
    }

    fn draw_text_controls(&self, cr: &Context, transform: TextTransform, scale: f64) -> Result<()> {
        cr.set_source_rgb(0.42, 0.86, 1.);
        cr.set_line_width(1.5 * scale);
        cr.save()?;
        transform.apply(cr);
        let frame = transform.frame;
        cr.rectangle(-frame.w / 2., -frame.h / 2., frame.w, frame.h);
        cr.stroke()?;
        cr.restore()?;

        let (edge, handle) = transform.rotation_handle(self.bounds);
        cr.move_to(edge.x, edge.y);
        cr.line_to(handle.x, handle.y);
        cr.stroke()?;
        cr.arc(
            handle.x,
            handle.y,
            ROTATION_HANDLE_RADIUS,
            0.,
            std::f64::consts::TAU,
        );
        cr.fill_preserve()?;
        cr.set_source_rgb(0.08, 0.11, 0.16);
        cr.stroke()?;
        Ok(())
    }

    pub fn png(&self) -> Result<Vec<u8>> {
        let rect = self.selection.context("Сначала выделите область")?;
        let surface = ImageSurface::create(Format::ARgb32, rect.w as i32, rect.h as i32)?;
        let cr = Context::new(&surface)?;
        cr.translate(-rect.x, -rect.y);
        self.paint_image(&cr)?;
        for mark in &self.marks {
            mark.draw(&cr, None)?;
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
        doc.select_tool(Tool::Arrow);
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
    fn dragging_selection_moves_the_crop_without_changing_its_size() {
        let image = ImageSurface::create(Format::Rgb24, 200, 80).unwrap();
        let cr = Context::new(&image).unwrap();
        cr.set_source_rgb(0., 0., 1.);
        cr.paint().unwrap();
        cr.set_source_rgb(0., 1., 0.);
        cr.rectangle(100., 0., 100., 80.);
        cr.fill().unwrap();
        let mut doc = Document::new(image, false);

        let start = Point::new(30., 15.);
        let end = Point::new(70., 45.);
        assert!(doc.begin(start));
        doc.finish(end);
        assert!(doc.tool == Tool::Select);
        let original = doc.png().unwrap();
        let grab = Point::new(45., 30.);
        assert_eq!(doc.canvas_pointer(Some(grab)), CanvasPointer::Grab);
        assert_eq!(doc.canvas_pointer(Some(end)), CanvasPointer::Default);

        assert!(doc.begin(grab));
        doc.update(Point::new(180., 70.));
        assert_eq!(doc.canvas_pointer(None), CanvasPointer::Grabbing);
        doc.cancel_drag();
        assert_eq!(doc.png().unwrap(), original);

        assert!(doc.begin(grab));
        doc.finish(Point::new(200., 80.));
        assert_eq!(
            doc.selection,
            Some(Rect::from_points(
                Point::new(160., 50.),
                Point::new(200., 80.)
            ))
        );
        let mut moved =
            ImageSurface::create_from_png(&mut Cursor::new(doc.png().unwrap())).unwrap();
        assert_eq!((moved.width(), moved.height()), (40, 30));
        let pixel = u32::from_ne_bytes(moved.data().unwrap()[..4].try_into().unwrap());
        assert_eq!(pixel & 0x00ff_ffff, 0x00ff00);

        assert!(doc.begin(start));
        doc.finish(end);
        assert_eq!(doc.png().unwrap(), original);
    }

    #[test]
    fn pressing_outside_selection_starts_a_new_crop_and_clears_marks() {
        let image = ImageSurface::create(Format::Rgb24, 200, 80).unwrap();
        let mut doc = Document::new(image, false);
        assert!(doc.begin(Point::new(10., 10.)));
        doc.finish(Point::new(80., 60.));
        doc.select_tool(Tool::Arrow);
        assert!(doc.begin(Point::new(20., 25.)));
        doc.finish(Point::new(65., 40.));
        assert!(doc.can_undo());

        let outside = Point::new(100., 15.);
        assert!(doc.begin(outside));
        assert!(doc.selection.is_none());
        assert!(doc.tool == Tool::Select);
        assert!(!doc.can_undo());
        doc.finish(outside);
        assert!(doc.selection.is_none());

        assert!(doc.begin(outside));
        let end = Point::new(40., 70.);
        doc.finish(end);
        assert_eq!(doc.selection, Some(Rect::from_points(outside, end)));
        assert!(doc.marks.is_empty());
    }

    #[test]
    fn overlapping_selection_starts_with_clean_pixels_and_history() {
        let image = ImageSurface::create(Format::Rgb24, 120, 80).unwrap();
        let mut doc = Document::new(image.clone(), false);
        assert!(doc.begin(Point::new(10., 10.)));
        doc.finish(Point::new(90., 60.));
        let original = doc.png().unwrap();
        doc.select_tool(Tool::Arrow);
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

        let selection = doc.selection;
        doc.select_tool(Tool::Select);
        let click = Point::new(30., 30.);
        assert_eq!(doc.selection, selection);
        assert_eq!(doc.canvas_pointer(Some(click)), CanvasPointer::Grab);
        assert!(doc.begin(click));
        doc.finish(click);
        assert_eq!(doc.png().unwrap(), annotated);
        assert!(doc.can_undo() && doc.can_redo());

        doc.reset_selection();
        assert!(doc.selection.is_none());
        assert!(doc.png().is_err());
        assert!(!doc.can_undo() && !doc.can_redo());
        assert!(doc.begin(click));
        doc.finish(click);
        assert!(doc.selection.is_none());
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
        doc.select_tool(Tool::Arrow);
        assert!(doc.begin(Point::new(30., 30.)));
        doc.finish(Point::new(75., 45.));
        doc.select_tool(Tool::Text);
        assert!(doc.begin(Point::new(40., 20.)));
        assert!(doc.finish(Point::new(80., 49.)));
        doc.add_text("Заметка").unwrap();
        doc.undo();
        assert!(doc.can_undo() && doc.can_redo());

        doc.select_all();
        doc.redo();
        let clean = Document::new(image, true);
        assert_eq!(doc.png().unwrap(), clean.png().unwrap());
        assert!(!doc.can_undo() && !doc.can_redo());
    }

    #[test]
    fn text_fits_its_frame_and_remains_movable_through_undo_and_redo() {
        let image = ImageSurface::create(Format::Rgb24, 240, 160).unwrap();
        let mut doc = Document::new(image, true);
        let unmarked = doc.png().unwrap();
        doc.select_tool(Tool::Text);

        let bottom_right = Point::new(115., 85.);
        assert!(doc.begin(bottom_right));
        assert!(!doc.finish(bottom_right));
        assert!(doc.begin(bottom_right));
        assert!(doc.finish(Point::new(35., 30.)));
        doc.add_text("Текст внутри выбранной рамки").unwrap();
        let original = doc.png().unwrap();
        assert_ne!(original, unmarked);

        let Shape::Text { transform, layout } = &doc.marks[0].shape else {
            panic!("expected text mark");
        };
        assert_eq!(
            transform.frame,
            Rect::from_points(Point::new(35., 30.), bottom_right)
        );
        assert!(layout.line_count() > 1);
        assert!(f64::from(layout.pixel_size().1) <= transform.frame.h - 2. * TEXT_PADDING);

        let grab = Point::new(48., 46.);
        let destination = Point::new(222., 125.);
        assert!(doc.begin(grab));
        doc.update(destination);
        doc.cancel_drag();
        assert_eq!(doc.png().unwrap(), original);

        assert!(doc.begin(grab));
        assert!(!doc.finish(destination));
        let Shape::Text { transform, .. } = &doc.marks[0].shape else {
            panic!("expected text mark");
        };
        assert_eq!(transform.frame.x, 209.);
        assert_eq!(transform.frame.y, 109.);
        let moved = doc.png().unwrap();
        assert_ne!(moved, original);

        doc.undo();
        assert_eq!(doc.png().unwrap(), original);
        doc.undo();
        assert_eq!(doc.png().unwrap(), unmarked);
        doc.redo();
        assert_eq!(doc.png().unwrap(), original);
        doc.redo();
        assert_eq!(doc.png().unwrap(), moved);
    }

    #[test]
    fn deleting_selected_text_preserves_later_marks_and_their_history() {
        let image = ImageSurface::create(Format::Rgb24, 240, 160).unwrap();
        let mut doc = Document::new(image, true);
        doc.select_tool(Tool::Text);

        let first = Point::new(25., 35.);
        assert!(doc.begin(first));
        assert!(doc.finish(Point::new(145., 95.)));
        assert!(!doc.delete_selected_text());
        doc.add_text("First").unwrap();
        let original = doc.png().unwrap();
        let moved_to = Point::new(45., 45.);
        assert!(doc.begin(first));
        assert!(!doc.finish(moved_to));
        let moved = doc.png().unwrap();
        assert_ne!(original, moved);

        let second = Point::new(220., 125.);
        assert!(doc.begin(second));
        assert!(doc.finish(Point::new(120., 60.)));
        doc.add_text("Second").unwrap();
        let both = doc.png().unwrap();

        assert!(doc.begin(moved_to));
        assert!(!doc.finish(moved_to));
        assert!(doc.delete_selected_text());
        assert!(!doc.delete_selected_text());
        assert_eq!(doc.marks.len(), 1);
        assert_eq!(doc.canvas_pointer(Some(moved_to)), CanvasPointer::Default);
        let remaining = doc.png().unwrap();
        assert_ne!(remaining, both);

        let second_grab = Point::new(185., 85.);
        assert!(doc.begin(second_grab));
        assert!(!doc.finish(second_grab));
        assert_eq!(doc.selected_text, Some(0));
        doc.undo();
        assert_eq!(doc.png().unwrap(), both);
        assert_eq!(doc.selected_text, Some(1));
        doc.redo();
        assert_eq!(doc.png().unwrap(), remaining);
        assert_eq!(doc.selected_text, Some(0));
        doc.undo();
        doc.undo();
        assert_eq!(doc.png().unwrap(), moved);
        doc.undo();
        assert_eq!(doc.png().unwrap(), original);
    }

    #[test]
    fn text_rotates_around_its_center_and_exports_without_controls_or_outline() {
        let image = ImageSurface::create(Format::Rgb24, 240, 180).unwrap();
        let cr = Context::new(&image).unwrap();
        cr.set_source_rgb(1., 1., 1.);
        cr.paint().unwrap();
        let mut doc = Document::new(image, false);
        assert!(doc.begin(Point::new(10., 50.)));
        doc.finish(Point::new(225., 165.));
        doc.select_tool(Tool::Text);
        assert!(doc.begin(Point::new(70., 54.)));
        assert!(doc.finish(Point::new(170., 100.)));
        doc.add_text("MaxShot").unwrap();
        let original = doc.png().unwrap();

        let (_, before) = doc.active_text().unwrap();
        let (_, handle) = before.rotation_handle(doc.bounds);
        assert!(!doc.selection.unwrap().contains(handle));
        let center = before.center();
        assert!(doc.begin(handle));
        assert!(!doc.finish(Point::new(center.x + 43., center.y)));
        let (_, after) = doc.active_text().unwrap();
        assert_eq!(after.center(), center);
        assert!((after.angle - std::f64::consts::FRAC_PI_2).abs() < 1e-10);
        assert!(after.contains(Point::new(center.x, center.y + 35.)));
        assert!(!after.contains(Point::new(center.x + 35., center.y)));

        let rotated = doc.png().unwrap();
        assert_ne!(rotated, original);
        let mut surface = ImageSurface::create_from_png(&mut Cursor::new(&rotated)).unwrap();
        for pixel in surface.data().unwrap().chunks_exact(4) {
            // Both the white background and red glyphs have a full red channel.
            let rgb = u32::from_ne_bytes(pixel.try_into().unwrap());
            assert_eq!(rgb & 0x00ff_0000, 0x00ff_0000);
        }

        doc.undo();
        assert_eq!(doc.png().unwrap(), original);
        doc.redo();
        assert_eq!(doc.png().unwrap(), rotated);
    }

    #[test]
    fn text_frame_can_cross_the_capture_edge_and_be_grabbed_outside_it() {
        let image = ImageSurface::create(Format::Rgb24, 360, 240).unwrap();
        let mut doc = Document::new(image, false);
        let start = Point::new(30., 40.);
        let end = Point::new(210., 160.);
        assert!(doc.begin(start));
        doc.finish(end);
        let clean = doc.png().unwrap();
        doc.select_tool(Tool::Text);
        assert!(doc.begin(start));
        assert!(doc.finish(end));
        doc.add_text("Large text frame").unwrap();
        let original = doc.png().unwrap();

        let (_, transform) = doc.active_text().unwrap();
        let (_, handle) = transform.rotation_handle(doc.bounds);
        assert_eq!(doc.canvas_pointer(Some(handle)), CanvasPointer::Rotate);
        assert_eq!(
            doc.canvas_pointer(Some(transform.center())),
            CanvasPointer::Grab
        );
        assert_eq!(
            doc.canvas_pointer(Some(Point::new(1., 1.))),
            CanvasPointer::Default
        );

        let inside = Point::new(80., 75.);
        let outside = Point::new(300., 95.);
        assert!(doc.begin(inside));
        assert_eq!(doc.canvas_pointer(Some(handle)), CanvasPointer::Grabbing);
        assert!(!doc.finish(outside));
        let (_, moved) = doc.active_text().unwrap();
        assert_eq!(moved.frame.x, 250.);
        assert_eq!(moved.frame.y, 60.);
        assert_eq!(doc.png().unwrap(), clean);

        let (_, handle) = moved.rotation_handle(doc.bounds);
        assert_eq!(doc.canvas_pointer(Some(handle)), CanvasPointer::Rotate);
        assert_eq!(doc.canvas_pointer(Some(outside)), CanvasPointer::Grab);
        assert!(doc.begin(handle));
        assert_eq!(doc.canvas_pointer(None), CanvasPointer::Rotate);
        doc.cancel_drag();

        assert!(doc.begin(outside));
        assert!(!doc.finish(inside));
        assert_eq!(doc.png().unwrap(), original);
    }
}

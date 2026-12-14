#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    pub fn distance(self, other: Self) -> f64 {
        (self.x - other.x).hypot(self.y - other.y)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn from_points(a: Point, b: Point) -> Self {
        Self {
            x: a.x.min(b.x),
            y: a.y.min(b.y),
            w: (a.x - b.x).abs(),
            h: (a.y - b.y).abs(),
        }
    }

    pub fn right(self) -> f64 {
        self.x + self.w
    }

    pub fn bottom(self) -> f64 {
        self.y + self.h
    }

    pub fn union(self, other: Self) -> Self {
        Self::from_points(
            Point::new(self.x.min(other.x), self.y.min(other.y)),
            Point::new(
                self.right().max(other.right()),
                self.bottom().max(other.bottom()),
            ),
        )
    }

    pub fn contains(self, point: Point) -> bool {
        point.x >= self.x && point.x < self.right() && point.y >= self.y && point.y < self.bottom()
    }

    pub fn clamp(self, point: Point) -> Point {
        Point::new(
            point.x.clamp(self.x, self.right()),
            point.y.clamp(self.y, self.bottom()),
        )
    }

    pub fn pixels(self) -> Self {
        Self::from_points(
            Point::new(self.x.floor(), self.y.floor()),
            Point::new(self.right().ceil(), self.bottom().ceil()),
        )
    }

    pub fn from_size(width: f64, height: f64) -> Self {
        Self {
            x: 0.,
            y: 0.,
            w: width,
            h: height,
        }
    }
}

// Maps a rectangle in image pixels to a rectangle in one window's coordinates.
#[derive(Clone, Copy)]
pub struct View {
    pub image: Rect,
    pub widget: Rect,
}

impl View {
    pub fn monitor(desktop: Rect, monitor: Rect, image: Rect, widget: Rect) -> Self {
        let sx = image.w / desktop.w;
        let sy = image.h / desktop.h;
        Self {
            image: Rect {
                x: (monitor.x - desktop.x) * sx,
                y: (monitor.y - desktop.y) * sy,
                w: monitor.w * sx,
                h: monitor.h * sy,
            },
            widget,
        }
    }

    pub fn fit(image: Rect, widget: Rect) -> Self {
        let scale = (widget.w / image.w).min(widget.h / image.h);
        let w = image.w * scale;
        let h = image.h * scale;
        Self {
            image,
            widget: Rect {
                x: (widget.w - w) / 2.,
                y: (widget.h - h) / 2.,
                w,
                h,
            },
        }
    }

    pub fn point(self, x: f64, y: f64) -> Point {
        Point::new(
            self.image.x + (x - self.widget.x) * self.image.w / self.widget.w,
            self.image.y + (y - self.widget.y) * self.image.h / self.widget.h,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_across_offset_monitors_at_fractional_scale() {
        let left = Rect {
            x: -1920.,
            y: 200.,
            w: 1920.,
            h: 1080.,
        };
        let right = Rect::from_size(2048., 1152.);
        let desktop = left.union(right);
        let image = Rect::from_size(4960., 1600.);
        let first = View::monitor(desktop, left, image, Rect::from_size(left.w, left.h));
        let second = View::monitor(desktop, right, image, Rect::from_size(right.w, right.h));
        let start = first.point(1800., 100.);
        let end = first.point(2060., 200.);
        assert_eq!(end, second.point(140., 400.));
        assert_eq!(
            Rect::from_points(start, end).pixels(),
            Rect {
                x: 2250.,
                y: 375.,
                w: 325.,
                h: 125.,
            }
        );
    }
}

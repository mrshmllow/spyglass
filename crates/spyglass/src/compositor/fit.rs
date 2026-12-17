use backend_kdl::schema::AnchorPosition;
use smithay::utils::{Point, Rectangle, Size};

pub struct Fit<T> {
    pub dst: Rectangle<i32, T>,
}

impl<T> Fit<T> {
    /// Puts the guest centered in the host, does not scale.
    pub fn centered(host: Size<i32, T>, guest: Size<i32, T>) -> Self {
        let x = (host.w - guest.w).div_euclid(2);
        let y = (host.h - guest.h).div_euclid(2);
        Self {
            dst: Rectangle::new(Point::new(x, y), guest),
        }
    }

    /// Host-local -> guest-local. None if the point is outside the geust.
    pub fn host_to_guest(&self, point: Point<f64, T>) -> Option<Point<f64, T>> {
        let u = point.x - f64::from(self.dst.loc.x);
        let v = point.y - f64::from(self.dst.loc.y);
        let (w, h) = (f64::from(self.dst.size.w), f64::from(self.dst.size.h));

        ((0.0..w).contains(&u) && (0.0..h).contains(&v)).then(|| Point::new(u, v))
    }

    /// Guest-local -> host-local
    pub fn guest_to_host(&self, point: Point<f64, T>) -> Point<f64, T> {
        let u = point.x.clamp(0.0, f64::from(self.dst.size.w));
        let v = point.y.clamp(0.0, f64::from(self.dst.size.h));
        Point::new(u + f64::from(self.dst.loc.x), v + f64::from(self.dst.loc.y))
    }
}

#[derive(Clone, Copy)]
pub enum Align {
    Start,
    Center,
    End,
}

impl Align {
    const fn offset(self, free: i32) -> i32 {
        match self {
            Self::Start => 0,
            Self::Center => free / 2,
            Self::End => free,
        }
    }

    /// Returns the `(Horizontal, Vertical)` alignment pair corresponding to `anchor`.
    /// For example, `TopRight` -> `(End, Start)` and `Left` -> `(Start, Center)`.
    #[must_use]
    pub const fn from_anchor(anchor: AnchorPosition) -> (Self, Self) {
        match anchor {
            AnchorPosition::TopLeft => (Self::Start, Self::Start),
            AnchorPosition::Top => (Self::Center, Self::Start),
            AnchorPosition::TopRight => (Self::End, Self::Start),
            AnchorPosition::Left => (Self::Start, Self::Center),
            AnchorPosition::Right => (Self::End, Self::Center),
            AnchorPosition::BottomLeft => (Self::Start, Self::End),
            AnchorPosition::BottomRight => (Self::End, Self::End),
            AnchorPosition::Bottom => (Self::Center, Self::End),
            AnchorPosition::Center => (Self::Center, Self::Center),
        }
    }
}

/// Accepts a Horizontal Vertical alignment pair
pub fn anchor<H>(
    alignment_pair: (Align, Align),
    outer: Rectangle<i32, H>,
    inner: Size<i32, H>,
) -> Rectangle<i32, H> {
    let free = outer.size.to_point() - inner.to_point();
    let offset = Point::from((
        alignment_pair.0.offset(free.x),
        alignment_pair.1.offset(free.y),
    ));

    Rectangle::new(outer.loc + offset, inner)
}

pub fn retag<A, B>(s: Size<i32, A>) -> Size<i32, B> {
    let (w, h): (i32, i32) = s.into();
    Size::from((w, h))
}

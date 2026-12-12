use smithay::utils::{Logical, Point, Scale};

#[derive(Default)]
pub struct RelativeMotionScaler {
    delta_rem: Point<f64, Logical>,
    unaccel_rem: Point<f64, Logical>,
}

// This struct is referenced from waywall code:
//
// "Boat eye relies on precise cursor positioning. Sending relative pointer motion events with
// non-whole number values will cause boat eye to not work correctly."
impl RelativeMotionScaler {
    pub(crate) const fn reset(&mut self) {
        self.delta_rem = Point::new(0.0, 0.0);
        self.unaccel_rem = Point::new(0.0, 0.0);
    }

    /// Scales relative motion and truncates to whole integers.
    ///
    /// We carry the fractional remainder across events.
    ///
    /// Returns `None` if all axes truncate to zero.
    pub(crate) fn scale(
        &mut self,
        delta: Point<f64, Logical>,
        delta_unaccel: Point<f64, Logical>,
        sens: Scale<f64>,
    ) -> Option<(Point<f64, Logical>, Point<f64, Logical>)> {
        let delta = Self::accumulate(delta.upscale(sens), &mut self.delta_rem);
        let delta_unaccel = Self::accumulate(delta_unaccel.upscale(sens), &mut self.unaccel_rem);

        if delta.x == 0.0 && delta.y == 0.0 && delta_unaccel.x == 0.0 && delta_unaccel.y == 0.0 {
            return None;
        }

        Some((delta, delta_unaccel))
    }

    fn accumulate(
        scaled: Point<f64, Logical>,
        rem: &mut Point<f64, Logical>,
    ) -> Point<f64, Logical> {
        Point::new(
            Self::trunc_axis(scaled.x, &mut rem.x),
            Self::trunc_axis(scaled.y, &mut rem.y),
        )
    }

    fn trunc_axis(scaled: f64, rem: &mut f64) -> f64 {
        let total = scaled + *rem;

        if !total.is_finite() {
            *rem = 0.0;

            return 0.0;
        }

        let whole = total
            .trunc()
            .clamp(f64::from(i32::MIN / 256), f64::from(i32::MAX / 256));

        *rem = total - whole;
        whole
    }
}

use smithay::{
    backend::input::ButtonState,
    input::pointer::{
        AxisFrame, ButtonEvent, GestureHoldBeginEvent, GestureHoldEndEvent, GesturePinchBeginEvent,
        GesturePinchEndEvent, GesturePinchUpdateEvent, GestureSwipeBeginEvent,
        GestureSwipeEndEvent, GestureSwipeUpdateEvent, GrabStartData, MotionEvent, PointerGrab,
        PointerInnerHandle, RelativeMotionEvent,
    },
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Physical, Point},
};

use crate::compositor::guest::Guest;

pub struct MoveOverlayGrab {
    pub surface: WlSurface,
    pub start_data: GrabStartData<Guest>,
    pub initial_window_pos: Point<i32, Physical>,
}

impl PointerGrab<Guest> for MoveOverlayGrab {
    fn motion(
        &mut self,
        data: &mut Guest,
        handle: &mut PointerInnerHandle<'_, Guest>,
        _focus: Option<(WlSurface, Point<f64, Logical>)>,
        event: &MotionEvent,
    ) {
        // keep pointer location updated while suppressing surface focus during the drag
        handle.motion(data, None, event);

        let delta = event.location - self.start_data.location;

        #[expect(clippy::cast_possible_truncation)]
        let new_pos = Point::<i32, Physical>::new(
            self.initial_window_pos.x + delta.x.round() as i32,
            self.initial_window_pos.y + delta.y.round() as i32,
        );

        let Some(window) = data
            .windows
            .iter_mut()
            .find(|w| w.is_surface(&self.surface))
        else {
            handle.unset_grab(self, data, event.serial, event.time, false);
            return;
        };

        window.set_position(new_pos);

        if let Some((_, ref mut origin)) = self.start_data.focus {
            *origin = new_pos.to_f64().to_logical(1.0);
        }

        data.dirty = true;
    }

    fn relative_motion(
        &mut self,
        data: &mut Guest,
        handle: &mut PointerInnerHandle<'_, Guest>,
        focus: Option<(WlSurface, Point<f64, Logical>)>,
        event: &RelativeMotionEvent,
    ) {
        handle.relative_motion(data, focus, event);
    }

    fn button(
        &mut self,
        data: &mut Guest,
        handle: &mut PointerInnerHandle<'_, Guest>,
        event: &ButtonEvent,
    ) {
        handle.button(data, event);

        if event.button == self.start_data.button && event.state == ButtonState::Released {
            let restore_focus = data.windows.iter().any(|w| w.is_surface(&self.surface));
            handle.unset_grab(self, data, event.serial, event.time, restore_focus);
        }
    }

    fn axis(
        &mut self,
        data: &mut Guest,
        handle: &mut PointerInnerHandle<'_, Guest>,
        details: AxisFrame,
    ) {
        handle.axis(data, details);
    }

    fn frame(&mut self, data: &mut Guest, handle: &mut PointerInnerHandle<'_, Guest>) {
        handle.frame(data);
    }

    fn gesture_swipe_begin(
        &mut self,
        data: &mut Guest,
        handle: &mut PointerInnerHandle<'_, Guest>,
        event: &GestureSwipeBeginEvent,
    ) {
        handle.gesture_swipe_begin(data, event);
    }

    fn gesture_swipe_update(
        &mut self,
        data: &mut Guest,
        handle: &mut PointerInnerHandle<'_, Guest>,
        event: &GestureSwipeUpdateEvent,
    ) {
        handle.gesture_swipe_update(data, event);
    }

    fn gesture_swipe_end(
        &mut self,
        data: &mut Guest,
        handle: &mut PointerInnerHandle<'_, Guest>,
        event: &GestureSwipeEndEvent,
    ) {
        handle.gesture_swipe_end(data, event);
    }

    fn gesture_pinch_begin(
        &mut self,
        data: &mut Guest,
        handle: &mut PointerInnerHandle<'_, Guest>,
        event: &GesturePinchBeginEvent,
    ) {
        handle.gesture_pinch_begin(data, event);
    }

    fn gesture_pinch_update(
        &mut self,
        data: &mut Guest,
        handle: &mut PointerInnerHandle<'_, Guest>,
        event: &GesturePinchUpdateEvent,
    ) {
        handle.gesture_pinch_update(data, event);
    }

    fn gesture_pinch_end(
        &mut self,
        data: &mut Guest,
        handle: &mut PointerInnerHandle<'_, Guest>,
        event: &GesturePinchEndEvent,
    ) {
        handle.gesture_pinch_end(data, event);
    }

    fn gesture_hold_begin(
        &mut self,
        data: &mut Guest,
        handle: &mut PointerInnerHandle<'_, Guest>,
        event: &GestureHoldBeginEvent,
    ) {
        handle.gesture_hold_begin(data, event);
    }

    fn gesture_hold_end(
        &mut self,
        data: &mut Guest,
        handle: &mut PointerInnerHandle<'_, Guest>,
        event: &GestureHoldEndEvent,
    ) {
        handle.gesture_hold_end(data, event);
    }

    fn start_data(&self) -> &GrabStartData<Guest> {
        &self.start_data
    }

    fn unset(&mut self, _data: &mut Guest) {}
}

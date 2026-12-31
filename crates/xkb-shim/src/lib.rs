#![cfg_attr(panic = "abort", no_std)]

use core::ffi::{c_char, c_int, c_uint, c_void};

// https://gitlab.freedesktop.org/xorg/lib/libx11/-/blob/master/man/xkb/XkbGetKeyboardByName.man#L202
// https://gitlab.freedesktop.org/xorg/proto/xorgproto/-/blob/master/include/X11/extensions/XKB.h#L730
const XKB_GBN_GEOMETRY_MASK: c_uint = 1 << 6;

const RTLD_NEXT: *mut c_void = (-1isize) as *mut c_void;
const RTLD_LAZY: c_int = 0x1;
const RTLD_NOLOAD: c_int = 0x4;

unsafe extern "C" {
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dlopen(file: *const c_char, mode: c_int) -> *mut c_void;
}

type RealXkbGetKeyboard = unsafe extern "C" fn(*mut c_void, c_uint, c_uint) -> *mut c_void;

// Forwarding this function https://gitlab.freedesktop.org/xorg/lib/libx11/-/blob/master/src/xkb/XKBGetByName.c#L223
// however we strip the `XKB_GBN_GEOMETRY_MASK` from the `which` mask.
//
// This exists because xwayland strips the geometry, causing this call to fail in libuiohook,
// https://github.com/kwhat/libuiohook/blob/6b79eff65e144325d1103cc422cc1fea8246ab21/src/x11/input_helper.c#L1876,
// subsequently causing Ninjabrain Bot to fail it's jnativehook initialisation.
#[unsafe(no_mangle)]
#[expect(clippy::missing_safety_doc)]
pub unsafe extern "C" fn XkbGetKeyboard(
    dpy: *mut c_void,
    which: c_uint,
    device_spec: c_uint,
) -> *mut c_void {
    let mut ptr = unsafe { dlsym(RTLD_NEXT, c"XkbGetKeyboard".as_ptr()) };

    // fallback if RTLD_NEXT returned NULL. This is for when libX11 was loaded with RTLD_LOCAL.
    if ptr.is_null() {
        // RTLD_NEXT cannot search a libX11 loaded with RTLD_LOCAL.
        // RTLD_NOLOAD returns only a libX11 that is already loaded.
        let handle = unsafe { dlopen(c"libX11.so.6".as_ptr(), RTLD_LAZY | RTLD_NOLOAD) };

        if !handle.is_null() {
            ptr = unsafe { dlsym(handle, c"XkbGetKeyboard".as_ptr()) };
        }
    }

    if ptr.is_null() {
        return core::ptr::null_mut();
    }

    let real: RealXkbGetKeyboard = unsafe { core::mem::transmute(ptr) };

    unsafe { real(dpy, which & !XKB_GBN_GEOMETRY_MASK, device_spec) }
}

#[cfg(panic = "abort")]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    unsafe extern "C" {
        fn abort() -> !;
    }

    unsafe { abort() }
}

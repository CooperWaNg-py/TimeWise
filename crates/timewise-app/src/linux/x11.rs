//! X11 idle time from the MIT-SCREEN-SAVER extension (libXss, dlopened).

use std::ptr;
use x11_dl::xlib::{Display, Xlib};
use x11_dl::xss::{XScreenSaverInfo, Xss};

pub struct XssIdle {
    xlib: Xlib,
    xss: Xss,
    display: *mut Display,
    info: *mut XScreenSaverInfo,
}

// SAFETY: the display connection and info buffer are owned exclusively by
// this value and only used through &mut self, never concurrently.
unsafe impl Send for XssIdle {}

impl XssIdle {
    pub fn open() -> Option<Self> {
        let xlib = Xlib::open().ok()?;
        let xss = Xss::open().ok()?;
        // SAFETY: plain Xlib/Xss calls; every pointer is checked before use and
        // released in Drop (or right here on failure).
        unsafe {
            let display = (xlib.XOpenDisplay)(ptr::null());
            if display.is_null() {
                return None;
            }
            let (mut event_base, mut error_base) = (0, 0);
            let info = if (xss.XScreenSaverQueryExtension)(display, &mut event_base, &mut error_base) != 0 {
                (xss.XScreenSaverAllocInfo)()
            } else {
                ptr::null_mut()
            };
            if info.is_null() {
                (xlib.XCloseDisplay)(display);
                return None;
            }
            Some(XssIdle { xlib, xss, display, info })
        }
    }

    pub fn idle_seconds(&mut self) -> Option<f64> {
        // SAFETY: display and info are valid for the lifetime of self.
        unsafe {
            let root = (self.xlib.XDefaultRootWindow)(self.display);
            if (self.xss.XScreenSaverQueryInfo)(self.display, root, self.info) == 0 {
                return None;
            }
            Some((*self.info).idle as f64 / 1000.0)
        }
    }
}

impl Drop for XssIdle {
    fn drop(&mut self) {
        // SAFETY: both pointers were allocated in open() and are freed once.
        unsafe {
            (self.xlib.XFree)(self.info.cast());
            (self.xlib.XCloseDisplay)(self.display);
        }
    }
}

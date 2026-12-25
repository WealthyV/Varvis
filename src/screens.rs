//! Which display is worked on. The model sees one display at a time, and its
//! points are on that one. It is the main display unless a full-duplex call
//! follows the window it works in to another.

use parking_lot::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Screen {
    pub id: u32,
    /// In points; the main display's top left corner is (0, 0), so a display
    /// above or to the left of it has a negative one.
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Screen {
    fn has(&self, p: (f64, f64)) -> bool {
        (self.x..self.x + self.w).contains(&p.0) && (self.y..self.y + self.h).contains(&p.1)
    }
}

/// None: the main display.
static OTHER: Mutex<Option<Screen>> = Mutex::new(None);
/// Its id again (0 for the main display), for the capture loop.
static ID: AtomicU32 = AtomicU32::new(0);

fn set(s: Option<Screen>) {
    *OTHER.lock() = s;
    ID.store(s.map_or(0, |s| s.id), Ordering::SeqCst);
}

/// The display that isn't the main one, if one is worked on.
pub fn other_id() -> Option<u32> {
    Some(ID.load(Ordering::SeqCst)).filter(|id| *id != 0)
}

/// The top left corner of the display that is worked on.
pub fn origin() -> (f64, f64) {
    OTHER.lock().map_or((0.0, 0.0), |s| (s.x, s.y))
}

/// Its size, when it isn't the main one.
pub fn other_size() -> Option<(i32, i32)> {
    OTHER.lock().map(|s| (s.w.round() as i32, s.h.round() as i32))
}

/// The display that is worked on, as (x, y, width, height) on the desktop.
#[cfg(target_os = "macos")]
pub fn bounds() -> Option<(f64, f64, f64, f64)> {
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Rect([f64; 4]);
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGMainDisplayID() -> u32;
        fn CGDisplayBounds(id: u32) -> Rect;
    }
    let Rect([x, y, w, h]) = unsafe { CGDisplayBounds(other_id().unwrap_or_else(|| CGMainDisplayID())) };
    (w > 0.0 && h > 0.0).then_some((x, y, w, h))
}

#[cfg(not(target_os = "macos"))]
pub fn bounds() -> Option<(f64, f64, f64, f64)> {
    None
}

/// Back to the main display.
pub fn reset() {
    set(None);
}

/// Work on the display that has `p`, a point on the desktop. True when that
/// is another one than before.
pub fn follow(p: (f64, f64)) -> bool {
    let now = *OTHER.lock();
    if now.is_some_and(|s| s.has(p)) {
        return false;
    }
    let all: Vec<(Screen, bool)> = xcap::Monitor::all()
        .unwrap_or_default()
        .iter()
        .filter_map(|m| {
            let s = Screen {
                id: m.id().ok()?,
                x: m.x().ok()? as f64,
                y: m.y().ok()? as f64,
                w: m.width().ok()? as f64,
                h: m.height().ok()? as f64,
            };
            Some((s, m.is_primary().unwrap_or(false)))
        })
        .collect();
    let Some(next) = pick(&all, p) else { return false };
    if next.map(|s| s.id) == now.map(|s| s.id) {
        return false;
    }
    log::info!("screens: working on {}", next.map_or("the main display".into(), |s| format!("{s:?}")));
    set(next);
    true
}

/// The display with `p`: Some(None) for the main one, None for no display.
fn pick(all: &[(Screen, bool)], p: (f64, f64)) -> Option<Option<Screen>> {
    let (s, main) = all.iter().find(|(s, _)| s.has(p))?;
    Some((!main).then_some(*s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_is_on_the_display_with_its_middle() {
        let main = Screen { id: 1, x: 0.0, y: 0.0, w: 1728.0, h: 1117.0 };
        let above = Screen { id: 2, x: 0.0, y: -1080.0, w: 1920.0, h: 1080.0 };
        let left = Screen { id: 3, x: -1280.0, y: 100.0, w: 1280.0, h: 720.0 };
        let all = [(main, true), (above, false), (left, false)];
        assert_eq!(pick(&all, (864.0, 500.0)), Some(None));
        assert_eq!(pick(&all, (960.0, -525.0)), Some(Some(above)));
        assert_eq!(pick(&all, (-600.0, 400.0)), Some(Some(left)));
        assert_eq!(pick(&all, (5000.0, 0.0)), None, "nowhere: stay where we are");
    }
}

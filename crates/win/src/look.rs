//! Pixels as the agent gets them: a part of the screen as a PNG with its
//! main colours, the colours of single elements as data, and a frame with
//! numbered marks on its controls.

use std::time::Duration;

use deskhawk_capture::{colors_of, draw_marks, grab, grab_window, pixels, Frame};
use deskhawk_core::place::numbered;
use deskhawk_core::{
    ColorShare, ElementColors, Error, Look, LookTarget, Mark, MarkedLook, Rect, Result, Scope,
    SeeOptions, WindowSel,
};
use deskhawk_scene::scene::RefState;
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SYSTEM_METRICS_INDEX,
};

use crate::actions::point_belongs_to;
use crate::desk;
use crate::engine::{lock, Engine};
use crate::surface;
use crate::winlist;

/// Longest side of the PNG when the caller passes 0.
const DEFAULT_MAX_PX: u32 = 1024;
/// Largest `max_px` honoured.
const MAX_MAX_PX: u32 = 4096;
/// Most marks drawn on one frame.
const MAX_MARKS: usize = 80;
/// Most elements one call reads colours for.
const MAX_COLOR_REFS: usize = 500;
/// Longest wait for the first frame of a capture of one window alone.
const WINDOW_FRAME_WAIT: Duration = Duration::from_secs(2);

fn metric(index: SYSTEM_METRICS_INDEX) -> i32 {
    // SAFETY: GetSystemMetrics takes a constant and has no other inputs.
    unsafe { GetSystemMetrics(index) }
}

/// The rectangle that spans every monitor.
pub fn virtual_screen() -> Rect {
    Rect::new(
        metric(SM_XVIRTUALSCREEN),
        metric(SM_YVIRTUALSCREEN),
        metric(SM_CXVIRTUALSCREEN),
        metric(SM_CYVIRTUALSCREEN),
    )
}

/// A frame cut down to `max_px` on its longest side, as RGB bytes with its
/// size, and the main colours of the frame before scaling.
fn scaled(frame: &Frame, max_px: u32) -> Result<(Vec<u8>, u32, u32, Vec<ColorShare>)> {
    let (rgb, w, h) = frame.rgb(frame.rect())?;
    let max_px = if max_px == 0 {
        DEFAULT_MAX_PX
    } else {
        max_px.min(MAX_MAX_PX)
    };
    let (width, height) = pixels::scaled_size(w, h, max_px);
    let colors = pixels::main_colors(&rgb, 5);
    Ok((
        pixels::downscale(&rgb, w, h, width, height),
        width,
        height,
        colors,
    ))
}

impl Engine {
    /// The screen rectangle a target names, and its window when it has one.
    fn target_rect(&self, target: &LookTarget) -> Result<(Rect, Option<u64>)> {
        match target {
            LookTarget::Element(r) if surface::is_ref(r) => {
                let spot = self.surfaces.resolve(r)?;
                Ok((spot.rect, Some(spot.window)))
            }
            LookTarget::Element(r) => {
                let found = self.resolve_ref(r)?;
                let (rect, window) = (found.element.rect, found.window);
                self.pool.dispose(found.handle);
                if rect.is_empty() {
                    return Err(Error::refused(format!("{r} has no rectangle on screen")));
                }
                Ok((rect, Some(window)))
            }
            LookTarget::Window(WindowSel::All) => Ok((virtual_screen(), None)),
            LookTarget::Window(sel) => {
                let info = winlist::resolve(sel)?;
                if info.minimized {
                    return Err(Error::refused(
                        "the window is minimized; nothing of it is on screen",
                    ));
                }
                Ok((info.rect, Some(info.id)))
            }
            LookTarget::Region(rect) => Ok((*rect, None)),
            LookTarget::Screen => Ok((
                Rect::new(0, 0, metric(SM_CXSCREEN), metric(SM_CYSCREEN)),
                None,
            )),
            LookTarget::Display(number) => Ok((numbered(&desk::displays()?, *number)?.rect, None)),
        }
    }

    pub fn look(&self, target: &LookTarget, max_px: u32) -> Result<Look> {
        let (rect, _) = self.target_rect(target)?;
        look_of(&grab(rect)?, max_px)
    }

    /// The part of one window a picture of it alone shows: all of it, or the
    /// rectangle of an element of it or of a region.
    fn window_part(&self, window: u64, target: &LookTarget) -> Result<Option<Rect>> {
        let info = winlist::resolve(&WindowSel::Id(window))?;
        if info.minimized {
            return Err(Error::refused(
                "the window is minimized; nothing of it is on screen",
            ));
        }
        match target {
            LookTarget::Window(WindowSel::Id(id)) if *id == window => Ok(None),
            LookTarget::Element(r) => {
                let (rect, owner) = self.target_rect(target)?;
                if owner != Some(window) {
                    return Err(Error::refused(format!("{r} is not in that window")));
                }
                Ok(Some(rect))
            }
            LookTarget::Region(rect) => Ok(Some(*rect)),
            _ => Err(Error::invalid(
                "a picture of one window takes that window, an element of it or a region",
            )),
        }
    }

    /// Like [`Engine::look`], from a capture of one window alone.
    pub fn look_window_only(&self, window: u64, target: &LookTarget, max_px: u32) -> Result<Look> {
        let part = self.window_part(window, target)?;
        look_of(&window_frame(window, part)?, max_px)
    }

    /// The controls to mark: those of `sel` that can be acted on. A frame
    /// with no marks is still a frame: a window that cannot be read gets none.
    fn markable(&self, sel: &WindowSel) -> Vec<deskhawk_core::Element> {
        self.see(
            sel,
            &SeeOptions {
                scope: Scope::Interactive,
                max: 0,
                offscreen: false,
            },
        )
        .map(|s| s.elements)
        .unwrap_or_default()
    }

    /// Like [`Engine::look`], with a numbered label on every control of the
    /// frame that can be acted on. The controls are those of the target's
    /// window, or of the window in front when the target names none.
    pub fn look_marked(&self, target: &LookTarget, max_px: u32) -> Result<MarkedLook> {
        let (rect, window) = self.target_rect(target)?;
        let sel = window.map_or(WindowSel::Focused, WindowSel::Id);
        let elements = self.markable(&sel);
        marked(&grab(rect)?, elements, max_px)
    }

    /// Like [`Engine::look_marked`], from a capture of one window alone.
    pub fn look_marked_window_only(
        &self,
        window: u64,
        target: &LookTarget,
        max_px: u32,
    ) -> Result<MarkedLook> {
        let part = self.window_part(window, target)?;
        let elements = self.markable(&WindowSel::Id(window));
        marked(&window_frame(window, part)?, elements, max_px)
    }

    /// The rectangle and window of an element, from the model alone.
    fn placed(&self, r: &str) -> Option<(Rect, u64)> {
        let scene = lock(&self.scene);
        match scene.refs.lookup(r) {
            RefState::Live { window, number } => {
                let model = scene.models.get(&window)?;
                let i = *model.index.get(&number)?;
                Some((model.elements[i].rect, window))
            }
            _ => None,
        }
    }

    /// Fill and ink colours of elements, read from what is on screen at
    /// their place right now. An element that is off screen, covered by
    /// another window or gone gets no entry. No picture is returned.
    pub fn colors(&self, window: &WindowSel, refs: &[String]) -> Result<Vec<ElementColors>> {
        self.colors_from(refs, None, || {
            let info = winlist::resolve(window)?;
            if info.minimized {
                return Err(Error::refused(
                    "the window is minimized; nothing of it is on screen",
                ));
            }
            grab(info.rect)
        })
    }

    /// Like [`Engine::colors`], read from a capture of one window alone.
    /// Elements of other windows get no entry; one covered by another window
    /// does.
    pub fn colors_window_only(&self, window: u64, refs: &[String]) -> Result<Vec<ElementColors>> {
        self.colors_from(refs, Some(window), || {
            let part = self.window_part(window, &LookTarget::Window(WindowSel::Id(window)))?;
            window_frame(window, part)
        })
    }

    /// The colours of elements, from the frame `frame_of` gives, read once
    /// and only when an element needs it. With `only`, the elements of that
    /// window alone; without, those not covered by another window.
    fn colors_from(
        &self,
        refs: &[String],
        only: Option<u64>,
        mut frame_of: impl FnMut() -> Result<Frame>,
    ) -> Result<Vec<ElementColors>> {
        let mut out = Vec::with_capacity(refs.len().min(MAX_COLOR_REFS));
        // One read of the window serves every element in it.
        let mut frame: Option<Frame> = None;
        for r in refs.iter().take(MAX_COLOR_REFS) {
            if surface::is_ref(r) {
                // A picture item carries its colours already.
                if let Ok(spot) = self.surfaces.resolve(r) {
                    if only.is_some_and(|w| w != spot.window) {
                        continue;
                    }
                    out.push(ElementColors {
                        r: r.clone(),
                        fill: spot.colors.fill,
                        ink: spot.colors.ink,
                    });
                }
                continue;
            }
            let Some((rect, owner)) = self.placed(r) else {
                continue;
            };
            let (cx, cy) = rect.center();
            let shown = match only {
                Some(w) => owner == w,
                None => point_belongs_to(cx, cy, owner),
            };
            if rect.is_empty() || !shown {
                continue;
            }
            if frame.is_none() {
                frame = Some(frame_of()?);
            }
            if let Some(colors) = frame.as_ref().and_then(|f| colors_of(f, rect).ok()) {
                out.push(ElementColors {
                    r: r.clone(),
                    fill: colors.fill,
                    ink: colors.ink,
                });
            }
        }
        Ok(out)
    }
}

/// A frame as a PNG no larger than `max_px`, with its main colours.
fn look_of(frame: &Frame, max_px: u32) -> Result<Look> {
    let (rgb, width, height, colors) = scaled(frame, max_px)?;
    Ok(Look {
        png: pixels::encode_png(&rgb, width, height)?,
        rect: frame.rect(),
        width,
        height,
        colors,
    })
}

/// One frame of one window alone, cut to `part` when there is one.
fn window_frame(window: u64, part: Option<Rect>) -> Result<Frame> {
    let frame = grab_window(window, WINDOW_FRAME_WAIT)?;
    match part {
        Some(rect) => frame.crop(rect),
        None => Ok(frame),
    }
}

/// A frame with a numbered label on every element of `elements` whose
/// centre it shows, at most [`MAX_MARKS`].
fn marked(frame: &Frame, elements: Vec<deskhawk_core::Element>, max_px: u32) -> Result<MarkedLook> {
    let shown = frame.rect();
    let (mut rgb, width, height, colors) = scaled(frame, max_px)?;
    let (sx, sy) = (
        width as f64 / shown.w as f64,
        height as f64 / shown.h as f64,
    );

    let mut marks: Vec<Mark> = Vec::new();
    let mut boxes: Vec<(u32, Rect)> = Vec::new();
    for e in elements {
        if marks.len() >= MAX_MARKS {
            break;
        }
        let (cx, cy) = e.rect.center();
        if e.rect.is_empty() || e.role == "window" || !shown.contains(cx, cy) {
            continue;
        }
        let n = marks.len() as u32 + 1;
        let in_picture = Rect::new(
            ((e.rect.x - shown.x) as f64 * sx).round() as i32,
            ((e.rect.y - shown.y) as f64 * sy).round() as i32,
            ((e.rect.w as f64 * sx).round() as i32).max(1),
            ((e.rect.h as f64 * sy).round() as i32).max(1),
        );
        boxes.push((n, in_picture));
        marks.push(Mark {
            n,
            r: e.r,
            rect: e.rect,
        });
    }
    draw_marks(&mut rgb, width, height, &boxes)?;
    Ok(MarkedLook {
        look: Look {
            png: pixels::encode_png(&rgb, width, height)?,
            rect: shown,
            width,
            height,
            colors,
        },
        marks,
    })
}

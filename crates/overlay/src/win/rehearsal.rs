//! The overlay's thread without its windows and with a clock that the caller
//! moves: what would be on screen at a moment, for the pictures of the gallery.

use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};

pub use super::layers::Id;
use super::layers::Layers;
use super::{Shared, Stage};
use crate::layout::{Monitor, Rect};
use crate::sprite::{self, Sprite};
use crate::style::{Palette, Theme};
use crate::{Command, Options, Result};

/// The screen is brought up to date this often.
const FRAME_MS: f64 = 10.0;

pub struct Rehearsal {
    stage: Stage,
}

impl Rehearsal {
    pub fn new(monitor: Monitor, palette: Palette, theme: Theme, still: bool) -> Result<Rehearsal> {
        let mut stage = Stage::new(Options::default(), Arc::new(Shared::new(1.0)))?;
        stage.shared.still.store(still, Ordering::Release);
        stage.layers = Layers::default();
        stage.read_monitors = Box::new(move || vec![monitor]);
        stage.mouse = Box::new(|| None);
        stage.palette = palette;
        stage.theme = theme;
        stage.refresh_monitors();
        let mut rehearsal = Rehearsal { stage };
        rehearsal.hold(0.0);
        Ok(rehearsal)
    }

    fn hold(&mut self, now: f64) {
        let held = &self.stage.shared.held;
        *held.lock().unwrap_or_else(PoisonError::into_inner) = Some(now);
    }

    pub fn now(&self) -> f64 {
        self.stage.shared.now()
    }

    /// How long the pointer still needs.
    pub fn eta(&self) -> f64 {
        self.stage.shared.pointer().eta(self.now())
    }

    /// Several calls that a caller makes at one moment.
    pub fn ask(&mut self, commands: impl IntoIterator<Item = Command>) {
        for command in commands {
            self.stage.shared.steer(&command);
            self.stage.shared.mail.put(command);
        }
        self.stage.step();
    }

    pub fn go_to(&mut self, moment: f64) {
        while self.now() < moment {
            self.hold((self.now() + FRAME_MS).min(moment));
            self.stage.step();
        }
    }

    /// What the badge was last asked to say.
    #[cfg(test)]
    pub fn says(&self) -> Option<(crate::State, &str)> {
        let badge = self.stage.badge_says.as_ref()?;
        Some((badge.state, &badge.text))
    }

    /// What is on screen now, back to front.
    pub fn seen(&self) -> Vec<(Id, Rect, Sprite)> {
        let items = self.stage.compose(self.now());
        let shown = items.iter().filter_map(|item| {
            let picture = self.stage.draw(item)?;
            let opacity = f64::from(item.opacity) / 255.0;
            Some((item.id, item.area, sprite::faded(&picture, opacity)))
        });
        shown.collect()
    }
}

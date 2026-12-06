//! Starting and finishing motion. Drawing reads it; nothing else does, so
//! hit tests, configures and memory always use where drops really are.

use super::MeniscusState;
use crate::model::{
    Drop, WindowId,
    motion::{BECOMES_TRAVEL, Motion, MotionKind},
};

/// A closed window's drop playing its Close motion (water only: the app's
/// surfaces are gone).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ghost {
    pub drop: Drop,
    pub motion: Motion,
}

/// Whether motion is on: `MENISCUS_MOTION=off` turns it off.
pub fn enabled_from_env() -> bool {
    std::env::var("MENISCUS_MOTION").map_or(true, |v| v != "off")
}

impl MeniscusState {
    /// The motion clock (ms): real time, or the time a test set.
    pub fn motion_now(&self) -> u64 {
        self.fake_now
            .unwrap_or_else(|| self.start.elapsed().as_millis() as u64)
    }

    /// Tests drive time by hand.
    pub fn set_fake_now(&mut self, ms: u64) {
        self.fake_now = Some(ms);
        self.needs_redraw = true;
    }

    /// A window just showed: it falls, unless something already started it
    /// travelling from the app that opened it.
    pub(crate) fn start_fall(&mut self, id: WindowId) {
        if !self.motion_enabled {
            return;
        }
        let now = self.motion_now();
        self.motions
            .entry(id)
            .or_insert(Motion::new(MotionKind::Fall, now));
        self.needs_redraw = true;
    }

    /// `source` opened `target`: if the target is new (not yet shown, or
    /// only just started falling) and the source is a drop on the page, the
    /// target lands beside it and a bead travels along their wire.
    pub(crate) fn start_travel(&mut self, source: WindowId, target: WindowId) {
        let Some(from) = self.page.drop(source).map(|d| d.centre) else {
            return;
        };
        let now = self.motion_now();
        let fresh = match self.motions.get(&target) {
            None => {
                !self.page.windows_bottom_to_top().contains(&target)
                    || self.just_shown.contains(&target)
            }
            Some(m) => m.kind == MotionKind::Fall && m.elapsed(now) < BECOMES_TRAVEL,
        };
        if fresh {
            // A new drop lands beside its opener, so the wire shows (unless
            // it was put back where its app was last time).
            if !self.memory.recalled.contains(&target) {
                self.page.place_beside(target, source);
                self.needs_redraw = true;
            }
            if !self.motion_enabled {
                return;
            }
            self.motions
                .insert(target, Motion::new(MotionKind::Travel { from }, now));
            self.needs_redraw = true;
        }
    }

    /// A window is leaving the page: its drop plays Close as a ghost.
    pub(crate) fn start_close(&mut self, id: WindowId) {
        self.motions.remove(&id);
        if !self.motion_enabled {
            return;
        }
        if let Some(drop) = self.page.drop(id) {
            let now = self.motion_now();
            self.ghosts.push(Ghost {
                drop,
                motion: Motion::new(MotionKind::Close, now),
            });
            self.needs_redraw = true;
        }
    }

    /// Drop finished motions and ghosts; keep redrawing while any remain.
    pub(crate) fn motion_tick(&mut self) {
        let now = self.motion_now();
        self.motions.retain(|_, m| !m.finished(now));
        self.ghosts.retain(|g| !g.motion.finished(now));
        if self.is_animating() {
            self.needs_redraw = true;
        }
    }

    pub fn is_animating(&self) -> bool {
        !self.motions.is_empty() || !self.ghosts.is_empty()
    }
}

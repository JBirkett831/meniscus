//! Starting and finishing motion. Drawing reads it; nothing else does, so
//! hit tests, configures and memory always use where drops really are.

use super::MeniscusState;
use crate::model::{
    Drop, Point, WindowId,
    motion::{BEAD_TRAVEL, BECOMES_TRAVEL, Motion, MotionKind, RESTORE, RISE_WAIT, bead_travel},
};

/// An app said (`rise` on the motion socket) that its next window should
/// grow out of point `from` of its window `opener`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PendingRise {
    pub pid: u32,
    pub opener: WindowId,
    /// On the desk.
    pub from: Point,
    /// When it was read (motion clock, ms).
    pub at: u64,
}

/// A drop that has left the page but is still on its way out: a closed
/// window drying away (water only, its surfaces are gone), or a window being
/// put away shrinking into its bead (its app fading out as it goes).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ghost {
    /// In desk coordinates, on a page this size.
    pub drop: Drop,
    pub page: crate::model::Size,
    pub motion: Motion,
    /// The window whose app is drawn inside, while it fades (put away only).
    pub window: Option<WindowId>,
    /// Shrinking into Settings' corner bead: drawn beneath it, so it slips
    /// under the bead's glass instead of sitting on top.
    pub into_corner: bool,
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

    /// A window just showed: it falls (or rises, if its app asked), unless
    /// something already started it travelling from the app that opened it.
    pub(crate) fn start_fall(&mut self, id: WindowId) {
        if self.motions.contains_key(&id) {
            return;
        }
        // With motion off a rise is still used up; nothing moves.
        let rise = self.take_rise(id);
        if !self.motion_enabled {
            return;
        }
        let now = self.motion_now();
        let kind = match rise {
            Some(from) => MotionKind::Rise { from },
            None => MotionKind::Fall,
        };
        self.motions.insert(id, Motion::new(kind, now));
        self.needs_redraw = true;
    }

    /// The newest unexpired `rise` from `id`'s app, used up.
    fn take_rise(&mut self, id: WindowId) -> Option<Point> {
        if !self.may_rise(id) {
            return None;
        }
        let pid = self.window_pid(id)?;
        let now = self.motion_now();
        self.pending_rises
            .retain(|r| now.saturating_sub(r.at) <= RISE_WAIT);
        let i = self
            .pending_rises
            .iter()
            .rposition(|r| r.pid == pid && r.opener != id)?;
        Some(self.pending_rises.remove(i).from)
    }

    /// Gadgets, Settings and prompts never rise.
    fn may_rise(&self, id: WindowId) -> bool {
        !self.desk.is_gadget(id) && !self.desk.is_settings(id) && !self.desk.is_prompt(id)
    }

    /// The socket is read on frames, so a `rise` can come just after its
    /// window showed: a window of that app that only just started falling
    /// or travelling rises instead.
    pub(crate) fn rise_late_windows(&mut self) {
        let now = self.motion_now();
        let mut i = self.pending_rises.len();
        while i > 0 {
            i -= 1;
            let rise = self.pending_rises[i];
            let late = self
                .motions
                .iter()
                .filter(|(id, m)| {
                    **id != rise.opener
                        && matches!(m.kind, MotionKind::Fall | MotionKind::Travel { .. })
                        && m.elapsed(now) < BECOMES_TRAVEL
                })
                .map(|(id, m)| (m.start, *id))
                .filter(|&(_, id)| self.may_rise(id) && self.window_pid(id) == Some(rise.pid))
                .max();
            if let Some((_, id)) = late {
                self.motions
                    .insert(id, Motion::new(MotionKind::Rise { from: rise.from }, now));
                self.pending_rises.remove(i);
                self.needs_redraw = true;
            }
        }
    }

    /// `source` opened `target`: if the target is new (not yet shown, or
    /// only just started falling) and the source is a drop on the page, the
    /// target lands beside it and a bead travels along their wire.
    pub(crate) fn start_travel(&mut self, source: WindowId, target: WindowId) {
        if self.desk.is_settings(target) {
            return;
        }
        let Some(from) = self.desk.drop(source).map(|d| d.centre) else {
            return;
        };
        let now = self.motion_now();
        let fresh = match self.motions.get(&target) {
            None => {
                !self.desk.windows_bottom_to_top().contains(&target)
                    || self.just_shown.contains(&target)
            }
            Some(m) => {
                matches!(m.kind, MotionKind::Fall | MotionKind::Rise { .. })
                    && m.elapsed(now) < BECOMES_TRAVEL
            }
        };
        if fresh {
            // A new drop lands beside its opener, so the wire shows (unless
            // it was put back where its app was last time).
            if !self.memory.recalled.contains(&target) {
                self.desk.place_beside(target, source);
                self.needs_redraw = true;
            }
            if self
                .motions
                .get(&target)
                .is_some_and(|m| matches!(m.kind, MotionKind::Rise { .. }))
            {
                return;
            }
            // With motion off a rise is still used up; nothing moves.
            let rise = self.take_rise(target);
            if !self.motion_enabled {
                return;
            }
            let kind = match rise {
                Some(from) => MotionKind::Rise { from },
                None => MotionKind::Travel { from },
            };
            self.motions.insert(target, Motion::new(kind, now));
            self.needs_redraw = true;
        }
    }

    /// `id` was just opened from the wheel: unless it already moves, a bead
    /// runs out of the wheel along their wire and swells into the drop.
    pub(crate) fn start_launch(&mut self, id: WindowId) {
        if self.desk.is_settings(id) {
            return;
        }
        let Some(from) = self.desk.wheel_point() else {
            return;
        };
        if !self.motion_enabled {
            return;
        }
        let now = self.motion_now();
        let fresh = match self.motions.get(&id) {
            None => self.just_shown.contains(&id),
            Some(m) => m.kind == MotionKind::Fall && m.elapsed(now) < BECOMES_TRAVEL,
        };
        if fresh {
            self.motions
                .insert(id, Motion::new(MotionKind::Launch { from }, now));
            self.needs_redraw = true;
        }
    }

    /// A window is leaving the page: its drop plays Close as a ghost
    /// (Settings shrinks back into the corner bead instead).
    pub(crate) fn start_close(&mut self, id: WindowId) {
        self.motions.remove(&id);
        if !self.motion_enabled {
            return;
        }
        if let (Some(drop), Some(page)) = (self.desk.drop(id), self.desk.size_of(id)) {
            let now = self.motion_now();
            let into_corner = self.desk.is_settings(id);
            let kind = if into_corner {
                MotionKind::PutAway {
                    to: self.desk.corner_bead_point(),
                }
            } else {
                MotionKind::Close
            };
            self.ghosts.retain(|g| g.window != Some(id));
            self.ghosts.push(Ghost {
                drop,
                page,
                motion: Motion::new(kind, now),
                window: None,
                into_corner,
            });
            self.needs_redraw = true;
        }
    }

    /// Settings just showed: it swells out of the corner bead (instead of
    /// falling).
    pub(crate) fn start_settings_open(&mut self, id: WindowId) {
        if !self.motion_enabled {
            return;
        }
        let now = self.motion_now();
        let from = self.desk.corner_bead_point();
        self.motions
            .insert(id, Motion::new(MotionKind::Restore { from }, now));
        self.needs_redraw = true;
    }

    /// `id` was just put away from `drop`: it shrinks into its bead.
    pub(crate) fn start_put_away(&mut self, id: WindowId, drop: Drop) {
        self.motions.remove(&id);
        let Some(to) = self.desk.bead_position(id) else {
            return;
        };
        if !self.motion_enabled {
            return;
        }
        let now = self.motion_now();
        self.ghosts.retain(|g| g.window != Some(id));
        let Some(page) = self.desk.size_of(id) else {
            return;
        };
        self.ghosts.push(Ghost {
            drop,
            page,
            motion: Motion::new(MotionKind::PutAway { to }, now),
            window: Some(id),
            into_corner: self.desk.is_settings(id),
        });
        self.needs_redraw = true;
    }

    /// `id` was just brought back from its bead at `from`: it grows back,
    /// and only then do the beads that hang from it appear.
    pub(crate) fn start_restore(&mut self, id: WindowId, from: Option<crate::model::Point>) {
        self.ghosts.retain(|g| g.window != Some(id));
        let (true, Some(from)) = (self.motion_enabled, from) else {
            return;
        };
        let now = self.motion_now();
        self.motions
            .insert(id, Motion::new(MotionKind::Restore { from }, now));
        let after = now + RESTORE as u64;
        for bead in self.desk.beads() {
            if self.desk.bead_anchor(bead) == Some(id) {
                self.appearing.insert(bead, after);
            }
        }
        self.needs_redraw = true;
    }

    /// Where bead `id` is drawn now: `None` while it waits for the drop it
    /// hangs from to grow back (or while it shrinks in), then travelling out
    /// of that drop along its wire, then at its spot.
    pub fn bead_shown_at(&self, id: WindowId) -> Option<crate::model::Point> {
        if self.going_away(id) {
            return None;
        }
        let spot = self.desk.bead_position(id)?;
        let Some(&start) = self.appearing.get(&id) else {
            return Some(spot);
        };
        let now = self.motion_now();
        if now < start {
            return None;
        }
        let from = self
            .desk
            .bead_anchor(id)
            .and_then(|a| self.desk.drop(a))
            .zip(self.desk.bead_anchor(id).and_then(|a| self.desk.size_of(a)))
            .map(|(d, page)| d.rim_point(spot, page))
            .unwrap_or(spot);
        Some(bead_travel(from, spot, (now - start) as f64))
    }

    /// Whether `id` is still shrinking into its bead (so the bead itself
    /// isn't drawn yet).
    pub fn going_away(&self, id: WindowId) -> bool {
        self.ghosts.iter().any(|g| g.window == Some(id))
    }

    /// Drop finished motions and ghosts; keep redrawing while any remain.
    pub(crate) fn motion_tick(&mut self) {
        let now = self.motion_now();
        self.motions.retain(|_, m| !m.finished(now));
        self.ghosts.retain(|g| !g.motion.finished(now));
        self.appearing
            .retain(|_, start| (now as f64) < *start as f64 + BEAD_TRAVEL);
        if self
            .flash
            .as_ref()
            .is_some_and(|f| crate::model::screenshot::flash_alpha(f.start, now).is_none())
        {
            self.flash = None;
            self.needs_redraw = true;
        }
        if self.is_animating() {
            self.needs_redraw = true;
        }
    }

    pub fn is_animating(&self) -> bool {
        !self.motions.is_empty()
            || !self.ghosts.is_empty()
            || !self.appearing.is_empty()
            || self.flash.is_some()
            || self.greeter.as_ref().is_some_and(|g| match &g.setup {
                Some(s) => s.setup.animating(self.motion_now()),
                None => g.greeter.animating(self.motion_now()),
            })
    }
}

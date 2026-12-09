//! Keeping a polkit agent running for the whole session.
//!
//! Without an agent there is no password window for `pkexec` until the next
//! login, so the session watches the one it started: once a second it checks
//! whether the agent exited. A crash is restarted after 1 s, then 2 s; after
//! three quick failures (each lived under [`QUICK`]) the next installed agent
//! in [`super::session::POLKIT_AGENTS`] takes over. An agent that exits 0
//! within [`ANSWERED_ELSEWHERE`] found another agent already answering (Safyre's
//! does that on purpose) and is left alone.

use std::{
    process::Child,
    time::{Duration, Instant},
};

use smithay::reexports::calloop::timer::{TimeoutAction, Timer};

use super::MeniscusState;

/// An agent that ran at least this long before failing was working; its
/// failure starts the count afresh.
pub const QUICK: Duration = Duration::from_secs(30);
/// A clean exit this soon means another agent already answers.
pub const ANSWERED_ELSEWHERE: Duration = Duration::from_secs(5);
/// Quick failures before trying the next agent.
const SWITCH_AFTER: u32 = 3;
/// How often the session looks at the agent.
const TICK: Duration = Duration::from_secs(1);

/// What to do after the agent exited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentNext {
    /// Start the same agent again after this long.
    Restart(Duration),
    /// Start this agent (the next installed one) now.
    Switch(String),
    /// Another agent answers; start none.
    OtherAgent,
    /// Every agent failed; start none.
    GiveUp,
}

/// The decisions only (pure): which agent, and what to do when it exits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentWatch {
    agents: Vec<String>,
    current: usize,
    quick_failures: u32,
}

impl AgentWatch {
    /// Watch the installed agents `agents`, best first; `None` if there are none.
    pub fn new(agents: Vec<String>) -> Option<AgentWatch> {
        (!agents.is_empty()).then_some(AgentWatch {
            agents,
            current: 0,
            quick_failures: 0,
        })
    }

    /// The agent to run.
    pub fn current(&self) -> &str {
        &self.agents[self.current]
    }

    /// The agent exited, cleanly (`ok`) or not, after running for `lived`
    /// (zero if it could not be started at all).
    pub fn exited(&mut self, ok: bool, lived: Duration) -> AgentNext {
        if ok && lived < ANSWERED_ELSEWHERE {
            return AgentNext::OtherAgent;
        }
        if lived >= QUICK {
            self.quick_failures = 0;
        }
        self.quick_failures += 1;
        if self.quick_failures < SWITCH_AFTER {
            return AgentNext::Restart(Duration::from_secs(1 << (self.quick_failures - 1)));
        }
        self.quick_failures = 0;
        if self.current + 1 < self.agents.len() {
            self.current += 1;
            AgentNext::Switch(self.current().to_string())
        } else {
            AgentNext::GiveUp
        }
    }
}

/// The agent the session runs, and when it is due to start again.
pub(crate) struct RunningAgent {
    watch: AgentWatch,
    child: Option<Child>,
    started: Instant,
    start_at: Option<Instant>,
}

impl MeniscusState {
    /// Start the first of `installed` (best first) and keep one running.
    pub(crate) fn start_polkit_agent(&mut self, installed: Vec<String>) {
        let Some(watch) = AgentWatch::new(installed) else {
            return;
        };
        let now = Instant::now();
        self.polkit_agent = Some(RunningAgent {
            watch,
            child: None,
            started: now,
            start_at: Some(now),
        });
        self.tend_polkit_agent();
        let timer = Timer::from_duration(TICK);
        if let Err(err) = self.loop_handle.insert_source(timer, |_, _, state| {
            if state.polkit_agent.is_none() {
                return TimeoutAction::Drop;
            }
            state.tend_polkit_agent();
            TimeoutAction::ToDuration(TICK)
        }) {
            tracing::warn!(%err, "could not watch the polkit agent");
        }
    }

    /// Notice an exited agent and start it (or the next one) when due.
    fn tend_polkit_agent(&mut self) {
        let Some(mut agent) = self.polkit_agent.take() else {
            return;
        };
        let now = Instant::now();
        let exited = match agent.child.as_mut().map(Child::try_wait) {
            Some(Ok(status)) => status,
            Some(Err(err)) => {
                tracing::warn!(%err, "could not check on the polkit agent");
                None
            }
            None => None,
        };
        if let Some(status) = exited {
            agent.child = None;
            let lived = now.saturating_duration_since(agent.started);
            if !decide(
                &mut agent,
                status.success(),
                lived,
                now,
                &status.to_string(),
            ) {
                return;
            }
        }
        if agent.start_at.is_some_and(|t| now >= t) {
            agent.start_at = None;
            agent.started = now;
            agent.child = self.spawn_helper(&[agent.watch.current().to_string()]);
            // Could not even start it: a failure that lived no time at all.
            if agent.child.is_none()
                && !decide(&mut agent, false, Duration::ZERO, now, "not started")
            {
                return;
            }
        }
        self.polkit_agent = Some(agent);
    }

    /// Stop the agent (the session is ending).
    pub(crate) fn stop_polkit_agent(&mut self) {
        if let Some(mut child) = self.polkit_agent.take().and_then(|a| a.child) {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Act on the agent's exit; false when no agent should run any more.
fn decide(agent: &mut RunningAgent, ok: bool, lived: Duration, now: Instant, how: &str) -> bool {
    let program = agent.watch.current().to_string();
    match agent.watch.exited(ok, lived) {
        AgentNext::Restart(after) => {
            tracing::warn!(
                program,
                how,
                ?lived,
                ?after,
                "polkit agent exited; restarting it"
            );
            agent.start_at = Some(now + after);
            true
        }
        AgentNext::Switch(next) => {
            tracing::warn!(
                program,
                how,
                next,
                "polkit agent keeps failing; trying the next one"
            );
            agent.start_at = Some(now);
            true
        }
        AgentNext::OtherAgent => {
            tracing::info!(program, "another polkit agent answers for this session");
            false
        }
        AgentNext::GiveUp => {
            tracing::error!(
                program,
                how,
                "every polkit agent failed; no password window this session"
            );
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn watch(n: usize) -> AgentWatch {
        AgentWatch::new((0..n).map(|i| format!("agent{i}")).collect()).unwrap()
    }

    const SOON: Duration = Duration::from_secs(2);

    #[test]
    fn no_agent_installed_means_nothing_to_watch() {
        assert_eq!(AgentWatch::new(vec![]), None);
    }

    #[test]
    fn a_crash_restarts_with_growing_waits_then_the_next_agent_takes_over() {
        let mut w = watch(2);
        assert_eq!(w.current(), "agent0");
        assert_eq!(
            w.exited(false, SOON),
            AgentNext::Restart(Duration::from_secs(1))
        );
        assert_eq!(
            w.exited(false, SOON),
            AgentNext::Restart(Duration::from_secs(2))
        );
        assert_eq!(w.exited(false, SOON), AgentNext::Switch("agent1".into()));
        assert_eq!(w.current(), "agent1");
        // The next agent gets its own three tries, then there is no one left.
        assert_eq!(
            w.exited(false, SOON),
            AgentNext::Restart(Duration::from_secs(1))
        );
        assert_eq!(
            w.exited(false, SOON),
            AgentNext::Restart(Duration::from_secs(2))
        );
        assert_eq!(w.exited(false, SOON), AgentNext::GiveUp);
    }

    #[test]
    fn an_agent_that_ran_a_while_starts_the_count_afresh() {
        let mut w = watch(2);
        w.exited(false, SOON);
        w.exited(false, SOON);
        assert_eq!(
            w.exited(false, QUICK),
            AgentNext::Restart(Duration::from_secs(1))
        );
        assert_eq!(
            w.exited(false, SOON),
            AgentNext::Restart(Duration::from_secs(2))
        );
        assert_eq!(w.current(), "agent0");
    }

    #[test]
    fn a_quick_clean_exit_means_another_agent_answers() {
        let mut w = watch(2);
        assert_eq!(w.exited(true, SOON), AgentNext::OtherAgent);
        // A clean exit later on is a stop like any other: start it again.
        let mut w = watch(2);
        assert_eq!(
            w.exited(true, ANSWERED_ELSEWHERE),
            AgentNext::Restart(Duration::from_secs(1))
        );
    }

    #[test]
    fn an_agent_that_cannot_start_counts_as_a_quick_failure() {
        let mut w = watch(1);
        w.exited(false, Duration::ZERO);
        w.exited(false, Duration::ZERO);
        assert_eq!(w.exited(false, Duration::ZERO), AgentNext::GiveUp);
    }
}

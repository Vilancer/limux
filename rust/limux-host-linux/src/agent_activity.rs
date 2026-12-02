//! Live agent state per terminal, reported by agent hooks through the
//! `agent.activity` control method, and the summaries the sidebar draws
//! from it. Pure: no GTK, so the rules are table-tested.
//!
//! The state is kept per terminal tab (its tab id), separate from unread and
//! from recent PTY output. Unread stays where it was (tab and workspace
//! flags); "response ready" is the unread mark the Stop notification already
//! sets. Viewing a terminal never changes this state: only a hook does.

use std::collections::HashMap;

/// No hook reports an interrupted turn (Esc), a denied permission or a killed
/// agent. While Claude Code works or waits it keeps redrawing (spinner, timer,
/// the blinking bullet of a pending tool), so a working agent whose terminal
/// has been silent this long is treated as idle. A waiting one only if the
/// user has had it on screen since it asked: answering needs them there, and
/// a lost "needs you" is worse than a stale one.
pub const QUIET_AFTER_MS: u64 = 10_000;

/// The agent name of a plain terminal: one that printed on its own (a build,
/// a server, a long command) without any agent hooks. Its state comes from
/// its output, see [`ActivityStore::track_terminal`].
pub const TERMINAL_AGENT: &str = "terminal";

/// What [`ActivityStore::track_terminal`] saw happen to a plain terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalChange {
    None,
    /// It started printing on its own.
    Started,
    /// It stopped printing: the work ended.
    Finished,
}

/// What an agent in a terminal is doing, as its hooks last said.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentPhase {
    /// A turn is running (prompt submitted, or a tool ran).
    Working,
    /// The agent asked for permission to use a tool.
    NeedsApproval,
    /// The agent asked a question (an input dialog).
    NeedsInput,
    /// The agent is waiting for the next prompt.
    Idle,
}

impl AgentPhase {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "working" => Some(Self::Working),
            "needs_approval" => Some(Self::NeedsApproval),
            "needs_input" => Some(Self::NeedsInput),
            "idle" => Some(Self::Idle),
            _ => None,
        }
    }

    pub fn is_waiting(self) -> bool {
        matches!(self, Self::NeedsApproval | Self::NeedsInput)
    }
}

/// Who reports a tab's state, which decides what may be guessed about it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ActivitySource {
    /// Agent hooks (`agent.activity`), or a plain terminal's own output. No
    /// hook reports an interrupt, a denial or a kill, so a quiet terminal and
    /// an answering key fill those in ([`ActivityStore::settle_quiet`],
    /// [`ActivityStore::answered`]), and hook reports merge.
    #[default]
    Hook,
    /// A program's own status report (OSC 7501) of a passing state (working,
    /// blocked, idle): explicit, so nothing is guessed and each report
    /// replaces the last. The shell's prompt coming back ends it. As an end,
    /// that prompt: it ends only such a passing report.
    Program,
    /// A program's report of a result (done, error): like [`Self::Program`],
    /// but the shell's prompt leaves it listed. As an end, a clear: it ends
    /// any program report, a result too.
    ProgramResult,
}

impl ActivitySource {
    pub fn is_program(self) -> bool {
        self != Self::Hook
    }
}

/// One normalized hook event for a terminal tab. `phase: None` means the
/// agent session ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentEvent {
    pub tab_id: String,
    pub agent: String,
    pub phase: Option<AgentPhase>,
    pub session_id: Option<String>,
    /// When the hook ran (Unix ms). Orders events that race over the socket.
    pub at_ms: u64,
    /// What the agent does, in one line ("Bash: cargo test"); `None` keeps
    /// the previous line while the phase stays the same.
    pub detail: Option<String>,
    /// A subagent of the session reported it (Claude Code's background
    /// agents), not the agent the user talks to.
    pub subagent: bool,
    /// Whether an idle agent wakes up on its own: work still runs in the
    /// background (a command it waits on) or a wake-up is scheduled. Known at
    /// the end of a turn; `None` keeps what the tab had (an idle reminder).
    pub background: Option<bool>,
    /// Hooks, or a program's status report; see [`ActivitySource`].
    pub source: ActivitySource,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SurfaceActivity {
    pub agent: String,
    pub phase: AgentPhase,
    pub session_id: Option<String>,
    pub at_ms: u64,
    /// When the current phase began (Unix ms), for "working for 3m".
    pub since_ms: u64,
    pub detail: Option<String>,
    /// The wait was raised by a subagent: that subagent going on answers it.
    pub subagent_wait: bool,
    /// Quiet, but it wakes up on its own (see [`AgentEvent::background`]).
    pub background: bool,
    /// Who reported it: only hook state is guessed at or merged.
    pub source: ActivitySource,
}

#[derive(Debug, Default)]
pub struct ActivityStore {
    surfaces: HashMap<String, SurfaceActivity>,
    /// When each tab's entry was removed (its session ended or the user
    /// closed it), so a hook from before then cannot bring it back.
    removed_at: HashMap<String, u64>,
}

impl ActivityStore {
    /// Apply an event; returns whether anything changed.
    ///
    /// - An event older than the tab's last one is dropped, so a late hook
    ///   from an earlier turn cannot clear a newer state.
    /// - The end of a session only clears the tab when it is that session
    ///   (or either side does not know its session).
    /// - A program's end (its shell prompt, or a clear) only clears a
    ///   program's report, never what hooks report; the prompt leaves a
    ///   result (see [`ActivitySource`]).
    pub fn apply(&mut self, event: AgentEvent) -> bool {
        let current = self.surfaces.get(&event.tab_id);
        // A plain terminal's state is a guess from its output; any agent
        // hook replaces it.
        if current
            .is_some_and(|current| event.at_ms < current.at_ms && current.agent != TERMINAL_AGENT)
        {
            return false;
        }
        // A late hook from before the session ended (they race over the
        // socket) must not revive it.
        if current.is_none()
            && self
                .removed_at
                .get(&event.tab_id)
                .is_some_and(|removed| event.at_ms < *removed)
        {
            return false;
        }
        match event.phase {
            None => {
                let same_session =
                    current.is_some_and(|current| match (&current.session_id, &event.session_id) {
                        (Some(current), Some(ended)) => current == ended,
                        _ => true,
                    });
                let ends = current.is_some_and(|current| match event.source {
                    ActivitySource::Hook => true,
                    ActivitySource::Program => current.source == ActivitySource::Program,
                    ActivitySource::ProgramResult => current.source.is_program(),
                });
                same_session && ends && self.remove(&event.tab_id, event.at_ms)
            }
            Some(phase) => {
                // A new session (the old one died without an end hook) starts
                // over; nothing of the old one carries into it.
                let same_session =
                    |current: &&SurfaceActivity| match (&current.session_id, &event.session_id) {
                        (Some(current), Some(next)) => current == next,
                        _ => true,
                    };
                // A subagent's tool says nothing of the agent the user talks
                // to: it may wait for its background agents ("Waiting on")
                // or ask the user something. It only answers a wait that a
                // subagent raised, which no keypress clears for a question.
                if event.subagent && phase == AgentPhase::Working {
                    let Some(current) = self.surfaces.get_mut(&event.tab_id) else {
                        return false;
                    };
                    if !(current.phase.is_waiting() && current.subagent_wait)
                        || !same_session(&&*current)
                    {
                        return false;
                    }
                    current.phase = AgentPhase::Working;
                    current.at_ms = event.at_ms;
                    current.since_ms = event.at_ms;
                    current.detail = None;
                    current.subagent_wait = false;
                    current.background = false;
                    return true;
                }
                // A waiting report that says nothing of its own (Claude Code's
                // generic "needs your permission" notification, which follows
                // its PermissionRequest) keeps the wait it joins: its sign (a
                // question stays a question) and its line. A report with a line
                // of its own (the next PermissionRequest) replaces it.
                // A program's report is explicit: it replaces its last one.
                let hooks = |current: &&SurfaceActivity| {
                    event.source == ActivitySource::Hook && current.source == ActivitySource::Hook
                };
                let waiting = current.filter(|current| {
                    hooks(current)
                        && same_session(current)
                        && current.agent == event.agent
                        && current.phase.is_waiting()
                        && phase.is_waiting()
                        && event.detail.is_none()
                });
                let phase = waiting.map_or(phase, |current| current.phase);
                // A report that joins a wait is part of it, and keeps whose it is.
                let subagent_wait = waiting
                    .map_or(event.subagent && phase.is_waiting(), |current| {
                        current.subagent_wait
                    });
                // Paused on background work until a turn's end says otherwise.
                let background = phase == AgentPhase::Idle
                    && event.background.unwrap_or_else(|| {
                        current.is_some_and(|current| {
                            current.phase == AgentPhase::Idle
                                && current.background
                                && same_session(&current)
                        })
                    });
                // The same phase of the same session keeps its start and line,
                // but a turn that no longer waits on background work does not
                // keep the line that named it.
                let continued = current.filter(|current| {
                    current.phase == phase
                        && same_session(current)
                        && current.background == background
                        && current.source == event.source
                });
                let detail = if event.source.is_program() {
                    event.detail
                } else {
                    waiting
                        .and_then(|current| current.detail.clone())
                        .or(event.detail)
                        .or_else(|| continued.and_then(|current| current.detail.clone()))
                };
                let since_ms = continued.map_or(event.at_ms, |current| current.since_ms);
                let next = SurfaceActivity {
                    agent: event.agent,
                    phase,
                    session_id: event.session_id,
                    at_ms: event.at_ms,
                    since_ms,
                    detail,
                    subagent_wait,
                    background,
                    source: event.source,
                };
                let changed = current.is_none_or(|current| {
                    current.phase != next.phase
                        || current.agent != next.agent
                        || current.detail != next.detail
                        || current.background != next.background
                        || current.source != next.source
                });
                self.surfaces.insert(event.tab_id, next);
                changed
            }
        }
    }

    pub fn get(&self, tab_id: &str) -> Option<&SurfaceActivity> {
        self.surfaces.get(tab_id)
    }

    pub fn phase(&self, tab_id: &str) -> Option<AgentPhase> {
        self.get(tab_id).map(|activity| activity.phase)
    }

    /// Forget tabs that no longer exist, so a closed or exited terminal
    /// drops out of every count. Returns whether anything was removed.
    pub fn retain_tabs(&mut self, mut live: impl FnMut(&str) -> bool) -> bool {
        let before = self.surfaces.len();
        self.surfaces.retain(|tab_id, _| live(tab_id));
        self.removed_at.retain(|tab_id, _| live(tab_id));
        self.surfaces.len() != before
    }

    pub fn is_empty(&self) -> bool {
        self.surfaces.is_empty()
    }

    /// Tabs listed as idle, for closing them all at once. One that wakes up
    /// on its own (background work, a scheduled wake-up) is not done.
    pub fn idle_tabs(&self) -> Vec<String> {
        self.surfaces
            .iter()
            .filter(|(_, activity)| activity.phase == AgentPhase::Idle && !activity.background)
            .map(|(tab_id, _)| tab_id.clone())
            .collect()
    }

    /// Follow a terminal that agent hooks do not report on, from its own
    /// output: `working_since` is when its current run of output began, or
    /// `None` while it is quiet. A working terminal stays listed, as idle,
    /// once it stops. Tabs an agent reports on are left alone, and so is a
    /// run of output that began before the tab's entry ended: it is the
    /// agent's last output (its exit screen), or one the user closed.
    pub fn track_terminal(
        &mut self,
        tab_id: &str,
        now_ms: u64,
        working_since: Option<u64>,
    ) -> TerminalChange {
        let current = self.surfaces.get_mut(tab_id);
        if current
            .as_ref()
            .is_some_and(|current| current.agent != TERMINAL_AGENT)
        {
            return TerminalChange::None;
        }
        let ended = self.removed_at.get(tab_id).copied();
        match (current, working_since) {
            (None, Some(since)) if ended.is_some_and(|ended| since < ended) => TerminalChange::None,
            (Some(current), Some(_)) if current.phase == AgentPhase::Working => {
                TerminalChange::None
            }
            (_, Some(since)) => {
                self.surfaces.insert(
                    tab_id.to_string(),
                    SurfaceActivity {
                        agent: TERMINAL_AGENT.to_string(),
                        phase: AgentPhase::Working,
                        session_id: None,
                        at_ms: now_ms,
                        since_ms: since,
                        detail: None,
                        subagent_wait: false,
                        background: false,
                        source: ActivitySource::Hook,
                    },
                );
                TerminalChange::Started
            }
            (Some(current), None) if current.phase == AgentPhase::Working => {
                current.phase = AgentPhase::Idle;
                current.at_ms = now_ms;
                current.since_ms = now_ms;
                TerminalChange::Finished
            }
            _ => TerminalChange::None,
        }
    }

    /// The user answered a permission dialog at `at_ms` (Enter or a digit
    /// went into the terminal): the agent works again. Hook state only. No hook says so until
    /// the approved tool ends, which can be long. After a deny the agent goes
    /// quiet and `settle_quiet` makes it idle. Returns whether it changed.
    pub fn answered(&mut self, tab_id: &str, at_ms: u64) -> bool {
        let Some(activity) = self.surfaces.get_mut(tab_id) else {
            return false;
        };
        // A program says itself when it goes on.
        if activity.phase != AgentPhase::NeedsApproval
            || activity.source != ActivitySource::Hook
            || at_ms <= activity.at_ms
        {
            return false;
        }
        activity.phase = AgentPhase::Working;
        activity.at_ms = at_ms;
        activity.since_ms = at_ms;
        activity.detail = None;
        activity.subagent_wait = false;
        activity.background = false;
        true
    }

    /// Keep a terminal listed (as idle) that has something for the user but
    /// no state yet, such as an unread notification. Returns whether it was
    /// added.
    pub fn keep(&mut self, tab_id: &str, now_ms: u64) -> bool {
        if self.surfaces.contains_key(tab_id) {
            return false;
        }
        self.surfaces.insert(
            tab_id.to_string(),
            SurfaceActivity {
                agent: TERMINAL_AGENT.to_string(),
                phase: AgentPhase::Idle,
                session_id: None,
                at_ms: now_ms,
                since_ms: now_ms,
                detail: None,
                subagent_wait: false,
                background: false,
                source: ActivitySource::Hook,
            },
        );
        true
    }

    /// Every tab's entry, for saving the kept terminals with the session.
    pub fn entries(&self) -> impl Iterator<Item = (&String, &SurfaceActivity)> {
        self.surfaces.iter()
    }

    /// Bring back a terminal kept before a restart, as quiet: whatever it was
    /// doing then, nothing claims it still does until it reports again. Its
    /// old time lets any new hook replace it. Returns whether it was added.
    pub fn restore_quiet(
        &mut self,
        tab_id: &str,
        agent: &str,
        since_ms: u64,
        detail: Option<String>,
    ) -> bool {
        if self.surfaces.contains_key(tab_id) {
            return false;
        }
        self.surfaces.insert(
            tab_id.to_string(),
            SurfaceActivity {
                agent: agent.to_string(),
                phase: AgentPhase::Idle,
                session_id: None,
                at_ms: since_ms,
                since_ms,
                detail,
                subagent_wait: false,
                background: false,
                source: ActivitySource::Hook,
            },
        );
        true
    }

    /// Drop a plain terminal's entry (its output is no longer tracked); an
    /// agent's stays. Unlike an end, it leaves no mark: tracked again, the
    /// output it is printing lists it at once.
    pub fn forget_terminal(&mut self, tab_id: &str) -> bool {
        if self
            .get(tab_id)
            .is_some_and(|activity| activity.agent == TERMINAL_AGENT)
        {
            self.surfaces.remove(tab_id);
            true
        } else {
            false
        }
    }

    /// The user closed a listed terminal: drop it until it does something
    /// again. Only an idle one: working and waiting say what is going on.
    /// Returns whether it was dropped.
    pub fn dismiss(&mut self, tab_id: &str) -> bool {
        let Some(at_ms) = self
            .get(tab_id)
            .filter(|activity| activity.phase == AgentPhase::Idle)
            .map(|activity| activity.at_ms)
        else {
            return false;
        };
        self.remove(tab_id, at_ms)
    }

    /// Drop a tab's entry, remembering when (`at_ms`, or its newest event if
    /// later) so older events stay rejected.
    fn remove(&mut self, tab_id: &str, at_ms: u64) -> bool {
        let Some(removed) = self.surfaces.remove(tab_id) else {
            return false;
        };
        self.removed_at
            .insert(tab_id.to_string(), at_ms.max(removed.at_ms));
        true
    }

    /// Settle working or waiting tabs that went quiet: no hook for
    /// [`QUIET_AFTER_MS`] and no terminal output for as long. `silent_ms`
    /// gives how long a tab's terminal has had no output, `None` when output
    /// is not tracked (then the tab is left alone). `seen_after(tab, at_ms)`
    /// says whether the tab was on screen after `at_ms`; a waiting tab settles
    /// only then. A program's report is left alone: it says itself when it
    /// stops. Returns whether any changed. A later hook still applies, as
    /// its time is newer.
    pub fn settle_quiet(
        &mut self,
        now_ms: u64,
        mut silent_ms: impl FnMut(&str) -> Option<u64>,
        mut seen_after: impl FnMut(&str, u64) -> bool,
    ) -> bool {
        let mut changed = false;
        for (tab_id, activity) in &mut self.surfaces {
            if activity.phase == AgentPhase::Idle
                || activity.agent == TERMINAL_AGENT
                || activity.source != ActivitySource::Hook
                || now_ms.saturating_sub(activity.at_ms) < QUIET_AFTER_MS
                || (activity.phase.is_waiting() && !seen_after(tab_id, activity.at_ms))
            {
                continue;
            }
            if silent_ms(tab_id).is_some_and(|silent| silent >= QUIET_AFTER_MS) {
                activity.phase = AgentPhase::Idle;
                activity.since_ms = now_ms;
                activity.detail = None;
                changed = true;
            }
        }
        changed
    }
}

/// Working and waiting terminals in a project or group.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ActivityCounts {
    pub working: usize,
    pub waiting: usize,
    /// Idle after doing something, kept listed until closed.
    pub quiet: usize,
    /// Terminals whose process ended while nobody watched, unseen.
    pub exited: usize,
    /// Of those, the ones that failed (a non-zero code or a signal).
    pub failed: usize,
}

impl ActivityCounts {
    pub fn add_phase(&mut self, phase: Option<AgentPhase>) {
        match phase {
            Some(AgentPhase::Working) => self.working += 1,
            Some(phase) if phase.is_waiting() => self.waiting += 1,
            Some(_) => self.quiet += 1,
            None => {}
        }
    }

    pub fn add(&mut self, other: Self) {
        self.working += other.working;
        self.waiting += other.waiting;
        self.quiet += other.quiet;
        self.exited += other.exited;
        self.failed += other.failed;
    }

    /// Count one held exit nobody has seen yet.
    pub fn add_exit(&mut self, failed: bool) {
        self.exited += 1;
        self.failed += usize::from(failed);
    }
}

/// The one signal a project row (and its top-bar pill) shows:
/// waiting over unread over working.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectSignal {
    None,
    Working,
    Unread,
    Waiting,
}

impl ProjectSignal {
    pub fn of(counts: ActivityCounts, unread: bool) -> Self {
        if counts.waiting > 0 {
            Self::Waiting
        } else if unread {
            Self::Unread
        } else if counts.working > 0 {
            Self::Working
        } else {
            Self::None
        }
    }

    /// The pill shows "needs attention" only: waiting, else unread.
    pub fn needs_attention(self) -> bool {
        matches!(self, Self::Waiting | Self::Unread)
    }
}

pub const GLYPH_WAITING: &str = "\u{25C6}"; // ◆
pub const GLYPH_UNREAD: &str = "\u{25CF}"; // ●
pub const GLYPH_WORKING: &str = "\u{21BB}"; // ↻ (static: the tab spinner means recent output)
pub const GLYPH_IDLE: &str = "\u{25CB}"; // ○
pub const GLYPH_SHELL: &str = "\u{203A}"; // ›
pub const GLYPH_EXITED: &str = "\u{2715}"; // ✕

/// Glyph and spoken label of one terminal in a session list.
pub fn session_glyph(phase: Option<AgentPhase>, unread: bool) -> (&'static str, &'static str) {
    match phase {
        Some(AgentPhase::NeedsApproval) => (GLYPH_WAITING, "needs approval"),
        Some(AgentPhase::NeedsInput) => (GLYPH_WAITING, "needs input"),
        // Still working: the unread mark shows once it stops.
        Some(AgentPhase::Working) => (GLYPH_WORKING, "working"),
        _ if unread => (GLYPH_UNREAD, "unread"),
        Some(AgentPhase::Idle) => (GLYPH_IDLE, "waiting for a prompt"),
        None => (GLYPH_SHELL, "terminal"),
    }
}

/// "3 working, 1 needs you" for tooltips and accessible labels.
pub fn counts_summary(counts: ActivityCounts) -> Option<String> {
    let mut parts = Vec::new();
    if counts.waiting > 0 {
        parts.push(format!(
            "{} need{} you",
            counts.waiting,
            if counts.waiting == 1 { "s" } else { "" }
        ));
    }
    if counts.exited > 0 {
        parts.push(exited_summary(counts.exited, counts.failed));
    }
    if counts.working > 0 {
        parts.push(format!("{} working", counts.working));
    }
    (!parts.is_empty()).then(|| parts.join(", "))
}

/// "2 exited (1 failed)".
pub fn exited_summary(exited: usize, failed: usize) -> String {
    match failed {
        0 => format!("{exited} exited"),
        failed if failed == exited => format!("{exited} failed"),
        failed => format!("{exited} exited ({failed} failed)"),
    }
}

/// What a pending-panel entry is: an agent waiting for the user, or an
/// unread terminal (a finished reply or a notification).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PendingKind {
    Waiting,
    Unread,
    /// Listed last and compact: nothing to act on, but one click away.
    Working,
    /// Did something earlier and is quiet now; listed until closed.
    Quiet,
}

/// Order pending entries `(kind, at_ms, item)`: waiting first, then unread,
/// newest first within each; ties keep their sidebar order.
pub fn sort_pending<T>(entries: &mut [(PendingKind, u64, T)]) {
    entries.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
}

/// "now", "5m", "3h", "2d": how long ago `at_ms` was; empty when unknown.
pub fn ago_label(now_ms: u64, at_ms: u64) -> String {
    if at_ms == 0 {
        return String::new();
    }
    let minutes = now_ms.saturating_sub(at_ms) / 60_000;
    match minutes {
        0 => "now".to_string(),
        1..=59 => format!("{minutes}m"),
        60..=1439 => format!("{}h", minutes / 60),
        _ => format!("{}d", minutes / 1440),
    }
}

/// Now, in Unix ms.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or_default()
}

/// The agent name of a program status report that names no app.
pub const PROGRAM_STATUS_AGENT: &str = "agent";

/// The longest detail line taken from a program status report, in characters.
const PROGRAM_STATUS_DETAIL_CHARS: usize = 200;

/// What a program status report (OSC 7501) says its program does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProgramState {
    Idle,
    Working,
    /// Finished a piece of work the user has not looked at yet.
    Done,
    /// Cannot go on until the user does something; [`ProgramStatus::kind`]
    /// says what.
    Blocked,
    /// Failed and stopped.
    Error,
    /// Removes the program's record: it is gone.
    Clear,
}

/// What a blocked program needs from the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockedKind {
    None,
    Permission,
    Question,
    Auth,
}

/// One OSC 7501 event from a terminal, copied out of Ghostty's callback.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProgramStatus {
    /// A program reported its status.
    Report {
        state: ProgramState,
        kind: BlockedKind,
        id: Option<String>,
        app: Option<String>,
        title: Option<String>,
        msg: Option<String>,
    },
    /// The shell's prompt came back (OSC 133): whatever ran has ended.
    PromptStart,
}

/// Whether a terminal has a program reporting its status (OSC 7501), so the
/// end that a shell prompt implies is passed on only there, not on every
/// prompt of every terminal. The store keeps hook state safe either way: a
/// program's end never ends what hooks report.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProgramStatusGate {
    reporting: bool,
}

impl ProgramStatusGate {
    /// Whether `status` goes on to the tab's agent state. A report does, and
    /// starts a reporting run unless it clears; a prompt only ends a run that
    /// a report started. A clear (also what a terminal reset sends) always
    /// does, so it can drop a result the prompt left; it does not end the run,
    /// which may have other ids still going.
    pub fn pass(&mut self, status: &ProgramStatus) -> bool {
        match status {
            ProgramStatus::PromptStart => std::mem::take(&mut self.reporting),
            ProgramStatus::Report {
                state: ProgramState::Clear,
                ..
            } => true,
            ProgramStatus::Report { .. } => {
                self.reporting = true;
                true
            }
        }
    }
}

/// The agent event a program status report means for its tab (`tab_id` is
/// left empty for the caller to fill). A shell prompt ends only a passing
/// report and a clear any report (see [`ActivitySource`]); neither ends what
/// hooks report.
pub fn program_status_event(status: &ProgramStatus, at_ms: u64) -> AgentEvent {
    let ended = |agent: Option<&String>, session_id: Option<&String>, source| AgentEvent {
        tab_id: String::new(),
        agent: agent.map_or_else(|| PROGRAM_STATUS_AGENT.to_string(), Clone::clone),
        phase: None,
        session_id: session_id.cloned(),
        at_ms,
        detail: None,
        subagent: false,
        background: None,
        source,
    };
    let ProgramStatus::Report {
        state,
        kind,
        id,
        app,
        title,
        msg,
    } = status
    else {
        return ended(None, None, ActivitySource::Program);
    };
    let line = |text: &Option<String>| text.as_deref().and_then(one_line);
    let (phase, detail, source) = match state {
        ProgramState::Clear => {
            return ended(app.as_ref(), id.as_ref(), ActivitySource::ProgramResult)
        }
        ProgramState::Idle => (
            AgentPhase::Idle,
            line(title).or(line(msg)),
            ActivitySource::Program,
        ),
        ProgramState::Done => (
            AgentPhase::Idle,
            line(title).or(line(msg)),
            ActivitySource::ProgramResult,
        ),
        ProgramState::Working => (
            AgentPhase::Working,
            line(title).or(line(msg)),
            ActivitySource::Program,
        ),
        // The message is the request itself; the title only names the program.
        ProgramState::Blocked => (
            if *kind == BlockedKind::Permission {
                AgentPhase::NeedsApproval
            } else {
                AgentPhase::NeedsInput
            },
            line(msg).or(line(title)),
            ActivitySource::Program,
        ),
        ProgramState::Error => (
            AgentPhase::Idle,
            Some(
                line(msg)
                    .or(line(title))
                    .unwrap_or_else(|| "Error".to_string()),
            ),
            ActivitySource::ProgramResult,
        ),
    };
    AgentEvent {
        tab_id: String::new(),
        agent: app
            .as_deref()
            .map(str::trim)
            .filter(|app| !app.is_empty())
            .unwrap_or(PROGRAM_STATUS_AGENT)
            .to_string(),
        phase: Some(phase),
        session_id: id.clone(),
        at_ms,
        detail,
        subagent: false,
        background: None,
        source,
    }
}

/// The first non-blank line of `text`, trimmed and capped.
fn one_line(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    let mut chars = line.chars();
    let mut capped: String = chars.by_ref().take(PROGRAM_STATUS_DETAIL_CHARS).collect();
    if chars.next().is_some() {
        capped.push('…');
    }
    Some(capped)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(
        tab: &str,
        phase: Option<AgentPhase>,
        session: Option<&str>,
        at_ms: u64,
    ) -> AgentEvent {
        AgentEvent {
            tab_id: tab.to_string(),
            agent: "claude".to_string(),
            phase,
            session_id: session.map(str::to_string),
            at_ms,
            detail: None,
            subagent: false,
            background: None,
            source: ActivitySource::Hook,
        }
    }

    #[test]
    fn phases_parse_from_the_wire_names() {
        for (wire, phase) in [
            ("working", AgentPhase::Working),
            ("needs_approval", AgentPhase::NeedsApproval),
            ("needs_input", AgentPhase::NeedsInput),
            ("idle", AgentPhase::Idle),
        ] {
            assert_eq!(AgentPhase::parse(wire), Some(phase));
        }
        assert_eq!(AgentPhase::parse("ended"), None);
        assert_eq!(AgentPhase::parse("Working"), None);
    }

    #[test]
    fn an_end_clears_a_terminal_restored_quiet() {
        // Kept before a restart, then its resumed agent exits without a hook
        // of its own: the wrapper's end names the session, the entry does not.
        let mut store = ActivityStore::default();
        assert!(store.restore_quiet("t", "claude", 1_000, Some("old".into())));
        assert!(store.apply(event("t", None, Some("s"), 50_000)));
        assert!(store.get("t").is_none());
    }

    #[test]
    fn a_turn_runs_waits_resumes_and_ends() {
        use AgentPhase::*;
        let mut store = ActivityStore::default();
        let steps = [
            (Some(Idle), 1, true),           // session start
            (Some(Working), 2, true),        // prompt submitted
            (Some(NeedsApproval), 3, true),  // permission prompt
            (Some(NeedsApproval), 3, false), // the same hook twice
            (Some(Working), 4, true),        // tool ran after approval
            (Some(Idle), 5, true),           // stop: response ready
        ];
        for (phase, at, changed) in steps {
            assert_eq!(
                store.apply(event("t", phase, Some("s"), at)),
                changed,
                "{phase:?}@{at}"
            );
            assert_eq!(store.phase("t"), phase);
        }
        assert!(store.apply(event("t", None, Some("s"), 6)));
        assert_eq!(store.phase("t"), None);
    }

    #[test]
    fn the_detail_line_follows_what_the_agent_does() {
        let mut store = ActivityStore::default();
        let with = |phase, at, detail: Option<&str>| AgentEvent {
            detail: detail.map(str::to_string),
            ..event("t", Some(phase), Some("s"), at)
        };
        assert!(store.apply(with(AgentPhase::Working, 1, Some("fix the tabs"))));
        assert!(store.apply(with(AgentPhase::Working, 2, Some("Bash: cargo test"))));
        let detail = |store: &ActivityStore| store.get("t").unwrap().detail.clone();
        assert_eq!(detail(&store).as_deref(), Some("Bash: cargo test"));
        // No new line in the same phase keeps the last one.
        assert!(!store.apply(with(AgentPhase::Working, 3, None)));
        assert_eq!(detail(&store).as_deref(), Some("Bash: cargo test"));
        // A new phase without a line drops the old one.
        assert!(store.apply(with(AgentPhase::Idle, 4, None)));
        assert_eq!(detail(&store), None);
    }

    #[test]
    fn a_late_event_never_overwrites_a_newer_one() {
        let mut store = ActivityStore::default();
        store.apply(event("t", Some(AgentPhase::Working), Some("s"), 20));
        // The stop of the previous turn arrives after the new prompt.
        assert!(!store.apply(event("t", Some(AgentPhase::Idle), Some("s"), 10)));
        assert!(!store.apply(event("t", None, Some("s"), 10)));
        assert_eq!(store.phase("t"), Some(AgentPhase::Working));
    }

    #[test]
    fn the_end_of_another_session_does_not_clear_the_tab() {
        let mut store = ActivityStore::default();
        store.apply(event("t", Some(AgentPhase::Working), Some("new"), 5));
        assert!(!store.apply(event("t", None, Some("old"), 6)));
        assert_eq!(store.phase("t"), Some(AgentPhase::Working));
        // Unknown on either side: the end applies.
        assert!(store.apply(event("t", None, None, 7)));
        assert!(store.is_empty());
    }

    #[test]
    fn closed_tabs_drop_out() {
        let mut store = ActivityStore::default();
        store.apply(event("a", Some(AgentPhase::Working), None, 1));
        store.apply(event("b", Some(AgentPhase::NeedsInput), None, 1));
        assert!(store.retain_tabs(|tab| tab == "b"));
        assert_eq!(store.phase("a"), None);
        assert_eq!(store.phase("b"), Some(AgentPhase::NeedsInput));
        assert!(!store.retain_tabs(|tab| tab == "b"));
    }

    #[test]
    fn project_signal_prefers_waiting_then_unread_then_working() {
        let counts = |working, waiting| ActivityCounts {
            working,
            waiting,
            ..ActivityCounts::default()
        };
        let table = [
            (counts(0, 0), false, ProjectSignal::None),
            (counts(2, 0), false, ProjectSignal::Working),
            (counts(2, 0), true, ProjectSignal::Unread),
            (counts(0, 0), true, ProjectSignal::Unread),
            (counts(1, 1), true, ProjectSignal::Waiting),
            (counts(0, 3), false, ProjectSignal::Waiting),
        ];
        for (counts, unread, signal) in table {
            assert_eq!(
                ProjectSignal::of(counts, unread),
                signal,
                "{counts:?} {unread}"
            );
        }
        assert!(ProjectSignal::Waiting.needs_attention());
        assert!(ProjectSignal::Unread.needs_attention());
        assert!(!ProjectSignal::Working.needs_attention());
    }

    #[test]
    fn counts_add_up_and_read_out() {
        let mut counts = ActivityCounts::default();
        for phase in [
            Some(AgentPhase::Working),
            Some(AgentPhase::Working),
            Some(AgentPhase::NeedsApproval),
            Some(AgentPhase::Idle),
            None,
        ] {
            counts.add_phase(phase);
        }
        assert_eq!(
            counts,
            ActivityCounts {
                working: 2,
                waiting: 1,
                quiet: 1,
                ..ActivityCounts::default()
            }
        );
        assert_eq!(
            counts_summary(counts).as_deref(),
            Some("1 needs you, 2 working")
        );
        assert_eq!(counts_summary(ActivityCounts::default()), None);
        assert_eq!(
            counts_summary(ActivityCounts {
                working: 0,
                waiting: 2,
                quiet: 0,
                ..ActivityCounts::default()
            })
            .as_deref(),
            Some("2 need you")
        );
        // Terminals that ended unseen, louder when they failed.
        let mut exits = ActivityCounts::default();
        exits.add_exit(true);
        exits.add_exit(false);
        exits.add(counts);
        assert_eq!((exits.exited, exits.failed), (2, 1));
        assert_eq!(
            counts_summary(exits).as_deref(),
            Some("1 needs you, 2 exited (1 failed), 2 working")
        );
        assert_eq!(exited_summary(1, 1), "1 failed");
        assert_eq!(exited_summary(3, 0), "3 exited");
    }

    #[test]
    fn pending_entries_put_waiting_first_then_newest() {
        let mut entries = vec![
            (PendingKind::Unread, 10, "old reply"),
            (PendingKind::Waiting, 5, "old question"),
            (PendingKind::Unread, 30, "new reply"),
            (PendingKind::Waiting, 20, "new question"),
            (PendingKind::Unread, 30, "same time, later in sidebar"),
        ];
        sort_pending(&mut entries);
        let order: Vec<&str> = entries.iter().map(|(_, _, item)| *item).collect();
        assert_eq!(
            order,
            [
                "new question",
                "old question",
                "new reply",
                "same time, later in sidebar",
                "old reply"
            ]
        );
    }

    #[test]
    fn ago_labels_round_down() {
        let now = 10 * 24 * 3_600_000;
        assert_eq!(ago_label(now, 0), "");
        assert_eq!(ago_label(now, now - 30_000), "now");
        assert_eq!(ago_label(now, now - 5 * 60_000), "5m");
        assert_eq!(ago_label(now, now - 3 * 3_600_000 - 1), "3h");
        assert_eq!(ago_label(now, now - 2 * 86_400_000), "2d");
        // A clock that went backwards reads as now.
        assert_eq!(ago_label(now, now + 60_000), "now");
    }

    #[test]
    fn session_glyphs_put_waiting_over_working_over_unread() {
        assert_eq!(
            session_glyph(Some(AgentPhase::NeedsApproval), true).0,
            GLYPH_WAITING
        );
        // A note that came while it works waits until it stops.
        assert_eq!(
            session_glyph(Some(AgentPhase::Working), true).0,
            GLYPH_WORKING
        );
        assert_eq!(session_glyph(Some(AgentPhase::Idle), true).0, GLYPH_UNREAD);
        assert_eq!(
            session_glyph(Some(AgentPhase::Working), false).0,
            GLYPH_WORKING
        );
        assert_eq!(session_glyph(None, false).0, GLYPH_SHELL);
        assert_eq!(
            session_glyph(Some(AgentPhase::Idle), false).1,
            "waiting for a prompt"
        );
    }

    #[test]
    fn quiet_working_or_waiting_agent_settles_to_idle() {
        let mut store = ActivityStore::default();
        for (tab, phase) in [
            ("working", AgentPhase::Working),
            ("approval", AgentPhase::NeedsApproval),
            ("question", AgentPhase::NeedsInput),
            ("idle", AgentPhase::Idle),
            ("busy", AgentPhase::Working),
            ("untracked", AgentPhase::Working),
            ("fresh", AgentPhase::Working),
        ] {
            let at = if tab == "fresh" { 95_000 } else { 1_000 };
            store.apply(event(tab, Some(phase), Some("s"), at));
        }
        let silent = |tab: &str| match tab {
            "busy" => Some(300),
            "untracked" => None,
            _ => Some(QUIET_AFTER_MS),
        };
        let seen = |_: &str, _: u64| true;
        assert!(store.settle_quiet(100_000, silent, seen));
        for tab in ["working", "approval", "question", "idle"] {
            assert_eq!(store.phase(tab), Some(AgentPhase::Idle), "{tab}");
        }
        // Still drawing, output not tracked, or a hook less than 10 s ago.
        for tab in ["busy", "untracked", "fresh"] {
            assert_eq!(store.phase(tab), Some(AgentPhase::Working), "{tab}");
        }
        assert!(!store.settle_quiet(100_000, silent, seen));
    }

    #[test]
    fn a_hook_after_settling_still_applies() {
        let mut store = ActivityStore::default();
        store.apply(event("t", Some(AgentPhase::Working), Some("s"), 1_000));
        assert!(store.settle_quiet(20_000, |_| Some(15_000), |_, _| true));
        assert!(store.apply(event("t", Some(AgentPhase::Working), Some("s"), 21_000)));
        assert_eq!(store.phase("t"), Some(AgentPhase::Working));
    }

    #[test]
    fn a_quiet_waiting_agent_stays_until_the_user_saw_it() {
        let mut store = ActivityStore::default();
        store.apply(event(
            "asked",
            Some(AgentPhase::NeedsInput),
            Some("s"),
            1_000,
        ));
        store.apply(event(
            "working",
            Some(AgentPhase::Working),
            Some("s"),
            1_000,
        ));
        let silent = |_: &str| Some(QUIET_AFTER_MS);
        // Not on screen since it asked (seen only before): the question stays.
        assert!(store.settle_quiet(20_000, silent, |_, at| at < 500));
        assert_eq!(store.phase("asked"), Some(AgentPhase::NeedsInput));
        assert_eq!(store.phase("working"), Some(AgentPhase::Idle));
        // Seen after it asked, then silent: answered or denied there.
        assert!(store.settle_quiet(20_000, silent, |_, at| at <= 5_000));
        assert_eq!(store.phase("asked"), Some(AgentPhase::Idle));
    }

    #[test]
    fn a_phase_keeps_its_start_time_while_it_lasts() {
        let mut store = ActivityStore::default();
        store.apply(event("t", Some(AgentPhase::Working), Some("s"), 1_000));
        store.apply(event("t", Some(AgentPhase::Working), Some("s"), 5_000));
        assert_eq!(store.get("t").unwrap().since_ms, 1_000);
        store.apply(event(
            "t",
            Some(AgentPhase::NeedsApproval),
            Some("s"),
            7_000,
        ));
        assert_eq!(store.get("t").unwrap().since_ms, 7_000);
    }

    #[test]
    fn a_new_session_starts_its_phase_over() {
        let mut store = ActivityStore::default();
        let mut finished = event("t", Some(AgentPhase::Idle), Some("old"), 1_000);
        finished.detail = Some("Old reply".to_string());
        store.apply(finished);
        // The old agent was killed without an end hook; a new one goes idle.
        store.apply(event("t", Some(AgentPhase::Idle), Some("new"), 60_000));
        let activity = store.get("t").unwrap();
        assert_eq!(activity.since_ms, 60_000);
        assert_eq!(activity.detail, None, "the old session's line is dropped");
        // The same session keeps both.
        let mut again = event("t", Some(AgentPhase::Idle), Some("new"), 70_000);
        again.detail = Some("New reply".to_string());
        store.apply(again);
        store.apply(event("t", Some(AgentPhase::Idle), Some("new"), 80_000));
        let activity = store.get("t").unwrap();
        assert_eq!(activity.since_ms, 60_000);
        assert_eq!(activity.detail.as_deref(), Some("New reply"));
    }

    #[test]
    fn a_plain_terminal_works_while_it_prints_and_stays_listed_after() {
        let mut store = ActivityStore::default();
        assert_eq!(store.track_terminal("t", 1_000, None), TerminalChange::None);
        assert!(store.get("t").is_none(), "a quiet terminal is not listed");
        assert_eq!(
            store.track_terminal("t", 2_000, Some(1_500)),
            TerminalChange::Started
        );
        let activity = store.get("t").unwrap();
        assert_eq!(activity.phase, AgentPhase::Working);
        assert_eq!(activity.since_ms, 1_500);
        assert_eq!(
            store.track_terminal("t", 3_000, Some(1_500)),
            TerminalChange::None
        );
        assert_eq!(
            store.track_terminal("t", 9_000, None),
            TerminalChange::Finished
        );
        assert_eq!(store.phase("t"), Some(AgentPhase::Idle));
        assert_eq!(
            store.track_terminal("t", 10_000, None),
            TerminalChange::None
        );
        // Closing it drops it until it prints again.
        assert!(store.dismiss("t"));
        assert!(store.get("t").is_none());
        assert_eq!(
            store.track_terminal("t", 20_000, Some(19_000)),
            TerminalChange::Started
        );
        assert!(!store.dismiss("t"), "a working terminal cannot be closed");
    }

    #[test]
    fn agent_hooks_win_over_a_guess_from_output() {
        let mut store = ActivityStore::default();
        store.track_terminal("t", 5_000, Some(4_000));
        // A hook that ran just before the guess still applies.
        assert!(store.apply(event("t", Some(AgentPhase::NeedsApproval), None, 4_900)));
        assert_eq!(store.phase("t"), Some(AgentPhase::NeedsApproval));
        // Output no longer moves an agent's state.
        assert_eq!(store.track_terminal("t", 6_000, None), TerminalChange::None);
        assert_eq!(store.phase("t"), Some(AgentPhase::NeedsApproval));
        assert!(!store.dismiss("t"), "a waiting agent cannot be closed");
    }

    #[test]
    fn an_unread_terminal_is_kept_as_idle() {
        let mut store = ActivityStore::default();
        assert!(store.keep("t", 1_000));
        assert!(!store.keep("t", 2_000));
        assert_eq!(store.phase("t"), Some(AgentPhase::Idle));
        store.apply(event("u", Some(AgentPhase::Working), None, 1_000));
        assert!(!store.keep("u", 2_000), "an agent's state is left alone");
        assert_eq!(store.phase("u"), Some(AgentPhase::Working));
    }

    #[test]
    fn answering_a_permission_dialog_resumes_working() {
        let mut store = ActivityStore::default();
        store.apply(event(
            "t",
            Some(AgentPhase::NeedsApproval),
            Some("s"),
            5_000,
        ));
        assert!(!store.answered("t", 4_000), "a key from before the dialog");
        assert!(store.answered("t", 6_000));
        assert_eq!(store.phase("t"), Some(AgentPhase::Working));
        assert!(!store.answered("t", 7_000), "only a waiting approval");
        // A question stays until its tool ends (a hook says so at once).
        store.apply(event("t", Some(AgentPhase::NeedsInput), Some("s"), 8_000));
        assert!(!store.answered("t", 9_000));
        // Its tool ends (PostToolUse), then the next tool asks for approval.
        store.apply(event("t", Some(AgentPhase::Working), Some("s"), 9_500));
        store.apply(event(
            "t",
            Some(AgentPhase::NeedsApproval),
            Some("s"),
            10_000,
        ));
        assert!(store.answered("t", 11_000));
        assert!(store.apply(event("t", Some(AgentPhase::Idle), Some("s"), 12_000)));
    }

    #[test]
    fn an_agent_s_last_output_is_not_the_shell_working() {
        let mut store = ActivityStore::default();
        store.apply(event("t", Some(AgentPhase::Working), Some("s"), 1_000));
        // The user quits the agent: its session ends at 5_000, while the run
        // of output it drew since 2_000 (and its exit screen) still counts.
        assert!(store.apply(event("t", None, Some("s"), 5_000)));
        assert_eq!(
            store.track_terminal("t", 6_000, Some(2_000)),
            TerminalChange::None
        );
        assert!(
            store.get("t").is_none(),
            "not listed for the agent's output"
        );
        // Output the shell makes afterwards is its own.
        assert_eq!(
            store.track_terminal("t", 20_000, Some(19_000)),
            TerminalChange::Started
        );
    }

    #[test]
    fn a_late_hook_from_before_the_end_does_not_revive_the_agent() {
        let mut store = ActivityStore::default();
        store.apply(event("t", Some(AgentPhase::Working), Some("s"), 1_000));
        assert!(store.apply(event("t", None, Some("s"), 3_000)));
        assert!(store.get("t").is_none());
        // A PostToolUse sent at 2_000 arrives after the end.
        assert!(!store.apply(event("t", Some(AgentPhase::Working), Some("s"), 2_000)));
        assert!(store.get("t").is_none());
        // A new session afterwards still starts.
        assert!(store.apply(event("t", Some(AgentPhase::Working), Some("n"), 4_000)));
        assert_eq!(store.phase("t"), Some(AgentPhase::Working));
        // Closing the tab forgets it, so its id carries nothing over.
        store.retain_tabs(|_| false);
        assert!(store.apply(event("t", Some(AgentPhase::Working), None, 10)));
    }
    #[test]
    fn a_turn_paused_on_background_work_stays_out_of_close_quiet() {
        let paused = |at_ms, detail: &str| AgentEvent {
            background: Some(true),
            detail: Some(detail.to_string()),
            ..event("t", Some(AgentPhase::Idle), Some("s"), at_ms)
        };
        let mut store = ActivityStore::default();
        store.apply(event("t", Some(AgentPhase::Working), Some("s"), 1));
        assert!(store.apply(paused(2, "Background: cargo test")));
        store.apply(event("done", Some(AgentPhase::Idle), Some("d"), 2));
        let current = store.get("t").unwrap();
        assert_eq!(current.phase, AgentPhase::Idle);
        assert!(current.background);
        assert_eq!(current.detail.as_deref(), Some("Background: cargo test"));
        assert_eq!(store.idle_tabs(), ["done"]);
        // Claude Code's idle reminder a minute later cannot tell: it stays.
        assert!(!store.apply(event("t", Some(AgentPhase::Idle), Some("s"), 3)));
        let current = store.get("t").unwrap();
        assert!(current.background);
        assert_eq!(current.detail.as_deref(), Some("Background: cargo test"));
        // It wakes up and ends its turn for good: done, and the line that
        // named the command goes with it.
        assert!(store.apply(AgentEvent {
            background: Some(false),
            ..event("t", Some(AgentPhase::Idle), Some("s"), 4)
        }));
        let current = store.get("t").unwrap();
        assert!(!current.background);
        assert_eq!(current.detail, None);
        let mut idle = store.idle_tabs();
        idle.sort_unstable();
        assert_eq!(idle, ["done", "t"]);
        // Only an idle report pauses: a working one never carries it over,
        // and the reminder after it does not bring the pause back.
        store.apply(paused(5, "Background: npm run dev"));
        store.apply(AgentEvent {
            background: Some(true),
            ..event("t", Some(AgentPhase::Working), Some("s"), 6)
        });
        assert!(!store.get("t").unwrap().background);
        store.apply(event("t", Some(AgentPhase::Idle), Some("s"), 7));
        assert!(!store.get("t").unwrap().background);
    }

    #[test]
    fn a_subagent_tool_answers_only_a_subagent_wait() {
        let main = |phase, at_ms, detail: &str| AgentEvent {
            detail: Some(detail.to_string()),
            ..event("t", Some(phase), Some("s"), at_ms)
        };
        let sub = |phase, at_ms, detail: Option<&str>| AgentEvent {
            subagent: true,
            detail: detail.map(str::to_string),
            ..event("t", Some(phase), Some("s"), at_ms)
        };
        let mut store = ActivityStore::default();
        // The main agent's turn ended while a background agent runs.
        store.apply(main(AgentPhase::Working, 1, "Waiting on: polling"));
        assert!(!store.apply(sub(AgentPhase::Working, 2, None)));
        let current = store.get("t").unwrap();
        assert_eq!(current.detail.as_deref(), Some("Waiting on: polling"));
        // The main agent asks: a background agent going on keeps the question.
        store.apply(main(AgentPhase::NeedsInput, 3, "Which colour?"));
        assert!(!store.apply(sub(AgentPhase::Working, 4, None)));
        assert_eq!(store.phase("t"), Some(AgentPhase::NeedsInput));
        // The background agent asks; once answered it goes on, and that
        // clears its question.
        store.apply(main(AgentPhase::Working, 5, "Waiting on: polling"));
        store.apply(sub(
            AgentPhase::NeedsInput,
            6,
            Some("builder needs your input"),
        ));
        assert!(store.get("t").unwrap().subagent_wait);
        // Its generic follow-up joins the wait and keeps whose it is.
        store.apply(event("t", Some(AgentPhase::NeedsInput), Some("s"), 7));
        assert!(store.get("t").unwrap().subagent_wait);
        assert!(store.apply(sub(AgentPhase::Working, 8, None)));
        let current = store.get("t").unwrap();
        assert_eq!(current.phase, AgentPhase::Working);
        assert!(!current.subagent_wait);
        // A subagent's tool on a terminal with no entry adds none.
        assert!(!store.apply(AgentEvent {
            subagent: true,
            ..event("u", Some(AgentPhase::Working), Some("s"), 9)
        }));
        assert!(store.get("u").is_none());
    }

    #[test]
    fn one_wait_keeps_its_first_sign_and_line() {
        let with = |phase, at_ms, detail: &str| AgentEvent {
            detail: Some(detail.to_string()),
            ..event("t", Some(phase), Some("s"), at_ms)
        };
        let mut store = ActivityStore::default();
        // Claude Code: a question through PermissionRequest, then the generic
        // permission notification six seconds later.
        store.apply(with(AgentPhase::Working, 1, "Read: main.rs"));
        store.apply(with(AgentPhase::NeedsInput, 2, "Which colour?"));
        store.apply(event("t", Some(AgentPhase::NeedsApproval), Some("s"), 3));
        let current = store.get("t").unwrap();
        assert_eq!(current.phase, AgentPhase::NeedsInput);
        assert_eq!(current.detail.as_deref(), Some("Which colour?"));
        // An approval keeps the tool it names.
        store.apply(with(AgentPhase::Working, 4, "AskUserQuestion"));
        store.apply(with(AgentPhase::NeedsApproval, 5, "Bash: touch hello.txt"));
        store.apply(event("t", Some(AgentPhase::NeedsApproval), Some("s"), 6));
        let current = store.get("t").unwrap();
        assert_eq!(current.phase, AgentPhase::NeedsApproval);
        assert_eq!(current.detail.as_deref(), Some("Bash: touch hello.txt"));
        // A second request right after (parallel tools) names its own tool.
        store.apply(with(AgentPhase::NeedsApproval, 7, "Bash: git push"));
        assert_eq!(
            store.get("t").unwrap().detail.as_deref(),
            Some("Bash: git push")
        );
        // Working again ends the wait; the next one starts fresh.
        store.apply(with(AgentPhase::Working, 8, "Bash: git push"));
        store.apply(with(AgentPhase::NeedsApproval, 9, "Bash: rm hello.txt"));
        assert_eq!(
            store.get("t").unwrap().detail.as_deref(),
            Some("Bash: rm hello.txt")
        );
    }

    fn report(state: ProgramState, kind: BlockedKind) -> ProgramStatus {
        ProgramStatus::Report {
            state,
            kind,
            id: Some("sync".into()),
            app: Some("demo".into()),
            title: None,
            msg: None,
        }
    }

    /// A report with a title and a message.
    fn said(state: ProgramState, kind: BlockedKind, title: &str, msg: &str) -> ProgramStatus {
        ProgramStatus::Report {
            state,
            kind,
            id: Some("sync".into()),
            app: Some("demo".into()),
            title: (!title.is_empty()).then(|| title.to_string()),
            msg: (!msg.is_empty()).then(|| msg.to_string()),
        }
    }

    /// Apply a program status event to tab `t`.
    fn apply_status(store: &mut ActivityStore, status: &ProgramStatus, at_ms: u64) -> bool {
        store.apply(AgentEvent {
            tab_id: "t".into(),
            ..program_status_event(status, at_ms)
        })
    }

    #[test]
    fn program_status_reports_map_to_agent_phases() {
        use ActivitySource::{Program, ProgramResult};
        use AgentPhase::*;
        use BlockedKind as K;
        use ProgramState as S;
        for (state, kind, phase, source) in [
            (S::Idle, K::None, Some(Idle), Program),
            (S::Working, K::None, Some(Working), Program),
            (S::Done, K::None, Some(Idle), ProgramResult),
            (S::Blocked, K::Permission, Some(NeedsApproval), Program),
            (S::Blocked, K::Question, Some(NeedsInput), Program),
            (S::Blocked, K::Auth, Some(NeedsInput), Program),
            (S::Blocked, K::None, Some(NeedsInput), Program),
            (S::Error, K::None, Some(Idle), ProgramResult),
            (S::Clear, K::None, None, ProgramResult),
        ] {
            let event = program_status_event(&report(state, kind), 7);
            assert_eq!(event.phase, phase, "{state:?} {kind:?}");
            assert_eq!(event.source, source, "{state:?} {kind:?}");
            assert_eq!(event.agent, "demo");
            assert_eq!(event.session_id.as_deref(), Some("sync"));
            assert_eq!(event.at_ms, 7);
            assert!(!event.subagent);
            assert_eq!(event.background, None);
        }
        let ended = program_status_event(&ProgramStatus::PromptStart, 9);
        assert_eq!(
            (ended.phase, ended.session_id, ended.at_ms, ended.source),
            (None, None, 9, Program)
        );
    }

    #[test]
    fn program_status_details_are_one_line() {
        let with = |state, app: Option<&str>, title: Option<&str>, msg: Option<&str>| {
            program_status_event(
                &ProgramStatus::Report {
                    state,
                    kind: BlockedKind::None,
                    id: None,
                    app: app.map(str::to_string),
                    title: title.map(str::to_string),
                    msg: msg.map(str::to_string),
                },
                1,
            )
        };
        let working = with(
            ProgramState::Working,
            Some("  "),
            Some("  build\nmore"),
            Some("m"),
        );
        assert_eq!(working.agent, PROGRAM_STATUS_AGENT);
        assert_eq!(working.session_id, None);
        assert_eq!(working.detail.as_deref(), Some("build"));
        let msg_only = with(
            ProgramState::Working,
            None,
            Some(" \n "),
            Some("\n step 2 "),
        );
        assert_eq!(msg_only.detail.as_deref(), Some("step 2"));
        assert_eq!(with(ProgramState::Idle, None, None, None).detail, None);
        // Done and idle name the program by its title, like working.
        let done = with(ProgramState::Done, None, Some("sync"), Some("3 files"));
        assert_eq!(done.detail.as_deref(), Some("sync"));
        // A blocked program shows what it asks (the message), else its title.
        let asks = with(
            ProgramState::Blocked,
            None,
            Some("deploy"),
            Some("Push to prod?"),
        );
        assert_eq!(asks.detail.as_deref(), Some("Push to prod?"));
        let titled = with(ProgramState::Blocked, None, Some("deploy"), None);
        assert_eq!(titled.detail.as_deref(), Some("deploy"));
        // An error keeps its message over the title, and says so without one.
        let error = with(ProgramState::Error, None, Some("sync"), Some("disk full"));
        assert_eq!(error.detail.as_deref(), Some("disk full"));
        let bare = with(ProgramState::Error, None, None, None);
        assert_eq!(bare.detail.as_deref(), Some("Error"));
        let long = with(ProgramState::Working, None, Some(&"é".repeat(300)), None);
        let detail = long.detail.unwrap();
        assert_eq!(detail.chars().count(), PROGRAM_STATUS_DETAIL_CHARS + 1);
        assert!(detail.ends_with('…'));
    }

    #[test]
    fn a_prompt_ends_only_a_program_that_reported() {
        let mut gate = ProgramStatusGate::default();
        let working = report(ProgramState::Working, BlockedKind::None);
        let clear = report(ProgramState::Clear, BlockedKind::None);
        // An ordinary shell prompt says nothing of an agent its hooks report
        // on. A clear (also what a terminal reset sends) always goes on: the
        // store lets it end only a program's report.
        assert!(!gate.pass(&ProgramStatus::PromptStart));
        assert!(gate.pass(&clear));
        assert!(!gate.pass(&ProgramStatus::PromptStart));
        // A reporting program's run ends at the next prompt, once.
        assert!(gate.pass(&working));
        assert!(gate.pass(&report(ProgramState::Idle, BlockedKind::None)));
        assert!(gate.pass(&ProgramStatus::PromptStart));
        assert!(!gate.pass(&ProgramStatus::PromptStart));
        // A clear of one id leaves the run going: other ids may still work.
        assert!(gate.pass(&working));
        assert!(gate.pass(&clear));
        assert!(gate.pass(&ProgramStatus::PromptStart));
        assert!(!gate.pass(&ProgramStatus::PromptStart));
    }

    #[test]
    fn a_program_status_run_shows_and_ends_in_the_store() {
        let mut store = ActivityStore::default();
        assert!(apply_status(
            &mut store,
            &report(ProgramState::Working, BlockedKind::None),
            1
        ));
        assert_eq!(store.get("t").unwrap().agent, "demo");
        assert!(apply_status(
            &mut store,
            &report(ProgramState::Blocked, BlockedKind::Permission),
            2
        ));
        assert_eq!(store.phase("t"), Some(AgentPhase::NeedsApproval));
        assert!(apply_status(&mut store, &ProgramStatus::PromptStart, 3));
        assert_eq!(store.phase("t"), None);
    }

    #[test]
    fn a_program_report_is_not_guessed_at() {
        let mut store = ActivityStore::default();
        apply_status(
            &mut store,
            &report(ProgramState::Working, BlockedKind::None),
            1_000,
        );
        // Silent for long: a program that works says so until it stops.
        assert!(!store.settle_quiet(100_000, |_| Some(90_000), |_, _| true));
        assert_eq!(store.phase("t"), Some(AgentPhase::Working));
        // A key does not answer its permission request: its next report does.
        apply_status(
            &mut store,
            &report(ProgramState::Blocked, BlockedKind::Permission),
            2_000,
        );
        assert!(!store.answered("t", 3_000));
        assert!(!store.settle_quiet(100_000, |_| Some(90_000), |_, _| true));
        assert_eq!(store.phase("t"), Some(AgentPhase::NeedsApproval));
        // A hook's state in the same tab is still guessed at.
        store.apply(event(
            "t",
            Some(AgentPhase::NeedsApproval),
            Some("s"),
            4_000,
        ));
        assert!(store.answered("t", 5_000));
        assert_eq!(store.phase("t"), Some(AgentPhase::Working));
        assert!(store.settle_quiet(100_000, |_| Some(90_000), |_, _| true));
        assert_eq!(store.phase("t"), Some(AgentPhase::Idle));
    }

    #[test]
    fn a_program_end_never_ends_what_hooks_report() {
        let mut store = ActivityStore::default();
        // A program ran and reported here; later Claude runs, its hooks report.
        apply_status(
            &mut store,
            &report(ProgramState::Working, BlockedKind::None),
            1,
        );
        store.apply(event("t", Some(AgentPhase::Working), Some("claude-1"), 2));
        // The next prompt, and a clear with or without an id, leave Claude.
        assert!(!apply_status(&mut store, &ProgramStatus::PromptStart, 3));
        assert!(!apply_status(
            &mut store,
            &report(ProgramState::Clear, BlockedKind::None),
            4
        ));
        let anonymous = ProgramStatus::Report {
            state: ProgramState::Clear,
            kind: BlockedKind::None,
            id: None,
            app: None,
            title: None,
            msg: None,
        };
        assert!(!apply_status(&mut store, &anonymous, 5));
        let current = store.get("t").unwrap();
        assert_eq!(
            (current.agent.as_str(), current.phase),
            ("claude", AgentPhase::Working)
        );
        // Its own end hook still ends it.
        assert!(store.apply(event("t", None, Some("claude-1"), 6)));
    }

    #[test]
    fn each_program_report_replaces_the_last() {
        let mut store = ActivityStore::default();
        let detail = |store: &ActivityStore| store.get("t").unwrap().detail.clone();
        apply_status(
            &mut store,
            &said(
                ProgramState::Blocked,
                BlockedKind::Permission,
                "",
                "Delete 3 files?",
            ),
            1,
        );
        // A question with no message is a question with no line, not the
        // approval it follows (hook reports merge; a program's do not).
        assert!(apply_status(
            &mut store,
            &report(ProgramState::Blocked, BlockedKind::Question),
            2
        ));
        assert_eq!(store.phase("t"), Some(AgentPhase::NeedsInput));
        assert_eq!(detail(&store), None);
        // Working with a line, then without one: the line goes.
        apply_status(
            &mut store,
            &said(ProgramState::Working, BlockedKind::None, "build", ""),
            3,
        );
        assert_eq!(detail(&store).as_deref(), Some("build"));
        assert!(apply_status(
            &mut store,
            &report(ProgramState::Working, BlockedKind::None),
            4
        ));
        assert_eq!(detail(&store), None);
        // The same phase keeps its start time.
        assert_eq!(store.get("t").unwrap().since_ms, 3);
    }

    #[test]
    fn a_prompt_leaves_a_result_until_the_next_report_or_clear() {
        let mut store = ActivityStore::default();
        // Passing states end at the prompt.
        for (at, state, kind) in [
            (1, ProgramState::Working, BlockedKind::None),
            (3, ProgramState::Idle, BlockedKind::None),
            (5, ProgramState::Blocked, BlockedKind::Question),
        ] {
            assert!(apply_status(&mut store, &report(state, kind), at));
            assert!(apply_status(
                &mut store,
                &ProgramStatus::PromptStart,
                at + 1
            ));
            assert_eq!(store.phase("t"), None, "{state:?}");
        }
        // A result stays, with its line.
        apply_status(
            &mut store,
            &said(ProgramState::Error, BlockedKind::None, "sync", "disk full"),
            7,
        );
        assert!(!apply_status(&mut store, &ProgramStatus::PromptStart, 8));
        let current = store.get("t").unwrap();
        assert_eq!(current.phase, AgentPhase::Idle);
        assert_eq!(current.detail.as_deref(), Some("disk full"));
        // A new run replaces it.
        assert!(apply_status(
            &mut store,
            &report(ProgramState::Working, BlockedKind::None),
            9
        ));
        assert_eq!(store.phase("t"), Some(AgentPhase::Working));
        apply_status(
            &mut store,
            &said(ProgramState::Done, BlockedKind::None, "synced", ""),
            10,
        );
        assert!(!apply_status(&mut store, &ProgramStatus::PromptStart, 11));
        assert_eq!(store.get("t").unwrap().detail.as_deref(), Some("synced"));
        // A clear drops it.
        assert!(apply_status(
            &mut store,
            &report(ProgramState::Clear, BlockedKind::None),
            12
        ));
        assert_eq!(store.phase("t"), None);
    }
}

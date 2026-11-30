//! Expanding the collapsed workspaces while the bar modifier is held.
//!
//! sway reports the modifier of a bar in `mode hide` as `bar_state_update`
//! events: `visible_by_modifier` turns true on press and false on release.
//! The user's real bar docks and gets none, so a second, invisible bar
//! (`mode hide`, `swaybar_command true`) is configured only to produce them.
//!
//! The same events arrive for every `$mod+…` binding. So the bar expands only
//! once the modifier has been held for `expand_delay_ms` (`[bar.workspaces]`)
//! on its own — a binding run meanwhile (sway's `binding` event) starts the
//! wait over, so a quick binding leaves it folded — and collapses at once on
//! release. Once expanded, bindings leave it open. Keys without a binding are
//! not reported by sway and do not restart the wait. The state goes to the DB
//! (`bar_expanded`) rather than living here, because swayg's own commands
//! redraw the bar too, and a `$mod+l` pressed while expanded must not fold it.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Mutex;

use sway_groups_config::SwaygConfig;
use sway_groups_core::db::DatabaseManager;
use sway_groups_core::services::WaybarSyncService;
use sway_groups_core::sway::SwayIpcClient;
use tracing::{error, info, warn};

/// What an event asks of the watcher.
#[derive(Debug, PartialEq, Eq)]
enum Step {
    /// Wait for the delay, then expand if the generation is still current.
    Wait(u64),
    /// Fold the bar back.
    Fold,
    /// Nothing.
    Stay,
}

/// The modifier as far as expanding goes.
#[derive(Debug, Default)]
struct Hold {
    /// Bumped by every event that starts or ends a wait; a wait that finds it
    /// moved on was overtaken by a binding or a release.
    generation: u64,
    held: bool,
    expanded: bool,
}

impl Hold {
    /// The modifier went down (`held`) or up.
    fn modifier(&mut self, held: bool) -> Step {
        self.generation += 1;
        self.held = held;
        if held {
            Step::Wait(self.generation)
        } else if std::mem::take(&mut self.expanded) {
            Step::Fold
        } else {
            Step::Stay
        }
    }

    /// sway ran a binding: while the modifier is held but the bar not yet
    /// expanded, the wait starts over.
    fn binding(&mut self) -> Step {
        if !self.held || self.expanded {
            return Step::Stay;
        }
        self.generation += 1;
        Step::Wait(self.generation)
    }

    /// The wait of `generation` is over; whether the bar expands now.
    fn elapsed(&mut self, generation: u64) -> bool {
        if generation != self.generation || !self.held || self.expanded {
            return false;
        }
        self.expanded = true;
        true
    }
}

#[derive(Clone)]
pub struct ModifierWatcher {
    db_path: PathBuf,
    ipc: SwayIpcClient,
    config: Arc<SwaygConfig>,
    hold: Arc<std::sync::Mutex<Hold>>,
    /// Serialises the DB writes, so an expand and a release racing each
    /// other cannot leave the older state on record.
    writing: Arc<Mutex<()>>,
}

impl ModifierWatcher {
    pub fn new(db_path: PathBuf, ipc: SwayIpcClient, config: Arc<SwaygConfig>) -> Self {
        Self {
            db_path,
            ipc,
            config,
            hold: Arc::new(std::sync::Mutex::new(Hold::default())),
            writing: Arc::new(Mutex::new(())),
        }
    }

    /// Clear a `bar_expanded` left behind by a daemon that died while the
    /// modifier was held. It does not redraw: the daemon has not subscribed
    /// yet, and the next redraw folds the bar anyway.
    pub async fn reset(&self) {
        self.write(false).await;
    }

    /// Note a `bar_state_update` event payload.
    pub fn bar_state_update(&self, payload: &[u8]) {
        let event: serde_json::Value = match serde_json::from_slice(payload) {
            Ok(v) => v,
            Err(e) => {
                warn!("Failed to parse bar_state_update event: {}", e);
                return;
            }
        };
        let held = event
            .get("visible_by_modifier")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let step = self.hold().modifier(held);
        self.take(step);
    }

    /// Note a `binding` event.
    pub fn binding(&self) {
        let step = self.hold().binding();
        self.take(step);
    }

    fn hold(&self) -> std::sync::MutexGuard<'_, Hold> {
        self.hold.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn take(&self, step: Step) {
        let watcher = self.clone();
        match step {
            Step::Wait(generation) => {
                let delay = Duration::from_millis(self.config.bar.workspaces.expand_delay_ms);
                tokio::spawn(async move {
                    tokio::time::sleep(delay).await;
                    if watcher.hold().elapsed(generation) {
                        watcher.write(true).await;
                    }
                });
            }
            Step::Fold => {
                tokio::spawn(async move { watcher.write(true).await });
            }
            Step::Stay => {}
        }
    }

    /// Put the current state on record and, if `redraw`, redraw the bar. It
    /// reads the state only once it holds the lock, so the last writer always
    /// writes the latest.
    async fn write(&self, redraw: bool) {
        let _writing = self.writing.lock().await;
        let expanded = self.hold().expanded;
        let db = match DatabaseManager::new(self.db_path.clone()).await {
            Ok(db) => db,
            Err(e) => {
                error!("Failed to open DB '{}': {}", self.db_path.display(), e);
                return;
            }
        };
        let waybar = WaybarSyncService::with_config(db, self.ipc.clone(), &self.config);
        if let Err(e) = waybar.set_bar_expanded(expanded).await {
            warn!("Failed to set bar_expanded = {}: {}", expanded, e);
            return;
        }
        info!("bar_expanded = {}", expanded);
        if redraw && let Err(e) = waybar.update_waybar().await {
            warn!("Failed to redraw the workspaces bar: {}", e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holding_the_modifier_alone_expands() {
        let mut hold = Hold::default();
        let Step::Wait(generation) = hold.modifier(true) else {
            panic!("a press starts the wait");
        };
        assert!(hold.elapsed(generation));
        assert_eq!(hold.modifier(false), Step::Fold);
    }

    #[test]
    fn a_binding_before_the_delay_starts_the_wait_over() {
        let mut hold = Hold::default();
        let Step::Wait(first) = hold.modifier(true) else {
            panic!("a press starts the wait");
        };
        let Step::Wait(second) = hold.binding() else {
            panic!("a binding starts the wait over");
        };
        assert!(!hold.elapsed(first), "the first wait was overtaken");
        assert!(hold.elapsed(second));
    }

    #[test]
    fn a_binding_once_expanded_keeps_the_bar_open() {
        let mut hold = Hold::default();
        let Step::Wait(generation) = hold.modifier(true) else {
            panic!("a press starts the wait");
        };
        assert!(hold.elapsed(generation));
        assert_eq!(hold.binding(), Step::Stay);
        assert!(hold.expanded);
    }

    #[test]
    fn a_release_ends_the_wait() {
        let mut hold = Hold::default();
        let Step::Wait(generation) = hold.modifier(true) else {
            panic!("a press starts the wait");
        };
        assert_eq!(hold.modifier(false), Step::Stay);
        assert!(!hold.elapsed(generation));
        assert_eq!(hold.binding(), Step::Stay, "no wait without the modifier");
    }
}

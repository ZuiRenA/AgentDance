use std::{
    process::{Child, Command, Stdio},
    sync::Mutex,
};

pub struct SleepInhibitor {
    state: Mutex<InhibitorState>,
}

struct InhibitorState {
    enabled: bool,
    active_runs: usize,
    child: Option<Child>,
}

pub struct SleepGuard<'a> {
    inhibitor: &'a SleepInhibitor,
}

impl SleepInhibitor {
    pub fn new(enabled: bool) -> Self {
        Self {
            state: Mutex::new(InhibitorState {
                enabled,
                active_runs: 0,
                child: None,
            }),
        }
    }

    pub fn acquire(&self) -> SleepGuard<'_> {
        let mut state = self.state.lock().expect("sleep inhibitor lock poisoned");
        state.active_runs += 1;
        state.reconcile();
        SleepGuard { inhibitor: self }
    }

    pub fn set_enabled(&self, enabled: bool) {
        let mut state = self.state.lock().expect("sleep inhibitor lock poisoned");
        state.enabled = enabled;
        state.reconcile();
    }

    pub fn is_inhibiting(&self) -> bool {
        let mut state = self.state.lock().expect("sleep inhibitor lock poisoned");
        state.refresh_child();
        state.child.is_some()
    }
}

impl Drop for SleepGuard<'_> {
    fn drop(&mut self) {
        let mut state = self
            .inhibitor
            .state
            .lock()
            .expect("sleep inhibitor lock poisoned");
        state.active_runs = state.active_runs.saturating_sub(1);
        state.reconcile();
    }
}

impl Drop for SleepInhibitor {
    fn drop(&mut self) {
        if let Ok(mut state) = self.state.lock() {
            state.stop();
        }
    }
}

impl InhibitorState {
    fn refresh_child(&mut self) {
        if let Some(child) = self.child.as_mut() {
            if matches!(child.try_wait(), Ok(Some(_)) | Err(_)) {
                self.child = None;
            }
        }
    }

    fn reconcile(&mut self) {
        self.refresh_child();
        if self.enabled && self.active_runs > 0 {
            if self.child.is_none() {
                self.child = spawn_caffeinate();
            }
        } else {
            self.stop();
        }
    }

    fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(target_os = "macos")]
fn spawn_caffeinate() -> Option<Child> {
    let pid = std::process::id().to_string();
    Command::new("/usr/bin/caffeinate")
        .args(["-i", "-s", "-w", &pid])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()
}

#[cfg(not(target_os = "macos"))]
fn spawn_caffeinate() -> Option<Child> {
    None
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn ref_counted_sleep_inhibitor_toggles_cleanly() {
        let inhibitor = SleepInhibitor::new(true);
        assert!(!inhibitor.is_inhibiting());

        let guard1 = inhibitor.acquire();
        assert!(inhibitor.is_inhibiting());

        let guard2 = inhibitor.acquire();
        assert!(inhibitor.is_inhibiting());

        drop(guard1);
        assert!(inhibitor.is_inhibiting());

        inhibitor.set_enabled(false);
        assert!(!inhibitor.is_inhibiting());

        inhibitor.set_enabled(true);
        assert!(inhibitor.is_inhibiting());

        drop(guard2);
        assert!(!inhibitor.is_inhibiting());
    }
}

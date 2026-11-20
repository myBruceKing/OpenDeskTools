#[derive(Default)]
pub(super) struct InputObservation {
    baseline: u64,
    started_ms: u64,
    active: bool,
    pub(super) state: &'static str,
}

impl InputObservation {
    pub(super) fn idle() -> Self {
        Self {
            state: "idle",
            ..Self::default()
        }
    }

    pub(super) fn begin(&mut self, baseline: u64, now_ms: u64) {
        self.baseline = baseline;
        self.started_ms = now_ms;
        self.active = true;
        self.state = "waiting";
    }

    pub(super) fn observe(&mut self, markers: u64, now_ms: u64, ended: bool) -> bool {
        let previous = self.state;
        if self.active {
            if markers > self.baseline {
                self.state = "observed";
            } else if ended || now_ms.saturating_sub(self.started_ms) >= 700 {
                self.state = "unconfirmed";
            }
            if ended {
                self.active = false;
            }
        }
        self.state != previous
    }

    pub(super) fn reset(&mut self) {
        *self = Self::idle();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers_are_session_relative_and_missing_evidence_remains_unconfirmed() {
        let mut observation = InputObservation::idle();
        observation.begin(10, 100);
        assert!(!observation.observe(10, 799, false));
        assert!(observation.observe(10, 800, false));
        assert_eq!(observation.state, "unconfirmed");
        assert!(observation.observe(11, 900, false));
        assert_eq!(observation.state, "observed");
        observation.begin(11, 1000);
        assert!(observation.observe(11, 1100, true));
        assert_eq!(observation.state, "unconfirmed");
        assert!(!observation.observe(12, 1200, false));
        observation.reset();
        assert_eq!(observation.state, "idle");
    }

    #[test]
    fn short_session_can_observe_a_response_and_new_session_replaces_its_baseline() {
        let mut observation = InputObservation::idle();
        observation.begin(3, 0);
        assert!(observation.observe(4, 100, true));
        assert_eq!(observation.state, "observed");
        observation.begin(4, 150);
        assert!(!observation.observe(4, 200, false));
        assert_eq!(observation.state, "waiting");
        observation.reset();
        assert!(!observation.observe(5, 900, false));
        assert_eq!(observation.state, "idle");
    }
}

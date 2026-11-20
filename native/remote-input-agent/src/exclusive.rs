use std::sync::Arc;

use crate::protocol::{clear_known_slots, decode_report, Report};
use crate::runtime::CaptureState;

pub(crate) trait ReportMemory {
    fn read(&self) -> Option<[u8; 9]>;
    fn write_slots(&self, slots: &[u8; 6]) -> bool;
}

pub(crate) struct ExclusiveReport {
    original: [u8; 9],
    patched: [u8; 9],
    report: Report,
    state: Arc<CaptureState>,
}

impl ExclusiveReport {
    pub fn begin(
        memory: &impl ReportMemory,
        state: Arc<CaptureState>,
        input: &[u8; 8],
        clock: &impl Fn() -> u64,
    ) -> Option<Self> {
        if !state.active(clock()) {
            return None;
        }
        let original = memory.read()?;
        let report = decode_report(input, &original)?;
        let patched = clear_known_slots(&original, &state.passthrough);
        if patched != original
            && (!memory.write_slots(slots(&patched)) || memory.read() != Some(patched))
        {
            state.deactivate();
            rollback_before_call(memory, &original, &patched);
            return None;
        }
        if !state.active(clock()) {
            rollback_before_call(memory, &original, &patched);
            return None;
        }
        Some(Self {
            original,
            patched,
            report,
            state,
        })
    }

    pub fn finish(self, memory: &impl ReportMemory, status: i32, now: u64) -> bool {
        // This is the measured synchronous UMDF copy source, not a general async IO buffer.
        // Pending/unknown status transfers buffer ownership: do not even read it afterwards.
        if status != 0 {
            self.state.deactivate();
            return false;
        }
        if memory.read() != Some(self.patched) {
            self.state.deactivate();
            return false;
        }
        if self.original != self.patched
            && (!memory.write_slots(slots(&self.original)) || memory.read() != Some(self.original))
        {
            self.state.deactivate();
            return false;
        }
        // Commit only after the synchronous copy and source restoration succeeded.
        // Queue failure can drop this already-blocked frame; it never replays native input.
        self.state.commit_report(self.report, now)
    }
}

fn slots(report: &[u8; 9]) -> &[u8; 6] {
    report[3..].try_into().expect("fixed report slots")
}

fn rollback_before_call(memory: &impl ReportMemory, original: &[u8; 9], patched: &[u8; 9]) {
    let Some(current) = memory.read() else {
        return;
    };
    if current == *original {
        return;
    }
    // Also repair a partial write before the original API has run, but do not
    // overwrite unrelated data that another owner may have put in the buffer.
    if current[..3] == original[..3]
        && current[3..]
            .iter()
            .enumerate()
            .all(|(index, byte)| *byte == original[index + 3] || *byte == patched[index + 3])
    {
        let _ = memory.write_slots(slots(original));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::sync::mpsc;

    struct Memory {
        report: Cell<[u8; 9]>,
        writes: Cell<usize>,
        failed_read: Cell<bool>,
        failure: u8,
        state: Arc<CaptureState>,
    }
    impl ReportMemory for Memory {
        fn read(&self) -> Option<[u8; 9]> {
            if self.failure == 5 && self.writes.get() == 1 && !self.failed_read.replace(true) {
                return None;
            }
            Some(self.report.get())
        }
        fn write_slots(&self, slots: &[u8; 6]) -> bool {
            self.writes.set(self.writes.get() + 1);
            if self.failure == 1 && self.writes.get() == 1 {
                return false;
            }
            if self.failure == 2 && self.writes.get() == 2 {
                return false;
            }
            if self.failure == 6 && self.writes.get() == 1 {
                return true;
            }
            let mut report = self.report.get();
            if self.failure == 3 && self.writes.get() == 1 {
                report[3] = slots[0];
                self.report.set(report);
                return false;
            }
            report[3..].copy_from_slice(slots);
            self.report.set(report);
            if self.failure == 4 && self.writes.get() == 1 {
                self.state.deactivate();
            }
            true
        }
    }

    #[test]
    fn selective_capture_leaves_native_slots_unchanged_and_only_clears_mapped_slots() {
        let (sender, receiver) = mpsc::sync_channel(64);
        let state = Arc::new(CaptureState::new(sender, vec![0x4a, 0x66]));
        state.renew(10);
        let original = [1, 0, 0, 0x4a, 0, 0x3e, 0, 0x80, 0];
        let memory = Memory {
            report: Cell::new(original),
            writes: Cell::new(0),
            failed_read: Cell::new(false),
            failure: 0,
            state: Arc::clone(&state),
        };
        let input = [0, 0, 0, 0, 2, 1, 0, 0];
        let transaction =
            ExclusiveReport::begin(&memory, Arc::clone(&state), &input, &|| 11).unwrap();
        assert_eq!(memory.report.get(), [1, 0, 0, 0x4a, 0, 0, 0, 0, 0]);
        assert!(transaction.finish(&memory, 0, 12));
        assert_eq!(memory.report.get(), original);
        assert_eq!(receiver.try_recv().unwrap().usages(), &[0x3e, 0x4a, 0x80]);
        for usage in [0x4a, 0x66] {
            let native_only = [1, 0, 0, usage, 0, 0xab, 0xcd, 0, 0];
            memory.report.set(native_only);
            let writes = memory.writes.get();
            let transaction =
                ExclusiveReport::begin(&memory, Arc::clone(&state), &input, &|| 13).unwrap();
            assert_eq!(memory.report.get(), native_only);
            assert!(transaction.finish(&memory, 0, 14));
            assert_eq!(memory.writes.get(), writes);
            assert_eq!(receiver.try_recv().unwrap().usages(), &[usage as u16]);
        }
        state.deactivate();
        assert!(ExclusiveReport::begin(&memory, state, &input, &|| 15).is_none());
    }

    #[test]
    fn exclusive_clear_restore_repeat_release_and_unknown_slots_use_production_transaction() {
        let (sender, receiver) = mpsc::sync_channel(64);
        let state = Arc::new(CaptureState::new(sender, Vec::new()));
        state.renew(10);
        let original = [1, 0, 0, 0x3e, 0, 0x66, 0, 0xab, 0xcd];
        let memory = Memory {
            report: Cell::new(original),
            writes: Cell::new(0),
            failed_read: Cell::new(false),
            failure: 0,
            state: Arc::clone(&state),
        };
        let input = [0, 0, 0, 0, 2, 1, 0, 0];
        for _ in 0..2 {
            let transaction =
                ExclusiveReport::begin(&memory, Arc::clone(&state), &input, &|| 11).unwrap();
            assert_eq!(memory.report.get(), [1, 0, 0, 0, 0, 0, 0, 0xab, 0xcd]);
            assert!(transaction.finish(&memory, 0, 12));
            assert_eq!(memory.report.get(), original);
        }
        assert_eq!(receiver.try_recv().unwrap().usages(), &[0x3e, 0x66]);
        assert!(receiver.try_recv().is_err());
        memory.report.set([1, 0, 0, 0, 0, 0, 0, 0xab, 0xcd]);
        ExclusiveReport::begin(&memory, Arc::clone(&state), &input, &|| 13)
            .unwrap()
            .finish(&memory, 0, 14);
        assert!(receiver.try_recv().unwrap().usages().is_empty());
        memory.report.set(original);
        ExclusiveReport::begin(&memory, Arc::clone(&state), &input, &|| 15)
            .unwrap()
            .finish(&memory, 0, 16);
        assert_eq!(receiver.try_recv().unwrap().usages(), &[0x3e, 0x66]);
    }

    #[test]
    fn write_failure_partial_write_and_lost_lease_rollback_without_committing_binding() {
        for failure in [1, 3, 4, 5, 6] {
            let (sender, receiver) = mpsc::sync_channel(64);
            let state = Arc::new(CaptureState::new(sender, Vec::new()));
            state.renew(10);
            let original = [1, 0, 0, 0xf1, 0, 0x80, 0, 0x81, 0];
            let memory = Memory {
                report: Cell::new(original),
                writes: Cell::new(0),
                failed_read: Cell::new(false),
                failure,
                state: Arc::clone(&state),
            };
            assert!(ExclusiveReport::begin(
                &memory,
                Arc::clone(&state),
                &[0, 0, 0, 0, 2, 1, 0, 0],
                &|| 11
            )
            .is_none());
            assert_eq!(memory.report.get(), original);
            assert!(receiver.try_recv().is_err());
            assert!(!state.active(11));
        }
    }

    #[test]
    fn pending_changed_buffer_restore_failure_queue_full_and_stop_never_commit_false_success() {
        for mode in 0..9 {
            let (sender, receiver) = mpsc::sync_channel(if mode == 3 { 0 } else { 64 });
            let state = Arc::new(CaptureState::new(sender, Vec::new()));
            state.renew(10);
            let original = [1, 0, 0, 0x80, 0, 0, 0, 0, 0];
            let memory = Memory {
                report: Cell::new(original),
                writes: Cell::new(0),
                failed_read: Cell::new(false),
                failure: if mode == 2 { 2 } else { 0 },
                state: Arc::clone(&state),
            };
            let input = [0, 0, 0, 0, 2, 1, 0, 0];
            if mode == 5 {
                assert!(
                    ExclusiveReport::begin(&memory, Arc::clone(&state), &input, &|| 2010).is_none()
                );
                assert_eq!(memory.writes.get(), 0);
                continue;
            }
            let transaction =
                ExclusiveReport::begin(&memory, Arc::clone(&state), &input, &|| 11).unwrap();
            if mode == 1 {
                memory.report.set([1, 0, 0, 0x81, 0, 0, 0, 0, 0]);
            }
            if mode == 6 {
                memory.report.set([1, 1, 0, 0, 0, 0, 0, 0, 0]);
            }
            if mode == 8 {
                memory.report.set([1, 0, 0, 0, 0, 0, 0, 0xab, 0xcd]);
            }
            if mode == 4 {
                state.deactivate();
            }
            assert!(!transaction.finish(
                &memory,
                if mode == 0 {
                    0x103
                } else if mode == 7 {
                    -1
                } else {
                    0
                },
                12
            ));
            assert!(receiver.try_recv().is_err());
            assert!(!state.active(12));
            if mode == 1 {
                assert_eq!(memory.report.get(), [1, 0, 0, 0x81, 0, 0, 0, 0, 0]);
            } else if mode == 6 {
                assert_eq!(memory.report.get(), [1, 1, 0, 0, 0, 0, 0, 0, 0]);
            } else if mode == 8 {
                assert_eq!(memory.report.get(), [1, 0, 0, 0, 0, 0, 0, 0xab, 0xcd]);
            } else if mode == 0 || mode == 7 {
                assert_eq!(memory.report.get(), clear_known_slots(&original, &[]));
            } else if mode != 2 {
                assert_eq!(memory.report.get(), original);
            }
        }
    }

    #[test]
    fn pending_and_unknown_status_never_access_returned_buffer() {
        struct Inaccessible;
        impl ReportMemory for Inaccessible {
            fn read(&self) -> Option<[u8; 9]> {
                panic!("non-synchronous buffer must not be read");
            }
            fn write_slots(&self, _: &[u8; 6]) -> bool {
                panic!("non-synchronous buffer must not be written");
            }
        }
        for status in [0x103, -1, 1] {
            let (sender, receiver) = mpsc::sync_channel(64);
            let state = Arc::new(CaptureState::new(sender, Vec::new()));
            state.renew(10);
            let memory = Memory {
                report: Cell::new([1, 0, 0, 0x3e, 0, 0, 0, 0, 0]),
                writes: Cell::new(0),
                failed_read: Cell::new(false),
                failure: 0,
                state: Arc::clone(&state),
            };
            let transaction = ExclusiveReport::begin(
                &memory,
                Arc::clone(&state),
                &[0, 0, 0, 0, 2, 1, 0, 0],
                &|| 11,
            )
            .unwrap();
            assert!(!transaction.finish(&Inaccessible, status, 12));
            assert!(!state.active(12));
            assert!(receiver.try_recv().is_err());
            assert_eq!(memory.writes.get(), 1);
        }
    }

    #[test]
    fn absent_lease_expired_stop_and_unmatched_report_are_pass_through() {
        for mode in 0..4 {
            let (sender, receiver) = mpsc::sync_channel(64);
            let state = Arc::new(CaptureState::new(sender, Vec::new()));
            if mode != 0 {
                state.renew(10);
            }
            if mode == 2 {
                state.deactivate();
            }
            let original = [1, 0, 0, 0x3e, 0, 0x66, 0, 0, 0];
            let memory = Memory {
                report: Cell::new(original),
                writes: Cell::new(0),
                failed_read: Cell::new(false),
                failure: 0,
                state: Arc::clone(&state),
            };
            let input = if mode == 3 {
                [0; 8]
            } else {
                [0, 0, 0, 0, 2, 1, 0, 0]
            };
            assert!(ExclusiveReport::begin(
                &memory,
                Arc::clone(&state),
                &input,
                &|| if mode == 1 { 2010 } else { 11 }
            )
            .is_none());
            assert_eq!(memory.writes.get(), 0);
            assert_eq!(memory.report.get(), original);
            assert!(receiver.try_recv().is_err());
        }
    }
}

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use super::KeyTransition;

const NONE: u8 = 0;
const SWALLOWED: u8 = 1;
const LEAKED: u8 = 2;
const ATVV_ATTRIBUTION_WINDOW_MS: u64 = 200;

#[derive(Debug, Default)]
pub(crate) struct RemoteVoiceF5Gate {
    #[cfg(debug_assertions)]
    counters: DebugCounters,
    enabled: AtomicBool,
    native_exclusive: AtomicBool,
    native_voice_filtered: AtomicBool,
    native_f5_leaked: AtomicBool,
    remote_pressed: AtomicBool,
    atvv_deadline_ms: AtomicU64,
    ime_markers: AtomicU64,
    clock: OnceLock<Instant>,
    pairing: AtomicU8,
    pub(super) refresh_requested: AtomicU64,
    pub(super) refresh_applied: AtomicU64,
}

#[cfg(debug_assertions)]
#[derive(Debug, Default)]
struct DebugCounters {
    down_swallowed: AtomicU64,
    down_passed: AtomicU64,
    up_swallowed: AtomicU64,
    up_passed: AtomicU64,
    raw_observed: AtomicU64,
    atvv_arms: AtomicU64,
    atvv_consumed: AtomicU64,
}

#[cfg(debug_assertions)]
#[derive(Debug)]
pub(crate) struct F5DebugSnapshot {
    pub down_swallowed: u64,
    pub down_passed: u64,
    pub up_swallowed: u64,
    pub up_passed: u64,
    pub raw_observed: u64,
    pub atvv_arms: u64,
    pub atvv_consumed: u64,
    pub ime_markers: u64,
}

impl RemoteVoiceF5Gate {
    pub(crate) fn begin_connection(&self) {
        self.set_enabled(false);
        self.native_exclusive.store(false, Ordering::Release);
        self.native_voice_filtered.store(false, Ordering::Release);
        self.native_f5_leaked.store(false, Ordering::Release);
        self.pairing.store(NONE, Ordering::Release);
    }

    pub(crate) fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Release);
        if !enabled {
            self.remote_pressed.store(false, Ordering::Release);
            self.atvv_deadline_ms.store(0, Ordering::Release);
            self.native_voice_filtered.store(false, Ordering::Release);
        }
    }

    pub(crate) fn set_native_exclusive(&self, active: bool) {
        self.native_exclusive.store(active, Ordering::Release);
        self.native_voice_filtered.store(false, Ordering::Release);
        self.native_f5_leaked.store(false, Ordering::Release);
        self.atvv_deadline_ms.store(0, Ordering::Release);
    }

    pub(crate) fn observe_native_f5(&self, pressed: bool) {
        self.native_voice_filtered.store(pressed, Ordering::Release);
    }

    pub(crate) fn observe_atvv_control(&self, opcode: u8) -> bool {
        if opcode == 0 {
            self.atvv_deadline_ms.store(0, Ordering::Release);
        } else if matches!(opcode, 0x04 | 0x08)
            && self.enabled.load(Ordering::Acquire)
            && !self.native_exclusive.load(Ordering::Acquire)
            && self.pairing.load(Ordering::Acquire) == NONE
        {
            // Only the subscribed, selected BLE device can issue this token.
            // It covers one nearby first F5 edge, never an entire voice session.
            let now = self.now_ms();
            let previous = self
                .atvv_deadline_ms
                .swap(now + ATVV_ATTRIBUTION_WINDOW_MS, Ordering::AcqRel);
            let new_hold = previous == 0 || now > previous;
            #[cfg(debug_assertions)]
            if new_hold {
                self.counters.atvv_arms.fetch_add(1, Ordering::Relaxed);
            }
            return new_hold;
        }
        false
    }

    fn now_ms(&self) -> u64 {
        self.clock.get_or_init(Instant::now).elapsed().as_millis() as u64
    }

    pub(crate) fn ensure_f5_filtered(&self) -> Result<(), String> {
        self.ensure_f5_filtered_with(
            || {
                #[cfg(windows)]
                let os_pressed = unsafe {
                    windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(0x74)
                } < 0;
                #[cfg(not(windows))]
                let os_pressed = false;
                os_pressed
            },
            std::thread::sleep,
        )
    }

    fn ensure_f5_filtered_with(
        &self,
        os_pressed: impl FnOnce() -> bool,
        mut wait: impl FnMut(Duration),
    ) -> Result<(), String> {
        if self.native_exclusive.load(Ordering::Acquire) {
            // ATVV and the authenticated report stream are independent callbacks.
            // Wait on the voice worker for this hold's blocked report, never on the LL hook.
            let deadline = Instant::now() + Duration::from_millis(200);
            for _ in 0..100 {
                if !self.enabled.load(Ordering::Acquire)
                    || !self.native_exclusive.load(Ordering::Acquire)
                    || self.native_voice_filtered.load(Ordering::Acquire)
                    || self.native_f5_leaked.load(Ordering::Acquire)
                    || Instant::now() >= deadline
                {
                    break;
                }
                wait(Duration::from_millis(2));
            }
            if !self.enabled.load(Ordering::Acquire)
                || !self.native_exclusive.load(Ordering::Acquire)
            {
                return Err("原生语音接管已停止，已取消输入法触发。".to_owned());
            }
        }
        self.ensure_f5_state_filtered(os_pressed())
    }

    fn ensure_f5_state_filtered(&self, os_pressed: bool) -> Result<(), String> {
        if self.native_exclusive.load(Ordering::Acquire) {
            return if self.native_f5_leaked.load(Ordering::Acquire) {
                Err("检测到遥控器仍输出原始 F5，已取消输入法触发；请松开语音键后重试。".to_owned())
            } else if self.native_voice_filtered.load(Ordering::Acquire) {
                Ok(())
            } else {
                Err(
                    "尚未确认本次原生语音按键已屏蔽，已取消输入法触发；请松开语音键后重试。"
                        .to_owned(),
                )
            };
        }
        let pairing = self.pairing.load(Ordering::Acquire);
        // Global key state does not identify the source or whether its event was forwarded.
        // A selected-device hold already swallowed by this hook is authoritative.
        if pairing == LEAKED || (pairing != SWALLOWED && os_pressed) {
            Err("语音键未成功过滤，已取消输入法触发；请松开遥控器语音键后重新连接再试。".to_owned())
        } else {
            Ok(())
        }
    }

    fn consume_atvv_token(&self) -> bool {
        let deadline = self.atvv_deadline_ms.load(Ordering::Acquire);
        if deadline == 0 || self.now_ms() > deadline {
            return false;
        }
        let consumed = self
            .atvv_deadline_ms
            .compare_exchange(deadline, 0, Ordering::AcqRel, Ordering::Acquire)
            .is_ok();
        #[cfg(debug_assertions)]
        if consumed {
            self.counters.atvv_consumed.fetch_add(1, Ordering::Relaxed);
        }
        consumed
    }

    pub(crate) fn observe_remote_f5(&self, pressed: bool) {
        self.remote_pressed.store(pressed, Ordering::Release);
        if self.native_exclusive.load(Ordering::Acquire) {
            self.native_f5_leaked.store(pressed, Ordering::Release);
        }
        #[cfg(debug_assertions)]
        self.counters.raw_observed.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn observe_ime_marker(&self) {
        if self.enabled.load(Ordering::Acquire) {
            self.ime_markers.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub(crate) fn ime_marker_count(&self) -> u64 {
        self.ime_markers.load(Ordering::Relaxed)
    }

    #[cfg(debug_assertions)]
    pub(crate) fn debug_snapshot(&self) -> F5DebugSnapshot {
        F5DebugSnapshot {
            down_swallowed: self.counters.down_swallowed.load(Ordering::Relaxed),
            down_passed: self.counters.down_passed.load(Ordering::Relaxed),
            up_swallowed: self.counters.up_swallowed.load(Ordering::Relaxed),
            up_passed: self.counters.up_passed.load(Ordering::Relaxed),
            raw_observed: self.counters.raw_observed.load(Ordering::Relaxed),
            atvv_arms: self.counters.atvv_arms.load(Ordering::Relaxed),
            atvv_consumed: self.counters.atvv_consumed.load(Ordering::Relaxed),
            ime_markers: self.ime_marker_count(),
        }
    }

    pub(super) fn handle(
        &self,
        key: u32,
        transition: KeyTransition,
        injected: bool,
        wait: impl FnMut(Duration),
    ) -> bool {
        if key != 0x74 || injected {
            return false;
        }
        let swallowed = self.decide(transition, wait);
        #[cfg(debug_assertions)]
        {
            let counter = match (transition, swallowed) {
                (KeyTransition::Down, true) => &self.counters.down_swallowed,
                (KeyTransition::Down, false) => &self.counters.down_passed,
                (KeyTransition::Up, true) => &self.counters.up_swallowed,
                (KeyTransition::Up, false) => &self.counters.up_passed,
            };
            counter.fetch_add(1, Ordering::Relaxed);
        }
        swallowed
    }

    fn decide(&self, transition: KeyTransition, mut wait: impl FnMut(Duration)) -> bool {
        if transition == KeyTransition::Up {
            self.remote_pressed.store(false, Ordering::Release);
            self.atvv_deadline_ms.store(0, Ordering::Release);
            return self.pairing.swap(NONE, Ordering::AcqRel) == SWALLOWED;
        }
        if !self.enabled.load(Ordering::Acquire) {
            self.pairing.store(LEAKED, Ordering::Release);
            return false;
        }
        match self.pairing.load(Ordering::Acquire) {
            SWALLOWED => return true,
            LEAKED => return false,
            _ => {}
        }
        // The device report is already filtered below Windows in exclusive
        // mode. Any F5 reaching this global hook must remain with its source.
        if self.native_exclusive.load(Ordering::Acquire) {
            self.pairing.store(LEAKED, Ordering::Release);
            return false;
        }
        // ATVV can attribute the first edge before Windows forwards RawKeyboard.
        // Raw Input remains a fallback; no broker state lock is held while waiting.
        let deadline = Instant::now() + Duration::from_millis(60);
        for _ in 0..30 {
            if !self.enabled.load(Ordering::Acquire) {
                break;
            }
            if self.remote_pressed.load(Ordering::Acquire) || self.consume_atvv_token() {
                self.atvv_deadline_ms.store(0, Ordering::Release);
                self.pairing.store(SWALLOWED, Ordering::Release);
                return true;
            }
            if Instant::now() >= deadline {
                break;
            }
            wait(Duration::from_millis(2));
        }
        self.pairing.store(LEAKED, Ordering::Release);
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_connection_clears_a_swallowed_hold_without_its_release() {
        let gate = RemoteVoiceF5Gate::default();
        gate.set_enabled(true);
        gate.observe_atvv_control(0x08);
        assert!(gate.handle(0x74, KeyTransition::Down, false, |_| {}));
        gate.begin_connection();
        gate.set_enabled(true);
        assert!(!gate.handle(0x74, KeyTransition::Down, false, |_| {}));
        assert!(!gate.handle(0x74, KeyTransition::Up, false, |_| {}));
    }

    #[test]
    fn new_connection_does_not_inherit_a_leaked_hold() {
        let gate = RemoteVoiceF5Gate::default();
        gate.set_enabled(true);
        assert!(!gate.handle(0x74, KeyTransition::Down, false, |_| {}));
        gate.begin_connection();
        gate.set_enabled(true);
        assert!(gate.observe_atvv_control(0x08));
        assert!(gate.handle(0x74, KeyTransition::Down, false, |_| {}));
        assert!(gate.handle(0x74, KeyTransition::Up, false, |_| {}));
    }

    #[test]
    fn open_and_start_request_only_one_refresh_for_the_same_hold() {
        let gate = RemoteVoiceF5Gate::default();
        gate.set_enabled(true);
        assert!(gate.observe_atvv_control(0x08));
        assert!(!gate.observe_atvv_control(0x04));
        assert!(gate.handle(0x74, KeyTransition::Down, false, |_| {}));
        assert!(!gate.observe_atvv_control(0x04));
        assert!(gate.handle(0x74, KeyTransition::Up, false, |_| {}));
        assert!(gate.observe_atvv_control(0x08));
    }

    #[test]
    fn ime_markers_are_available_for_session_baselines_and_ignore_disabled_voice() {
        let gate = RemoteVoiceF5Gate::default();
        gate.observe_ime_marker();
        assert_eq!(gate.ime_marker_count(), 0);
        gate.set_enabled(true);
        gate.observe_ime_marker();
        let baseline = gate.ime_marker_count();
        gate.begin_connection();
        gate.observe_ime_marker();
        assert_eq!(gate.ime_marker_count(), baseline);
        gate.set_enabled(true);
        gate.observe_ime_marker();
        assert_eq!(gate.ime_marker_count() - baseline, 1);
    }

    #[test]
    fn selected_remote_down_repeat_and_up_are_paired() {
        let gate = RemoteVoiceF5Gate::default();
        gate.set_enabled(true);
        gate.observe_remote_f5(true);
        assert!(gate.handle(0x74, KeyTransition::Down, false, |_| panic!(
            "already attributed"
        )));
        assert!(gate.handle(0x74, KeyTransition::Down, false, |_| panic!("repeat")));
        gate.observe_remote_f5(false);
        assert!(gate.handle(0x74, KeyTransition::Up, false, |_| panic!("up")));
    }

    #[test]
    fn physical_f5_has_bounded_wait_and_its_entire_hold_passes_through() {
        let gate = RemoteVoiceF5Gate::default();
        gate.set_enabled(true);
        let mut waited = Duration::ZERO;
        assert!(
            !gate.handle(0x74, KeyTransition::Down, false, |duration| waited +=
                duration)
        );
        assert_eq!(waited, Duration::from_millis(60));
        gate.observe_remote_f5(true);
        assert!(!gate.handle(0x74, KeyTransition::Down, false, |_| panic!(
            "leaked repeat"
        )));
        assert!(!gate.handle(0x74, KeyTransition::Up, false, |_| panic!("leaked up")));
    }

    #[test]
    fn raw_input_can_attribute_a_remote_during_the_bounded_wait() {
        let gate = RemoteVoiceF5Gate::default();
        gate.set_enabled(true);
        let mut count = 0;
        assert!(gate.handle(0x74, KeyTransition::Down, false, |_| {
            count += 1;
            gate.observe_remote_f5(true);
        }));
        assert_eq!(count, 1);
    }

    #[test]
    fn disabling_stops_new_captures_and_preserves_already_swallowed_up_pairing() {
        let gate = RemoteVoiceF5Gate::default();
        gate.set_enabled(true);
        gate.observe_remote_f5(true);
        assert!(gate.handle(0x74, KeyTransition::Down, false, |_| {}));
        gate.set_enabled(false);
        assert!(gate.handle(0x74, KeyTransition::Up, false, |_| {}));
        assert!(!gate.handle(0x74, KeyTransition::Down, false, |_| panic!("disabled")));
    }

    #[test]
    fn injected_events_and_all_other_keys_remain_untouched() {
        let gate = RemoteVoiceF5Gate::default();
        gate.set_enabled(true);
        gate.observe_remote_f5(true);
        assert!(!gate.handle(0x74, KeyTransition::Down, true, |_| panic!("injected")));
        assert!(!gate.handle(0x75, KeyTransition::Down, false, |_| panic!("other key")));
        assert!(!gate.handle(0x74, KeyTransition::Up, false, |_| {}));
    }

    #[test]
    fn completed_remote_hold_does_not_capture_the_next_physical_f5_without_a_new_raw_down() {
        let gate = RemoteVoiceF5Gate::default();
        gate.set_enabled(true);
        gate.observe_remote_f5(true);
        assert!(gate.handle(0x74, KeyTransition::Down, false, |_| {}));
        // A swallowed up may never be forwarded to the Raw Input listener.
        assert!(gate.handle(0x74, KeyTransition::Up, false, |_| {}));
        let mut waited = Duration::ZERO;
        assert!(
            !gate.handle(0x74, KeyTransition::Down, false, |duration| waited +=
                duration)
        );
        assert_eq!(waited, Duration::from_millis(60));
        assert!(!gate.handle(0x74, KeyTransition::Up, false, |_| {}));
    }

    #[test]
    fn selected_atvv_start_attributes_one_hold_before_raw_keyboard_can_arrive() {
        let gate = RemoteVoiceF5Gate::default();
        gate.set_enabled(true);
        gate.observe_atvv_control(0x04);
        assert!(gate.handle(0x74, KeyTransition::Down, false, |_| panic!(
            "ATVV is already available"
        )));
        assert!(gate.handle(0x74, KeyTransition::Down, false, |_| {}));
        assert!(gate.handle(0x74, KeyTransition::Up, false, |_| {}));
        assert!(!gate.handle(0x74, KeyTransition::Down, false, |_| {}));
        assert!(!gate.handle(0x74, KeyTransition::Up, false, |_| {}));
    }

    #[test]
    fn atvv_open_request_can_arrive_during_first_edge_wait() {
        let gate = RemoteVoiceF5Gate::default();
        gate.set_enabled(true);
        assert!(gate.handle(0x74, KeyTransition::Down, false, |_| {
            gate.observe_atvv_control(0x08);
        }));
    }

    #[test]
    fn expired_atvv_token_does_not_capture_a_later_physical_f5() {
        let gate = RemoteVoiceF5Gate::default();
        gate.set_enabled(true);
        gate.clock
            .set(Instant::now() - Duration::from_secs(1))
            .unwrap();
        gate.atvv_deadline_ms.store(1, Ordering::Release);
        assert!(!gate.handle(0x74, KeyTransition::Down, false, |_| {}));
    }

    #[test]
    fn stopping_or_disabling_clears_unconsumed_atvv_attribution() {
        for stop_opcode in [true, false] {
            let gate = RemoteVoiceF5Gate::default();
            gate.set_enabled(true);
            gate.observe_atvv_control(0x04);
            if stop_opcode {
                gate.observe_atvv_control(0);
            } else {
                gate.set_enabled(false);
                gate.set_enabled(true);
            }
            assert!(!gate.handle(0x74, KeyTransition::Down, false, |_| {}));
        }
    }

    #[test]
    fn late_atvv_cannot_change_an_already_leaked_hold_or_rearm_it_on_up() {
        let gate = RemoteVoiceF5Gate::default();
        gate.set_enabled(true);
        assert!(!gate.handle(0x74, KeyTransition::Down, false, |_| {}));
        gate.observe_atvv_control(0x04);
        assert!(!gate.handle(0x74, KeyTransition::Down, false, |_| {}));
        assert!(!gate.handle(0x74, KeyTransition::Up, false, |_| {}));
        assert!(!gate.handle(0x74, KeyTransition::Down, false, |_| {}));
    }

    #[test]
    fn unrelated_atvv_packets_and_disabled_voice_do_not_arm_f5() {
        let gate = RemoteVoiceF5Gate::default();
        gate.observe_atvv_control(0x04);
        gate.set_enabled(true);
        gate.observe_atvv_control(0x0b);
        assert!(!gate.handle(0x74, KeyTransition::Down, false, |_| {}));
    }

    #[test]
    fn known_leaked_f5_returns_a_stage_error_before_ime_input() {
        let gate = RemoteVoiceF5Gate::default();
        gate.set_enabled(true);
        assert!(!gate.handle(0x74, KeyTransition::Down, false, |_| {}));
        assert!(gate
            .ensure_f5_state_filtered(false)
            .unwrap_err()
            .contains("已取消输入法触发"));
        assert!(gate.ensure_f5_state_filtered(true).is_err());
    }

    #[test]
    fn swallowed_remote_f5_allows_ime_input_even_when_global_key_state_is_pressed() {
        let gate = RemoteVoiceF5Gate::default();
        gate.set_enabled(true);
        gate.observe_atvv_control(0x04);
        assert!(gate.handle(0x74, KeyTransition::Down, false, |_| {}));
        assert!(gate.ensure_f5_state_filtered(true).is_ok());
        assert!(gate.ensure_f5_state_filtered(false).is_ok());
        assert!(gate.handle(0x74, KeyTransition::Down, false, |_| {}));
        assert!(gate.ensure_f5_state_filtered(true).is_ok());
        assert!(gate.handle(0x74, KeyTransition::Up, false, |_| {}));
        assert!(gate.ensure_f5_state_filtered(true).is_err());
    }

    #[test]
    fn unpaired_os_held_f5_still_blocks_ime_input() {
        let gate = RemoteVoiceF5Gate::default();
        gate.set_enabled(true);
        assert!(gate.ensure_f5_state_filtered(true).is_err());
        assert!(gate.ensure_f5_state_filtered(false).is_ok());
    }

    #[test]
    fn native_exclusive_does_not_attribute_physical_keyboard_f5_to_remote_voice() {
        let gate = RemoteVoiceF5Gate::default();
        gate.set_enabled(true);
        gate.set_native_exclusive(true);
        gate.observe_native_f5(true);
        assert!(!gate.observe_atvv_control(0x04));
        assert!(gate.ensure_f5_state_filtered(false).is_ok());
        assert!(!gate.handle(0x74, KeyTransition::Down, false, |_| panic!(
            "native mode must not wait"
        )));
        assert!(gate.ensure_f5_state_filtered(true).is_ok());
        assert!(!gate.handle(0x74, KeyTransition::Up, false, |_| {}));
        assert!(gate.ensure_f5_state_filtered(false).is_ok());
        gate.set_native_exclusive(false);
        gate.observe_remote_f5(true);
        assert!(gate.handle(0x74, KeyTransition::Down, false, |_| {}));
    }

    #[test]
    fn native_blocked_report_overrides_stale_global_f5_but_selected_raw_leak_still_rejects() {
        let gate = RemoteVoiceF5Gate::default();
        gate.set_enabled(true);
        assert!(!gate.handle(0x74, KeyTransition::Down, false, |_| {}));
        gate.set_native_exclusive(true);
        assert!(gate.ensure_f5_state_filtered(false).is_err());
        gate.observe_native_f5(true);
        assert!(gate.ensure_f5_state_filtered(true).is_ok());
        gate.observe_remote_f5(true);
        assert!(gate
            .ensure_f5_state_filtered(false)
            .unwrap_err()
            .contains("仍输出原始 F5"));
        gate.observe_native_f5(false);
        assert!(!gate.handle(0x74, KeyTransition::Up, false, |_| {}));
        assert!(gate.ensure_f5_state_filtered(false).is_err());
        gate.observe_native_f5(true);
        assert!(gate.ensure_f5_state_filtered(false).is_err());
        gate.observe_remote_f5(false);
        assert!(gate.ensure_f5_state_filtered(true).is_ok());
        gate.observe_native_f5(false);
        assert!(gate.ensure_f5_state_filtered(false).is_err());
    }

    #[test]
    fn native_voice_waits_for_its_confirmed_report_without_waiting_on_keyboard_hook() {
        let gate = RemoteVoiceF5Gate::default();
        gate.set_enabled(true);
        gate.set_native_exclusive(true);
        let mut waits = 0;
        gate.ensure_f5_filtered_with(
            || true,
            |_| {
                waits += 1;
                gate.observe_native_f5(true);
            },
        )
        .unwrap();
        assert_eq!(waits, 1);
        assert!(!gate.handle(0x74, KeyTransition::Down, false, |_| panic!(
            "physical keyboard must pass immediately"
        )));
        assert!(!gate.handle(0x74, KeyTransition::Up, false, |_| panic!(
            "physical keyboard must pass immediately"
        )));
        assert!(gate.ensure_f5_state_filtered(true).is_ok());
    }

    #[test]
    fn native_voice_missing_report_is_bounded_and_disable_or_channel_loss_cancels_wait() {
        for cancel in 0..3 {
            let gate = RemoteVoiceF5Gate::default();
            gate.set_enabled(true);
            gate.set_native_exclusive(true);
            let mut waited = Duration::ZERO;
            let result = gate.ensure_f5_filtered_with(
                || false,
                |delay| {
                    waited += delay;
                    if cancel == 1 {
                        gate.set_enabled(false);
                    }
                    if cancel == 2 {
                        gate.set_native_exclusive(false);
                    }
                },
            );
            assert!(result.is_err());
            assert!(waited <= Duration::from_millis(200));
            if cancel == 0 {
                assert!(waited > Duration::ZERO);
            } else {
                assert_eq!(waited, Duration::from_millis(2));
            }
        }
    }

    #[test]
    fn native_confirmation_does_not_survive_voice_disable_or_new_connection() {
        let gate = RemoteVoiceF5Gate::default();
        gate.set_enabled(true);
        gate.set_native_exclusive(true);
        gate.observe_native_f5(true);
        gate.set_enabled(false);
        gate.set_enabled(true);
        assert!(gate.ensure_f5_state_filtered(false).is_err());
        gate.observe_native_f5(true);
        gate.begin_connection();
        gate.set_enabled(true);
        gate.set_native_exclusive(true);
        assert!(gate.ensure_f5_state_filtered(false).is_err());
    }

    #[test]
    fn native_forwarded_hold_stays_forwarded_when_capture_falls_back_mid_hold() {
        let gate = RemoteVoiceF5Gate::default();
        gate.set_enabled(true);
        gate.set_native_exclusive(true);
        assert!(!gate.handle(0x74, KeyTransition::Down, false, |_| panic!(
            "native key must pass"
        )));
        gate.observe_remote_f5(true);
        gate.set_native_exclusive(false);
        assert!(!gate.handle(0x74, KeyTransition::Down, false, |_| panic!(
            "forwarded repeat must pass"
        )));
        gate.observe_remote_f5(false);
        assert!(!gate.handle(0x74, KeyTransition::Up, false, |_| panic!(
            "forwarded up must pass"
        )));
    }

    #[test]
    fn native_mode_change_preserves_a_legacy_swallowed_up() {
        let gate = RemoteVoiceF5Gate::default();
        gate.set_enabled(true);
        gate.observe_remote_f5(true);
        assert!(gate.handle(0x74, KeyTransition::Down, false, |_| {}));
        gate.set_native_exclusive(true);
        assert!(gate.handle(0x74, KeyTransition::Up, false, |_| {}));
        assert!(!gate.handle(0x74, KeyTransition::Down, false, |_| panic!("physical F5")));
    }
}

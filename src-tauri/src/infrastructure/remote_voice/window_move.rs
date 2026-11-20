use std::collections::BTreeSet;

use super::{ButtonMapping, RemoteAction, RemoteVoiceSettings};

pub(super) trait MoveKeys {
    fn hold(&mut self) -> Result<(), String>;
    fn release(&mut self) -> Result<(), String>;
    fn direction(&mut self, right: bool) -> Result<(), String>;
    fn is_held(&self) -> bool;
}

#[derive(Default)]
pub(super) struct WindowsMoveKeys {
    held: Vec<u16>,
}

#[cfg(windows)]
impl WindowsMoveKeys {
    fn hold_with(
        &mut self,
        ready: impl FnOnce() -> Result<(), String>,
        mut send: impl FnMut(&[(u16, bool)]) -> Result<(), String>,
    ) -> Result<(), String> {
        ready()?;
        // Shift before Win also avoids opening Start when released without an arrow.
        for key in [0xa0, 0x5b] {
            send(&[(key, true)])?;
            self.held.push(key);
        }
        Ok(())
    }

    fn release_with(
        &mut self,
        mut send: impl FnMut(&[(u16, bool)]) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut first_error = None;
        for index in (0..self.held.len()).rev() {
            match send(&[(self.held[index], false)]) {
                Ok(()) => {
                    self.held.remove(index);
                }
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
        }
        first_error.map_or(Ok(()), Err)
    }
}

#[cfg(windows)]
impl MoveKeys for WindowsMoveKeys {
    fn hold(&mut self) -> Result<(), String> {
        self.hold_with(
            || super::system_actions::ensure_modifiers_released("移屏选择"),
            super::system_actions::send_keys,
        )
    }
    fn release(&mut self) -> Result<(), String> {
        self.release_with(super::system_actions::send_keys)
    }
    fn direction(&mut self, right: bool) -> Result<(), String> {
        let key = if right { 0x27 } else { 0x25 };
        super::system_actions::send_keys(&[(key, true), (key, false)])
    }
    fn is_held(&self) -> bool {
        !self.held.is_empty()
    }
}

#[cfg(not(windows))]
impl MoveKeys for WindowsMoveKeys {
    fn hold(&mut self) -> Result<(), String> {
        Err("当前系统不支持移屏修饰键。".to_owned())
    }
    fn release(&mut self) -> Result<(), String> {
        self.held.clear();
        Ok(())
    }
    fn direction(&mut self, _: bool) -> Result<(), String> {
        Err("当前系统不支持移屏。".to_owned())
    }
    fn is_held(&self) -> bool {
        !self.held.is_empty()
    }
}

const SELECTION_TIMEOUT_MS: u64 = 10_000;

pub(super) struct WindowMoveSelection<P: MoveKeys = WindowsMoveKeys> {
    keys: P,
    consumed: BTreeSet<&'static str>,
    mappings: Vec<ButtonMapping>,
    enabled: bool,
    deadline_ms: Option<u64>,
    native_direction_held: bool,
    next_probe_ms: u64,
}

impl Default for WindowMoveSelection {
    fn default() -> Self {
        Self::new(WindowsMoveKeys::default())
    }
}

impl<P: MoveKeys> WindowMoveSelection<P> {
    fn new(keys: P) -> Self {
        Self {
            keys,
            consumed: BTreeSet::new(),
            mappings: Vec::new(),
            enabled: false,
            deadline_ms: None,
            native_direction_held: false,
            next_probe_ms: 0,
        }
    }

    pub(super) fn is_active(&self) -> bool {
        self.deadline_ms.is_some()
    }

    pub(super) fn update(
        &mut self,
        settings: &RemoteVoiceSettings,
        report_active: bool,
    ) -> Result<bool, String> {
        let enabled = settings.enabled && settings.enhanced_buttons_enabled && report_active;
        if self.enabled == enabled && self.mappings == settings.button_mappings {
            return Ok(false);
        }
        self.enabled = enabled;
        self.mappings = settings.button_mappings.clone();
        self.reset()
    }

    pub(super) fn edge(
        &mut self,
        button: &'static str,
        pressed: bool,
        now_ms: u64,
    ) -> Option<Result<bool, String>> {
        if self.consumed.contains(button) {
            if !pressed {
                self.consumed.remove(button);
            }
            return Some(Ok(false));
        }
        if !pressed {
            return None;
        }
        let mapped = self.mappings.iter().any(|mapping| {
            mapping.button == button && mapping.action == RemoteAction::WindowMoveHold
        });
        if mapped {
            self.consumed.insert(button);
            if self.is_active() {
                return Some(self.cancel());
            }
            if !self.enabled {
                return Some(Err("移屏选择需要完整按键支持已连接。".to_owned()));
            }
            return Some(match self.keys.hold() {
                Ok(()) => {
                    self.deadline_ms = Some(now_ms.saturating_add(SELECTION_TIMEOUT_MS));
                    Ok(true)
                }
                Err(error) => Err(self.with_cleanup(error)),
            });
        }
        if !self.is_active() {
            return None;
        }
        if matches!(button, "left" | "right") {
            self.consumed.insert(button);
            return Some(match self.keys.direction(button == "right") {
                Ok(()) => self.cancel(),
                Err(error) => Err(self.with_cleanup(error)),
            });
        }
        if button == "back" {
            self.consumed.insert(button);
            return Some(self.cancel());
        }
        None
    }

    // Native arrows already reach Windows with our modifiers. Observation only
    // ends the selection after their real release; it never injects an action.
    pub(super) fn observe_native(&mut self, buttons: &[&str]) -> Option<Result<bool, String>> {
        if !self.is_active() {
            return None;
        }
        let direction = buttons
            .iter()
            .any(|button| matches!(*button, "left" | "right"));
        if self.native_direction_held && !direction {
            return Some(self.cancel());
        }
        self.native_direction_held = direction;
        None
    }

    pub(super) fn cancel(&mut self) -> Result<bool, String> {
        let changed = self.is_active() || self.keys.is_held();
        self.deadline_ms = None;
        self.native_direction_held = false;
        self.keys.release().map(|()| changed)
    }

    pub(super) fn reset(&mut self) -> Result<bool, String> {
        self.consumed.clear();
        self.cancel()
    }

    fn with_cleanup(&mut self, error: String) -> String {
        match self.cancel() {
            Ok(_) => error,
            Err(cleanup) => format!("{error}；移屏修饰键释放失败：{cleanup}"),
        }
    }

    pub(super) fn poll(
        &mut self,
        now_ms: u64,
        connected: &mut impl FnMut() -> Result<bool, String>,
    ) -> Option<Result<bool, String>> {
        if self.deadline_ms.is_some_and(|deadline| now_ms >= deadline) {
            return Some(self.cancel());
        }
        if !self.keys.is_held() || now_ms < self.next_probe_ms {
            return None;
        }
        self.next_probe_ms = now_ms.saturating_add(100);
        if !self.is_active() {
            return Some(self.cancel());
        }
        let error = match connected() {
            Ok(true) => return None,
            Ok(false) => "遥控器已断开，已取消移屏选择。".to_owned(),
            Err(error) => format!("无法确认遥控器连接，已取消移屏选择：{error}"),
        };
        Some(Err(self.with_cleanup(error)))
    }
}

impl<P: MoveKeys> Drop for WindowMoveSelection<P> {
    fn drop(&mut self) {
        let _ = self.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Default)]
    struct KeyState {
        held: bool,
        downs: usize,
        ups: usize,
        directions: Vec<bool>,
        hold_error: bool,
        release_error: bool,
        direction_error: bool,
    }
    struct TestKeys(Rc<RefCell<KeyState>>);
    impl MoveKeys for TestKeys {
        fn hold(&mut self) -> Result<(), String> {
            let mut state = self.0.borrow_mut();
            state.downs += 1;
            state.held = true;
            if state.hold_error {
                Err("down failed".to_owned())
            } else {
                Ok(())
            }
        }
        fn release(&mut self) -> Result<(), String> {
            let mut state = self.0.borrow_mut();
            if !state.held {
                return Ok(());
            }
            state.ups += 1;
            if state.release_error {
                return Err("up failed".to_owned());
            }
            state.held = false;
            Ok(())
        }
        fn direction(&mut self, right: bool) -> Result<(), String> {
            let mut state = self.0.borrow_mut();
            assert!(state.held);
            state.directions.push(right);
            if state.direction_error {
                Err("direction failed".to_owned())
            } else {
                Ok(())
            }
        }
        fn is_held(&self) -> bool {
            self.0.borrow().held
        }
    }
    fn configured() -> (
        WindowMoveSelection<TestKeys>,
        Rc<RefCell<KeyState>>,
        RemoteVoiceSettings,
    ) {
        let keys = Rc::new(RefCell::new(KeyState::default()));
        let mut controller = WindowMoveSelection::new(TestKeys(Rc::clone(&keys)));
        let settings = RemoteVoiceSettings {
            enabled: true,
            enhanced_buttons_enabled: true,
            button_mappings: vec![ButtonMapping {
                button: "home".to_owned(),
                action: RemoteAction::WindowMoveHold,
            }],
            ..RemoteVoiceSettings::default()
        };
        controller.update(&settings, true).unwrap();
        (controller, keys, settings)
    }
    fn tap(controller: &mut WindowMoveSelection<TestKeys>, button: &'static str, now: u64) {
        controller.edge(button, true, now).unwrap().unwrap();
        controller.edge(button, false, now + 1).unwrap().unwrap();
    }
    #[test]
    fn tap_home_then_native_arrow_keeps_modifiers_until_arrow_release_without_injection() {
        let (mut c, keys, _) = configured();
        tap(&mut c, "home", 0);
        assert!(c.is_active() && keys.borrow().held);
        assert_eq!(c.observe_native(&[]), None);
        assert_eq!(c.observe_native(&["left"]), None);
        assert!(c.is_active());
        assert_eq!(c.observe_native(&[]), Some(Ok(true)));
        assert!(!c.is_active() && !keys.borrow().held);
        assert!(keys.borrow().directions.is_empty());
        assert_eq!(keys.borrow().downs, 1);
        assert_eq!(keys.borrow().ups, 1);
    }
    #[test]
    fn captured_arrows_move_once_then_consume_repeat_and_up_and_restore_other_bindings() {
        for (button, right) in [("left", false), ("right", true)] {
            let (mut c, keys, _) = configured();
            assert_eq!(c.edge(button, true, 0), None);
            tap(&mut c, "home", 1);
            assert_eq!(c.edge(button, true, 2), Some(Ok(true)));
            assert_eq!(c.edge(button, true, 3), Some(Ok(false)));
            assert_eq!(c.edge(button, false, 4), Some(Ok(false)));
            assert_eq!(c.edge(button, true, 5), None);
            assert_eq!(keys.borrow().directions, [right]);
            assert!(!c.is_active() && !keys.borrow().held);
        }
    }
    #[test]
    fn repeating_activation_down_does_not_toggle_but_a_second_tap_or_back_cancels() {
        for cancel in ["home", "back"] {
            let (mut c, keys, _) = configured();
            c.edge("home", true, 0).unwrap().unwrap();
            assert_eq!(c.edge("home", true, 1), Some(Ok(false)));
            assert!(c.is_active());
            c.edge("home", false, 2).unwrap().unwrap();
            tap(&mut c, cancel, 3);
            assert!(!c.is_active() && !keys.borrow().held);
            assert_eq!(keys.borrow().downs, 1);
        }
    }
    #[test]
    fn selection_times_out_and_configuration_module_or_report_changes_cancel() {
        let (mut c, keys, _) = configured();
        tap(&mut c, "home", 0);
        assert_eq!(c.poll(9999, &mut || Ok(true)), None);
        assert_eq!(
            c.poll(10000, &mut || panic!("timeout does not query")),
            Some(Ok(true))
        );
        assert!(!keys.borrow().held);
        for change in 0..4 {
            let (mut c, keys, mut settings) = configured();
            tap(&mut c, "home", 0);
            match change {
                0 => settings.enabled = false,
                1 => settings.enhanced_buttons_enabled = false,
                2 => settings.button_mappings[0].action = RemoteAction::Native,
                _ => {}
            }
            assert_eq!(c.update(&settings, change != 3), Ok(true));
            assert!(!keys.borrow().held);
        }
    }
    #[test]
    fn disconnected_or_unknown_connection_cancels_and_probes_are_bounded() {
        for status in [Ok(false), Err("Bluetooth failed".to_owned())] {
            let (mut c, keys, _) = configured();
            assert_eq!(c.poll(0, &mut || panic!("idle")), None);
            tap(&mut c, "home", 0);
            assert_eq!(c.poll(0, &mut || Ok(true)), None);
            assert_eq!(c.poll(99, &mut || panic!("bounded")), None);
            assert!(c.poll(100, &mut || status.clone()).unwrap().is_err());
            assert!(!keys.borrow().held);
        }
    }
    #[test]
    fn failed_hold_or_direction_reports_cleanup_failure_and_retries_pending_release() {
        for failed_hold in [true, false] {
            let (mut c, keys, _) = configured();
            if !failed_hold {
                tap(&mut c, "home", 0);
            }
            keys.borrow_mut().hold_error = failed_hold;
            keys.borrow_mut().direction_error = !failed_hold;
            keys.borrow_mut().release_error = true;
            let error = c
                .edge(if failed_hold { "home" } else { "left" }, true, 2)
                .unwrap()
                .unwrap_err();
            assert!(
                error.contains(if failed_hold {
                    "down failed"
                } else {
                    "direction failed"
                }) && error.contains("up failed")
            );
            keys.borrow_mut().release_error = false;
            assert_eq!(c.poll(3, &mut || panic!("retry release")), Some(Ok(true)));
            assert!(!keys.borrow().held && !c.is_active());
        }
    }
    #[test]
    fn disabled_support_rejects_activation_and_drop_releases_an_armed_selection() {
        let (mut c, keys, settings) = configured();
        c.update(&settings, false).unwrap();
        assert!(c.edge("home", true, 0).unwrap().is_err());
        c.edge("home", false, 1).unwrap().unwrap();
        c.update(&settings, true).unwrap();
        tap(&mut c, "home", 2);
        drop(c);
        assert!(!keys.borrow().held);
    }

    #[test]
    fn source_reset_drops_old_consumed_down_and_allows_a_fresh_activation() {
        let (mut c, keys, settings) = configured();
        c.edge("home", true, 0).unwrap().unwrap();
        c.update(&settings, false).unwrap();
        c.update(&settings, true).unwrap();
        tap(&mut c, "home", 1);
        assert!(c.is_active());
        assert_eq!(keys.borrow().downs, 2);
    }

    #[cfg(windows)]
    #[test]
    fn native_order_is_shift_then_win_and_releases_in_reverse() {
        let mut keys = WindowsMoveKeys::default();
        let mut edges = Vec::new();
        keys.hold_with(
            || Ok(()),
            |input| {
                edges.extend_from_slice(input);
                Ok(())
            },
        )
        .unwrap();
        keys.release_with(|input| {
            edges.extend_from_slice(input);
            Ok(())
        })
        .unwrap();
        assert_eq!(
            edges,
            [(0xa0, true), (0x5b, true), (0x5b, false), (0xa0, false)]
        );
        assert!(!keys.is_held());
    }

    #[cfg(windows)]
    #[test]
    fn native_partial_down_owns_only_accepted_prefix_and_retries_failed_up() {
        let mut keys = WindowsMoveKeys::default();
        assert!(keys
            .hold_with(
                || Err("physical modifier held".to_owned()),
                |_| panic!("must not inject")
            )
            .is_err());
        assert!(!keys.is_held());
        assert!(keys
            .hold_with(
                || Ok(()),
                |input| if input[0].0 == 0x5b {
                    Err("Win rejected".to_owned())
                } else {
                    Ok(())
                }
            )
            .is_err());
        assert_eq!(keys.held, [0xa0]);
        assert!(keys
            .release_with(|_| Err("up rejected".to_owned()))
            .is_err());
        assert_eq!(keys.held, [0xa0]);
        let mut edges = Vec::new();
        keys.release_with(|input| {
            edges.extend_from_slice(input);
            Ok(())
        })
        .unwrap();
        assert_eq!(edges, [(0xa0, false)]);
        assert!(!keys.is_held());
    }
}

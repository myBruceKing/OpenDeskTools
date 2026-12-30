use std::collections::HashMap;

use super::{ButtonMapping, RemoteAction, RemoteVoiceSettings};

const REPEAT_DELAY_MS: u64 = 400;
const REPEAT_INTERVAL_MS: u64 = 80;

struct HeldAction {
    action: RemoteAction,
    started_ms: u64,
    completed: bool,
    cancelled: bool,
    repeat_due_ms: Option<u64>,
}

pub(super) struct ButtonActionCoordinator {
    held: HashMap<&'static str, HeldAction>,
    mappings: Vec<ButtonMapping>,
    shutdown_hold_ms: u64,
    pub(super) shutdown_state: &'static str,
}

impl ButtonActionCoordinator {
    pub(super) fn new(settings: &RemoteVoiceSettings) -> Self {
        Self {
            held: HashMap::new(),
            mappings: settings.button_mappings.clone(),
            shutdown_hold_ms: u64::from(settings.shutdown_hold_seconds) * 1000,
            shutdown_state: "idle",
        }
    }

    pub(super) fn update_configuration(&mut self, settings: &RemoteVoiceSettings) -> bool {
        let duration = u64::from(settings.shutdown_hold_seconds) * 1000;
        if !settings.enabled
            || self.mappings != settings.button_mappings
            || self.shutdown_hold_ms != duration
        {
            self.mappings = settings.button_mappings.clone();
            self.shutdown_hold_ms = duration;
            return self.cancel_pending();
        }
        false
    }

    // Picker and move gestures also end holds, but only a real release may turn off the screen.
    pub(super) fn end_hold(&mut self, button: &str) -> Option<RemoteAction> {
        let held = self.held.remove(button)?;
        if held.cancelled || held.completed {
            return None;
        }
        if held.action == RemoteAction::ShutdownHold {
            self.shutdown_state = "cancelled";
        }
        Some(held.action)
    }

    pub(super) fn edge(
        &mut self,
        button: &'static str,
        pressed: bool,
        native_action: Option<RemoteAction>,
        now_ms: u64,
        dispatch: &mut impl FnMut(RemoteAction) -> Result<(), String>,
    ) -> Result<bool, String> {
        if !pressed {
            match self.end_hold(button) {
                Some(RemoteAction::ShutdownHold) => return Ok(true),
                Some(RemoteAction::ScreenOff) => dispatch(RemoteAction::ScreenOff)?,
                _ => {}
            }
            return Ok(false);
        }
        if self.held.contains_key(button) {
            // Input repeats are duplicate edges; only tick schedules mapped repeats.
            return Ok(false);
        }
        let action = self
            .mappings
            .iter()
            .find(|mapping| mapping.button == button)
            .map_or(RemoteAction::None, |mapping| mapping.action);
        let is_shutdown = action == RemoteAction::ShutdownHold;
        let needs_dispatch = !matches!(action, RemoteAction::None | RemoteAction::Native)
            && native_action != Some(action);
        let repeat_due_ms = (needs_dispatch
            && matches!(
                action,
                RemoteAction::Backspace
                    | RemoteAction::VolumeUp
                    | RemoteAction::VolumeDown
                    | RemoteAction::ArrowUp
                    | RemoteAction::ArrowDown
                    | RemoteAction::ArrowLeft
                    | RemoteAction::ArrowRight
            ))
        .then_some(now_ms.saturating_add(REPEAT_DELAY_MS));
        self.held.insert(
            button,
            HeldAction {
                action,
                started_ms: now_ms,
                completed: !is_shutdown && action != RemoteAction::ScreenOff,
                cancelled: false,
                repeat_due_ms,
            },
        );
        if is_shutdown {
            self.shutdown_state = "holding";
            return Ok(true);
        }
        // A key-up arriving after the display powers down can wake it immediately.
        if action == RemoteAction::ScreenOff {
            return Ok(false);
        }
        // Native volume/Backspace keys already have Windows behavior.
        // Report-layer and vendor VK_FF events still need mapped injection.
        if needs_dispatch {
            if let Err(error) = dispatch(action) {
                let held = self.held.get_mut(button).expect("new hold was inserted");
                held.repeat_due_ms = None;
                held.cancelled = true;
                return Err(error);
            }
        }
        Ok(false)
    }

    pub(super) fn has_due_shutdown(&self, now_ms: u64) -> bool {
        self.held.values().any(|held| {
            held.action == RemoteAction::ShutdownHold
                && !held.completed
                && !held.cancelled
                && now_ms.saturating_sub(held.started_ms) >= self.shutdown_hold_ms
        })
    }

    pub(super) fn has_due_action(&self, now_ms: u64) -> bool {
        self.has_due_shutdown(now_ms)
            || self
                .held
                .values()
                .any(|held| !held.cancelled && held.repeat_due_ms.is_some_and(|due| now_ms >= due))
    }

    pub(super) fn has_pending_action(&self) -> bool {
        self.held.values().any(|held| {
            !held.cancelled
                && ((held.action == RemoteAction::ShutdownHold && !held.completed)
                    || held.repeat_due_ms.is_some())
        })
    }

    pub(super) fn tick(
        &mut self,
        now_ms: u64,
        connected: bool,
        dispatch: &mut impl FnMut(RemoteAction) -> Result<(), String>,
    ) -> Result<bool, String> {
        if !connected {
            return Ok(self.cancel_pending());
        }
        let mut changed = false;
        for held in self.held.values_mut() {
            if !held.cancelled && held.repeat_due_ms.is_some_and(|due| now_ms >= due) {
                // A delayed tick performs one action; missed intervals are not replayed.
                held.repeat_due_ms = Some(now_ms.saturating_add(REPEAT_INTERVAL_MS));
                if let Err(error) = dispatch(held.action) {
                    held.repeat_due_ms = None;
                    held.cancelled = true;
                    return Err(error);
                }
                changed = true;
            }
            if held.action == RemoteAction::ShutdownHold
                && !held.completed
                && !held.cancelled
                && now_ms.saturating_sub(held.started_ms) >= self.shutdown_hold_ms
            {
                held.completed = true;
                self.shutdown_state = "triggered";
                changed = true;
                if let Err(error) = dispatch(RemoteAction::ShutdownHold) {
                    self.shutdown_state = "cancelled";
                    return Err(error);
                }
            }
        }
        Ok(changed)
    }

    pub(super) fn cancel_pending(&mut self) -> bool {
        self.cancel_matching(|_, _| true)
    }

    pub(super) fn cancel_picker_bindings(&mut self) -> bool {
        self.cancel_matching(|button, action| {
            matches!(button, "left" | "right" | "up" | "down" | "ok" | "back")
                || action == RemoteAction::ShutdownHold
        })
    }

    fn cancel_matching(&mut self, matches: impl Fn(&str, RemoteAction) -> bool) -> bool {
        let mut changed = false;
        let mut cancelled_shutdown = false;
        for (button, held) in &mut self.held {
            if matches(button, held.action)
                && !held.cancelled
                && (!held.completed || held.repeat_due_ms.is_some())
            {
                held.cancelled = true;
                held.repeat_due_ms = None;
                changed = true;
                cancelled_shutdown |= held.action == RemoteAction::ShutdownHold;
            }
        }
        if cancelled_shutdown {
            self.shutdown_state = "cancelled";
        }
        changed
    }

    pub(super) fn release_all(&mut self) {
        self.cancel_pending();
        self.held.clear();
    }
}

pub(super) fn native_volume_button(button: &str) -> Option<RemoteAction> {
    match button {
        "volume_up" => Some(RemoteAction::VolumeUp),
        "volume_down" => Some(RemoteAction::VolumeDown),
        "volume_mute" => Some(RemoteAction::VolumeMute),
        _ => None,
    }
}

pub(super) fn is_volume_action(action: RemoteAction) -> bool {
    matches!(
        action,
        RemoteAction::VolumeUp | RemoteAction::VolumeDown | RemoteAction::VolumeMute
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infrastructure::remote_voice::system_actions::{
        execute, NavigationKey, SystemActionPlatform,
    };

    #[derive(Default)]
    struct RecordingPlatform {
        actions: Vec<&'static str>,
    }
    impl SystemActionPlatform for RecordingPlatform {
        fn navigation_key(&mut self, key: NavigationKey) -> Result<(), String> {
            self.actions.push(match key {
                NavigationKey::Enter => "enter",
                NavigationKey::Up => "arrow_up",
                NavigationKey::Down => "arrow_down",
                NavigationKey::Left => "arrow_left",
                NavigationKey::Right => "arrow_right",
            });
            Ok(())
        }
        fn backspace(&mut self) -> Result<(), String> {
            self.actions.push("backspace");
            Ok(())
        }
        fn volume_up(&mut self) -> Result<(), String> {
            self.actions.push("up");
            Ok(())
        }
        fn volume_down(&mut self) -> Result<(), String> {
            self.actions.push("down");
            Ok(())
        }
        fn volume_mute(&mut self) -> Result<(), String> {
            self.actions.push("mute");
            Ok(())
        }
        fn show_desktop(&mut self) -> Result<(), String> {
            self.actions.push("desktop");
            Ok(())
        }
        fn screen_off(&mut self) -> Result<(), String> {
            self.actions.push("screen_off");
            Ok(())
        }
        fn switch_window(&mut self) -> Result<(), String> {
            self.actions.push("switch_window");
            Ok(())
        }
        fn shutdown(&mut self) -> Result<(), String> {
            self.actions.push("shutdown");
            Ok(())
        }
    }

    fn settings(action: RemoteAction) -> RemoteVoiceSettings {
        let mut settings = RemoteVoiceSettings {
            enabled: true,
            ..RemoteVoiceSettings::default()
        };
        settings
            .button_mappings
            .iter_mut()
            .find(|mapping| mapping.button == "menu")
            .unwrap()
            .action = action;
        settings
    }

    #[test]
    fn mapped_repeat_has_initial_delay_fixed_interval_and_no_catch_up_or_down_reset() {
        for action in [
            RemoteAction::Backspace,
            RemoteAction::VolumeUp,
            RemoteAction::VolumeDown,
            RemoteAction::ArrowUp,
            RemoteAction::ArrowDown,
            RemoteAction::ArrowLeft,
            RemoteAction::ArrowRight,
        ] {
            let mut coordinator = ButtonActionCoordinator::new(&settings(action));
            let mut platform = RecordingPlatform::default();
            coordinator
                .edge("menu", true, None, 0, &mut |action| {
                    execute(action, &mut platform)
                })
                .unwrap();
            coordinator
                .edge("menu", true, None, 350, &mut |action| {
                    execute(action, &mut platform)
                })
                .unwrap();
            assert!(!coordinator.has_due_action(399));
            assert!(coordinator.has_due_action(400));
            for (now, count) in [
                (399, 1),
                (400, 2),
                (479, 2),
                (480, 3),
                (5000, 4),
                (5000, 4),
                (5079, 4),
                (5080, 5),
            ] {
                coordinator
                    .tick(now, true, &mut |action| execute(action, &mut platform))
                    .unwrap();
                assert_eq!(platform.actions.len(), count, "action={action:?} now={now}");
            }
            coordinator
                .edge("menu", false, None, 5081, &mut |action| {
                    execute(action, &mut platform)
                })
                .unwrap();
            assert!(!coordinator.has_due_action(10_000));
            coordinator
                .tick(10_000, true, &mut |_| panic!("release must stop repeat"))
                .unwrap();
            coordinator
                .edge("menu", true, None, 11_000, &mut |action| {
                    execute(action, &mut platform)
                })
                .unwrap();
            assert_eq!(platform.actions.len(), 6);
            assert!(!coordinator.has_due_action(11_399));
            assert!(coordinator.has_due_action(11_400));
            assert_eq!(coordinator.shutdown_state, "idle");
        }
    }

    #[test]
    fn native_repeatable_keys_and_other_mapped_actions_do_not_schedule_synthetic_repeats() {
        for action in [
            RemoteAction::Backspace,
            RemoteAction::VolumeUp,
            RemoteAction::VolumeDown,
            RemoteAction::Enter,
            RemoteAction::ArrowUp,
            RemoteAction::ArrowDown,
            RemoteAction::ArrowLeft,
            RemoteAction::ArrowRight,
        ] {
            let mut coordinator = ButtonActionCoordinator::new(&settings(action));
            coordinator
                .edge("menu", true, Some(action), 0, &mut |_| {
                    panic!("native action must not dispatch")
                })
                .unwrap();
            assert!(!coordinator.has_due_action(10_000));
            coordinator
                .tick(10_000, true, &mut |_| {
                    panic!("native action must not repeat")
                })
                .unwrap();
        }
        for action in [
            RemoteAction::None,
            RemoteAction::Enter,
            RemoteAction::VolumeMute,
            RemoteAction::ShowDesktop,
            RemoteAction::SwitchWindow,
            RemoteAction::ClipboardPanel,
            RemoteAction::Screenshot,
            RemoteAction::PinImage,
            RemoteAction::QrConvert,
            RemoteAction::ToolMenu,
        ] {
            let mut coordinator = ButtonActionCoordinator::new(&settings(action));
            let mut actions = Vec::new();
            coordinator
                .edge("menu", true, None, 0, &mut |action| {
                    actions.push(action);
                    Ok(())
                })
                .unwrap();
            coordinator
                .tick(10_000, true, &mut |_| {
                    panic!("action must remain single shot")
                })
                .unwrap();
            assert_eq!(actions.len(), usize::from(action != RemoteAction::None));
            assert!(!coordinator.has_due_action(10_000));
            coordinator
                .edge("menu", true, None, 10_001, &mut |_| {
                    panic!("held key must not dispatch twice")
                })
                .unwrap();
            coordinator
                .edge("menu", false, None, 10_002, &mut |_| Ok(()))
                .unwrap();
            coordinator
                .edge("menu", true, None, 10_003, &mut |action| {
                    actions.push(action);
                    Ok(())
                })
                .unwrap();
            assert_eq!(actions.len(), 2 * usize::from(action != RemoteAction::None));
        }
    }

    #[test]
    fn repeat_cancellation_on_configuration_disconnect_and_stop_never_changes_shutdown_state() {
        for change in 0..5 {
            let mut configuration = settings(RemoteAction::Backspace);
            let mut coordinator = ButtonActionCoordinator::new(&configuration);
            coordinator
                .edge("menu", true, None, 0, &mut |_| Ok(()))
                .unwrap();
            match change {
                0 => {
                    coordinator
                        .tick(400, false, &mut |_| panic!("disconnected"))
                        .unwrap();
                }
                1 => {
                    configuration.enabled = false;
                    coordinator.update_configuration(&configuration);
                }
                2 => {
                    configuration.shutdown_hold_seconds = 2;
                    coordinator.update_configuration(&configuration);
                }
                3 => {
                    configuration.button_mappings[0].action = RemoteAction::Screenshot;
                    coordinator.update_configuration(&configuration);
                }
                _ => {
                    coordinator.cancel_pending();
                }
            }
            assert!(!coordinator.has_due_action(10_000));
            coordinator
                .edge("menu", true, None, 500, &mut |_| {
                    panic!("same hold stays cancelled")
                })
                .unwrap();
            coordinator
                .tick(10_000, true, &mut |_| {
                    panic!("cancelled hold must not restart")
                })
                .unwrap();
            assert_eq!(coordinator.shutdown_state, "idle");
            coordinator
                .edge("menu", false, None, 10_001, &mut |_| Ok(()))
                .unwrap();
            configuration.enabled = true;
            coordinator.update_configuration(&configuration);
            let mut calls = 0;
            coordinator
                .edge("menu", true, None, 11_000, &mut |_| {
                    calls += 1;
                    Ok(())
                })
                .unwrap();
            assert_eq!(calls, 1);
        }
    }

    #[test]
    fn failed_initial_or_repeated_action_stops_only_that_hold_until_release() {
        for fail_initial in [true, false] {
            let mut coordinator = ButtonActionCoordinator::new(&settings(RemoteAction::Backspace));
            let initial = coordinator.edge("menu", true, None, 0, &mut |_| {
                if fail_initial {
                    Err("rejected".to_owned())
                } else {
                    Ok(())
                }
            });
            assert_eq!(initial.is_err(), fail_initial);
            if !fail_initial {
                assert!(coordinator
                    .tick(400, true, &mut |_| Err("rejected".to_owned()))
                    .is_err());
            }
            assert!(!coordinator.has_due_action(10_000));
            coordinator
                .edge("menu", true, None, 500, &mut |_| {
                    panic!("duplicate down must not retry")
                })
                .unwrap();
            coordinator
                .tick(10_000, true, &mut |_| panic!("failed hold must not retry"))
                .unwrap();
            assert_eq!(coordinator.shutdown_state, "idle");
            coordinator
                .edge("menu", false, None, 10_001, &mut |_| Ok(()))
                .unwrap();
            let mut calls = 0;
            coordinator
                .edge("menu", true, None, 11_000, &mut |_| {
                    calls += 1;
                    Ok(())
                })
                .unwrap();
            assert_eq!(calls, 1);
            assert!(coordinator.has_due_action(11_400));
        }
    }

    #[test]
    fn back_button_backspace_avoids_native_duplicate_and_deduplicates_down_edges() {
        let mut configuration = settings(RemoteAction::None);
        configuration
            .button_mappings
            .iter_mut()
            .find(|mapping| mapping.button == "back")
            .unwrap()
            .action = RemoteAction::Backspace;
        for native_action in [None, Some(RemoteAction::Backspace)] {
            let mut coordinator = ButtonActionCoordinator::new(&configuration);
            let mut platform = RecordingPlatform::default();
            for now in [0, 10, 1000] {
                coordinator
                    .edge("back", true, native_action, now, &mut |action| {
                        execute(action, &mut platform)
                    })
                    .unwrap();
            }
            let expected_count = usize::from(native_action.is_none());
            assert_eq!(platform.actions, vec!["backspace"; expected_count]);
            coordinator
                .edge("back", false, None, 1010, &mut |action| {
                    execute(action, &mut platform)
                })
                .unwrap();
            assert_eq!(platform.actions, vec!["backspace"; expected_count]);
            coordinator
                .edge("back", true, native_action, 1020, &mut |action| {
                    execute(action, &mut platform)
                })
                .unwrap();
            coordinator
                .edge("back", false, None, 1030, &mut |action| {
                    execute(action, &mut platform)
                })
                .unwrap();
            assert_eq!(platform.actions, vec!["backspace"; expected_count * 2]);
        }
    }

    #[test]
    fn shutdown_short_press_release_cancels_without_platform_side_effect() {
        let mut coordinator = ButtonActionCoordinator::new(&settings(RemoteAction::ShutdownHold));
        let mut platform = RecordingPlatform::default();
        coordinator
            .edge("menu", true, None, 0, &mut |action| {
                execute(action, &mut platform)
            })
            .unwrap();
        coordinator
            .tick(2999, true, &mut |action| execute(action, &mut platform))
            .unwrap();
        coordinator
            .edge("menu", false, None, 2999, &mut |action| {
                execute(action, &mut platform)
            })
            .unwrap();
        coordinator
            .tick(5000, true, &mut |action| execute(action, &mut platform))
            .unwrap();
        assert_eq!(coordinator.shutdown_state, "cancelled");
        assert!(platform.actions.is_empty());
    }

    #[test]
    fn shutdown_repeat_does_not_reset_timer_and_each_hold_executes_once() {
        let mut coordinator = ButtonActionCoordinator::new(&settings(RemoteAction::ShutdownHold));
        let mut platform = RecordingPlatform::default();
        for now in [100, 1000, 3000] {
            coordinator
                .edge("menu", true, None, now, &mut |action| {
                    execute(action, &mut platform)
                })
                .unwrap();
        }
        assert!(!coordinator.has_due_shutdown(3099));
        coordinator
            .tick(3100, true, &mut |action| execute(action, &mut platform))
            .unwrap();
        coordinator
            .tick(9000, true, &mut |action| execute(action, &mut platform))
            .unwrap();
        assert_eq!(platform.actions, ["shutdown"]);
        coordinator
            .edge("menu", false, None, 9100, &mut |action| {
                execute(action, &mut platform)
            })
            .unwrap();
        coordinator
            .edge("menu", true, None, 10_000, &mut |action| {
                execute(action, &mut platform)
            })
            .unwrap();
        coordinator
            .tick(13_000, true, &mut |action| execute(action, &mut platform))
            .unwrap();
        assert_eq!(platform.actions, ["shutdown", "shutdown"]);
    }

    #[test]
    fn disconnect_disable_and_configuration_changes_cancel_held_shutdown() {
        for change in 0..4 {
            let mut settings = settings(RemoteAction::ShutdownHold);
            let mut coordinator = ButtonActionCoordinator::new(&settings);
            let mut platform = RecordingPlatform::default();
            coordinator
                .edge("menu", true, None, 0, &mut |action| {
                    execute(action, &mut platform)
                })
                .unwrap();
            match change {
                0 => {
                    coordinator
                        .tick(3000, false, &mut |action| execute(action, &mut platform))
                        .unwrap();
                }
                1 => {
                    settings.enabled = false;
                    coordinator.update_configuration(&settings);
                }
                2 => {
                    settings.shutdown_hold_seconds = 2;
                    coordinator.update_configuration(&settings);
                }
                _ => {
                    settings
                        .button_mappings
                        .iter_mut()
                        .find(|mapping| mapping.button == "menu")
                        .unwrap()
                        .action = RemoteAction::VolumeMute;
                    coordinator.update_configuration(&settings);
                }
            }
            coordinator
                .edge("menu", true, None, 4000, &mut |action| {
                    execute(action, &mut platform)
                })
                .unwrap();
            coordinator
                .tick(10_000, true, &mut |action| execute(action, &mut platform))
                .unwrap();
            assert_eq!(coordinator.shutdown_state, "cancelled");
            assert!(platform.actions.is_empty());
        }
    }

    #[test]
    fn native_volume_avoids_duplicate_and_vendor_down_edges_are_deduplicated() {
        for native in [None, Some(RemoteAction::VolumeUp)] {
            let mut settings = settings(RemoteAction::None);
            settings
                .button_mappings
                .iter_mut()
                .find(|mapping| mapping.button == "volume_up")
                .unwrap()
                .action = RemoteAction::VolumeUp;
            let mut coordinator = ButtonActionCoordinator::new(&settings);
            let mut platform = RecordingPlatform::default();
            coordinator
                .edge("volume_up", true, native, 0, &mut |action| {
                    execute(action, &mut platform)
                })
                .unwrap();
            coordinator
                .edge("volume_up", true, native, 10, &mut |action| {
                    execute(action, &mut platform)
                })
                .unwrap();
            assert_eq!(platform.actions.len(), usize::from(native.is_none()));
        }
    }

    #[test]
    fn screen_off_waits_for_release_without_repeating_or_scheduling_a_timer() {
        let mut buttons = ButtonActionCoordinator::new(&settings(RemoteAction::ScreenOff));
        let mut platform = RecordingPlatform::default();
        for time in [0, 50, 5000] {
            buttons
                .edge("menu", true, None, time, &mut |action| {
                    execute(action, &mut platform)
                })
                .unwrap();
            assert!(!buttons.has_pending_action());
            buttons
                .tick(time, true, &mut |action| execute(action, &mut platform))
                .unwrap();
        }
        assert!(platform.actions.is_empty());
        for time in [5001, 5002] {
            buttons
                .edge("menu", false, None, time, &mut |action| {
                    execute(action, &mut platform)
                })
                .unwrap();
        }
        assert_eq!(platform.actions, ["screen_off"]);
        assert_eq!(buttons.shutdown_state, "idle");
    }

    #[test]
    fn cancelled_screen_off_never_fires_on_a_late_release() {
        for reason in ["remap", "disconnect", "source", "gesture"] {
            let mut buttons = ButtonActionCoordinator::new(&settings(RemoteAction::ScreenOff));
            let mut unexpected = |_| panic!("cancelled screen off fired after {reason}");
            buttons
                .edge("menu", true, None, 0, &mut unexpected)
                .unwrap();
            match reason {
                "remap" => {
                    buttons.update_configuration(&settings(RemoteAction::Native));
                }
                "disconnect" => {
                    buttons.tick(1, false, &mut unexpected).unwrap();
                }
                "source" => buttons.release_all(),
                _ => {
                    buttons.end_hold("menu");
                }
            }
            buttons
                .edge("menu", false, None, 2, &mut unexpected)
                .unwrap();
        }
    }

    #[test]
    fn all_system_actions_route_through_the_recording_platform() {
        let mut platform = RecordingPlatform::default();
        for action in [
            RemoteAction::Backspace,
            RemoteAction::VolumeUp,
            RemoteAction::VolumeDown,
            RemoteAction::VolumeMute,
            RemoteAction::ShowDesktop,
            RemoteAction::SwitchWindow,
            RemoteAction::Enter,
            RemoteAction::ArrowUp,
            RemoteAction::ArrowDown,
            RemoteAction::ArrowLeft,
            RemoteAction::ArrowRight,
        ] {
            let mut coordinator = ButtonActionCoordinator::new(&settings(action));
            coordinator
                .edge("menu", true, None, 0, &mut |action| {
                    execute(action, &mut platform)
                })
                .unwrap();
        }
        assert_eq!(
            platform.actions,
            [
                "backspace",
                "up",
                "down",
                "mute",
                "desktop",
                "switch_window",
                "enter",
                "arrow_up",
                "arrow_down",
                "arrow_left",
                "arrow_right"
            ]
        );
    }

    #[test]
    fn system_failure_is_reported_and_a_held_shutdown_is_not_automatically_retried() {
        let mut coordinator = ButtonActionCoordinator::new(&settings(RemoteAction::ShutdownHold));
        let mut attempts = 0;
        coordinator
            .edge("menu", true, None, 0, &mut |_| {
                panic!("short press cannot execute shutdown")
            })
            .unwrap();
        let error = coordinator
            .tick(3000, true, &mut |_| {
                attempts += 1;
                Err("platform rejected".to_owned())
            })
            .unwrap_err();
        assert_eq!(error, "platform rejected");
        assert_eq!(coordinator.shutdown_state, "cancelled");
        coordinator
            .tick(4000, true, &mut |_| panic!("failed hold must not repeat"))
            .unwrap();
        assert_eq!(attempts, 1);
    }

    #[test]
    fn picker_cancels_navigation_bindings_and_shutdown_but_preserves_volume_hold() {
        let mut settings = settings(RemoteAction::ShutdownHold);
        for (button, action) in [
            ("back", RemoteAction::Backspace),
            ("volume_up", RemoteAction::VolumeUp),
        ] {
            settings
                .button_mappings
                .iter_mut()
                .find(|mapping| mapping.button == button)
                .unwrap()
                .action = action;
        }
        let mut coordinator = ButtonActionCoordinator::new(&settings);
        let mut actions = Vec::new();
        for button in ["back", "menu", "volume_up"] {
            coordinator
                .edge(button, true, None, 0, &mut |action| {
                    actions.push(action);
                    Ok(())
                })
                .unwrap();
        }
        assert!(coordinator.has_pending_action());
        assert!(coordinator.cancel_picker_bindings());
        assert_eq!(coordinator.shutdown_state, "cancelled");
        coordinator
            .tick(4000, true, &mut |action| {
                actions.push(action);
                Ok(())
            })
            .unwrap();
        assert_eq!(
            actions,
            [
                RemoteAction::Backspace,
                RemoteAction::VolumeUp,
                RemoteAction::VolumeUp
            ]
        );
        coordinator
            .edge("volume_up", false, None, 4001, &mut |_| Ok(()))
            .unwrap();
        assert!(!coordinator.has_pending_action());
    }

    #[test]
    fn unmapped_vendor_volume_does_not_implicitly_execute_an_action() {
        let mut coordinator = ButtonActionCoordinator::new(&RemoteVoiceSettings::default());
        coordinator
            .edge("volume_up", true, None, 0, &mut |_| {
                panic!("none is not a volume fallback")
            })
            .unwrap();
    }
}

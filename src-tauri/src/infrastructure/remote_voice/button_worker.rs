use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Instant;

use super::buttons::ButtonActionCoordinator;
use super::window_move::WindowMoveSelection;
use super::window_picker::{self, WindowPickerNavigation};
use super::{RemoteAction, RemoteEvent, RemoteEventSink, SharedState};

pub(super) enum ButtonInput {
    ReportChannel(bool),
    ReportSnapshot(Vec<&'static str>),
    NativeDirections(Vec<&'static str>),
    Edge {
        source: ButtonInputSource,
        button: &'static str,
        pressed: bool,
        native_action: Option<RemoteAction>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ButtonInputSource {
    RawInput,
    VendorHook,
    ReportCapture,
}

#[derive(Default)]
struct ButtonInputMerger {
    raw: BTreeSet<&'static str>,
    vendor: BTreeSet<&'static str>,
    report: BTreeSet<&'static str>,
    report_active: bool,
    blocked: BTreeSet<&'static str>,
}

impl ButtonInputMerger {
    fn edge(&mut self, source: ButtonInputSource, button: &'static str, pressed: bool) -> bool {
        let was_pressed = self.is_pressed(button);
        let held = match source {
            ButtonInputSource::RawInput => &mut self.raw,
            ButtonInputSource::VendorHook => &mut self.vendor,
            ButtonInputSource::ReportCapture => &mut self.report,
        };
        if pressed {
            held.insert(button);
        } else {
            held.remove(button);
        }
        if !self.report_active
            && !pressed
            && source != ButtonInputSource::ReportCapture
            && !self.active_contains(button)
        {
            self.blocked.remove(button);
        }
        was_pressed != self.is_pressed(button)
    }

    fn is_pressed(&self, button: &str) -> bool {
        !self.blocked.contains(button) && self.active_contains(button)
    }

    fn active_contains(&self, button: &str) -> bool {
        if self.report_active {
            self.report.contains(button)
        } else {
            self.raw.contains(button) || self.vendor.contains(button)
        }
    }

    fn set_report_channel(&mut self, active: bool) -> bool {
        if self.report_active == active {
            return false;
        }
        // Switching sources cancels old holds. A key already held must first
        // be absent from a real snapshot/release before it can trigger again.
        self.blocked.extend(self.raw.union(&self.vendor).copied());
        self.blocked.extend(self.report.iter().copied());
        self.report.clear();
        self.report_active = active;
        true
    }

    fn report_snapshot(
        &mut self,
        buttons: Vec<&'static str>,
    ) -> Vec<(&'static str, bool, Option<RemoteAction>)> {
        if !self.report_active {
            return Vec::new();
        }
        let before: BTreeSet<_> = self
            .report
            .iter()
            .copied()
            .filter(|button| self.is_pressed(button))
            .collect();
        let next: BTreeSet<_> = buttons.into_iter().collect();
        let keys: Vec<_> = self.report.union(&next).copied().collect();
        for button in keys {
            self.edge(
                ButtonInputSource::ReportCapture,
                button,
                next.contains(button),
            );
        }
        self.blocked.retain(|button| self.report.contains(button));
        let after: BTreeSet<_> = self
            .report
            .iter()
            .copied()
            .filter(|button| self.is_pressed(button))
            .collect();
        after
            .difference(&before)
            .map(|button| (*button, true, None))
            .chain(
                before
                    .difference(&after)
                    .map(|button| (*button, false, None)),
            )
            .collect()
    }
}

pub(super) fn run(
    shared: Arc<Mutex<SharedState>>,
    stop: Arc<AtomicBool>,
    sink: RemoteEventSink,
    receiver: mpsc::Receiver<ButtonInput>,
    connection_status: impl FnMut() -> Result<bool, String>,
) {
    run_with_picker(
        shared,
        stop,
        sink,
        receiver,
        connection_status,
        window_picker::is_visible,
        window_picker::send_key,
    );
}

fn run_with_picker(
    shared: Arc<Mutex<SharedState>>,
    stop: Arc<AtomicBool>,
    sink: RemoteEventSink,
    receiver: mpsc::Receiver<ButtonInput>,
    mut connection_status: impl FnMut() -> Result<bool, String>,
    mut picker_visible: impl FnMut() -> bool,
    mut send_picker_key: impl FnMut(u16) -> Result<(), String>,
) {
    let Ok(state) = shared.lock() else { return };
    let mut settings = state.settings.clone();
    drop(state);
    let mut buttons = ButtonActionCoordinator::new(&settings);
    let mut input_merger = ButtonInputMerger::default();
    let mut picker_navigation = WindowPickerNavigation::default();
    let mut window_move = WindowMoveSelection::default();
    publish_move_update(
        window_move.update(&settings, input_merger.report_active),
        window_move.is_active(),
        &shared,
        &sink,
    );
    let clock = Instant::now();
    let mut dispatch = |action| {
        if stop.load(Ordering::Acquire) {
            return Err("遥控器连接已停止，待执行动作已取消。".to_owned());
        }
        let result = sink(RemoteEvent::Action(action));
        publish_action_result(&result, &shared, &sink);
        result
    };
    let refresh = |settings: &mut super::RemoteVoiceSettings,
                   buttons: &mut ButtonActionCoordinator,
                   window_move: &mut WindowMoveSelection,
                   report_active| {
        let Ok(state) = shared.lock() else {
            return false;
        };
        if state.settings == *settings && settings.enabled {
            return true;
        }
        settings.clone_from(&state.settings);
        drop(state);
        if buttons.update_configuration(settings) {
            publish(buttons, &shared, &sink);
        }
        publish_move_update(
            window_move.update(settings, report_active),
            window_move.is_active(),
            &shared,
            &sink,
        );
        true
    };
    'worker: while !stop.load(Ordering::Acquire) {
        let active = buttons.has_pending_action() || window_move.is_active();
        let first = receiver.recv_timeout(super::worker_wait(active));
        if stop.load(Ordering::Acquire)
            || !refresh(
                &mut settings,
                &mut buttons,
                &mut window_move,
                input_merger.report_active,
            )
        {
            break;
        }
        for input in std::iter::once(first).chain(receiver.try_iter().map(Ok)) {
            let edges = match input {
                Ok(ButtonInput::ReportChannel(active)) => {
                    if input_merger.set_report_channel(active) {
                        buttons.release_all();
                        picker_navigation.clear();
                        publish_move_update(
                            window_move.reset(),
                            window_move.is_active(),
                            &shared,
                            &sink,
                        );
                        publish(&buttons, &shared, &sink);
                    }
                    publish_move_update(
                        window_move.update(&settings, input_merger.report_active),
                        window_move.is_active(),
                        &shared,
                        &sink,
                    );
                    continue;
                }
                Ok(ButtonInput::ReportSnapshot(snapshot)) => input_merger.report_snapshot(snapshot),
                Ok(ButtonInput::NativeDirections(snapshot)) => {
                    if input_merger.report_active {
                        if let Some(result) = window_move.observe_native(&snapshot) {
                            publish_move_update(result, window_move.is_active(), &shared, &sink);
                        }
                    }
                    continue;
                }
                Ok(ButtonInput::Edge {
                    source,
                    button,
                    pressed,
                    native_action,
                }) => {
                    if !input_merger.edge(source, button, pressed) {
                        continue;
                    }
                    vec![(button, pressed, native_action)]
                }
                Err(mpsc::RecvTimeoutError::Timeout) => Vec::new(),
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    break 'worker;
                }
            };
            for (button, pressed, native_action) in edges {
                if pressed {
                    if let Ok(mut state) = shared.lock() {
                        state.runtime.last_button = Some(button.to_owned());
                    }
                }
                let visible = window_picker::enabled(&settings, input_merger.report_active)
                    && picker_visible();
                let navigation =
                    picker_navigation.edge(button, pressed, visible, &mut send_picker_key);
                if navigation != Ok(false) {
                    if pressed {
                        buttons.cancel_picker_bindings();
                        publish_action_result(&navigation, &shared, &sink);
                    }
                    let _ = buttons.edge(button, false, None, 0, &mut dispatch);
                    publish(&buttons, &shared, &sink);
                    continue;
                }
                if let Some(result) =
                    window_move.edge(button, pressed, clock.elapsed().as_millis() as u64)
                {
                    let _ = buttons.edge(button, false, None, 0, &mut dispatch);
                    publish_move_update(result, window_move.is_active(), &shared, &sink);
                    continue;
                }
                let _ = buttons.edge(
                    button,
                    pressed,
                    native_action,
                    clock.elapsed().as_millis() as u64,
                    &mut dispatch,
                );
                publish(&buttons, &shared, &sink);
            }
        }
        // A dispatch can change settings. Recheck before firing a repeat or a
        // shutdown, without reading the same snapshot twice on an idle tick.
        if (buttons.has_pending_action() || window_move.is_active())
            && !refresh(
                &mut settings,
                &mut buttons,
                &mut window_move,
                input_merger.report_active,
            )
        {
            break;
        }
        if buttons.has_pending_action()
            && window_picker::enabled(&settings, input_merger.report_active)
            && picker_visible()
            && buttons.cancel_picker_bindings()
        {
            publish(&buttons, &shared, &sink);
        }
        if let Some(result) =
            window_move.poll(clock.elapsed().as_millis() as u64, &mut connection_status)
        {
            publish_move_update(result, window_move.is_active(), &shared, &sink);
        }
        tick_actions(
            &mut buttons,
            &shared,
            &sink,
            clock.elapsed().as_millis() as u64,
            stop.load(Ordering::Acquire),
            &mut connection_status,
            &mut dispatch,
        );
    }
    publish_move_update(window_move.reset(), window_move.is_active(), &shared, &sink);
    buttons.cancel_pending();
    publish(&buttons, &shared, &sink);
}

fn publish_move_update(
    result: Result<bool, String>,
    active: bool,
    shared: &Mutex<SharedState>,
    sink: &RemoteEventSink,
) {
    if result != Ok(false) {
        if let Ok(mut state) = shared.lock() {
            state.runtime.window_move_state = if active { "choosing" } else { "idle" };
        }
        publish_action_result(&result, shared, sink);
    }
}

fn publish_action_result<T>(
    result: &Result<T, String>,
    shared: &Mutex<SharedState>,
    sink: &RemoteEventSink,
) {
    if let Ok(mut state) = shared.lock() {
        state.runtime.action_error = result
            .as_ref()
            .err()
            .map(|error| format!("遥控器动作未完成：{error}"));
    }
    let _ = sink(RemoteEvent::Changed);
}

fn tick_actions(
    buttons: &mut ButtonActionCoordinator,
    shared: &Mutex<SharedState>,
    sink: &RemoteEventSink,
    now_ms: u64,
    stopped: bool,
    connection_status: &mut impl FnMut() -> Result<bool, String>,
    dispatch: &mut impl FnMut(RemoteAction) -> Result<(), String>,
) {
    let connected = if stopped {
        false
    } else if buttons.has_due_action(now_ms) {
        match connection_status() {
            Ok(true) => true,
            result => {
                if let Ok(mut state) = shared.lock() {
                    state.runtime.action_error = Some(match result {
                        Err(error) => format!("无法确认遥控器连接，已取消本次长按动作：{error}"),
                        _ => "遥控器已断开，已取消本次长按动作。".to_owned(),
                    });
                }
                false
            }
        }
    } else {
        true
    };
    match buttons.tick(now_ms, connected, dispatch) {
        Ok(true) | Err(_) => publish(buttons, shared, sink),
        _ => {}
    }
}

fn publish(buttons: &ButtonActionCoordinator, shared: &Mutex<SharedState>, sink: &RemoteEventSink) {
    if let Ok(mut state) = shared.lock() {
        state.runtime.shutdown_state = buttons.shutdown_state;
    }
    let _ = sink(RemoteEvent::Changed);
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::super::RemoteVoiceService;
    use super::*;
    use crate::infrastructure::{keyboard_hook::KeyboardHookBroker, storage::StorageService};

    #[test]
    fn repeat_ticks_check_connection_only_when_due_and_release_or_failure_cancels_future_ticks() {
        let directory = tempfile::tempdir().unwrap();
        let storage = Arc::new(StorageService::initialize(directory.path()).unwrap());
        let service = RemoteVoiceService::new(storage, KeyboardHookBroker::default());
        let mut settings = service.snapshot().unwrap().settings;
        settings.enabled = true;
        settings
            .button_mappings
            .iter_mut()
            .find(|mapping| mapping.button == "back")
            .unwrap()
            .action = RemoteAction::Backspace;
        let sink: RemoteEventSink = Arc::new(|event| {
            assert!(matches!(event, RemoteEvent::Changed));
            Ok(())
        });
        let mut buttons = ButtonActionCoordinator::new(&settings);
        let mut dispatches = 0;
        buttons
            .edge("back", true, None, 0, &mut |_| {
                dispatches += 1;
                Ok(())
            })
            .unwrap();
        tick_actions(
            &mut buttons,
            &service.shared,
            &sink,
            399,
            false,
            &mut || panic!("initial delay must not poll connection"),
            &mut |_| panic!("initial delay must not repeat"),
        );
        let mut checks = 0;
        tick_actions(
            &mut buttons,
            &service.shared,
            &sink,
            400,
            false,
            &mut || {
                checks += 1;
                Ok(true)
            },
            &mut |_| {
                dispatches += 1;
                Ok(())
            },
        );
        assert_eq!(checks, 1);
        assert_eq!(dispatches, 2);
        buttons
            .edge("back", false, None, 479, &mut |_| Ok(()))
            .unwrap();
        tick_actions(
            &mut buttons,
            &service.shared,
            &sink,
            480,
            false,
            &mut || panic!("queued release must prevent connection query"),
            &mut |_| panic!("released hold must not repeat"),
        );

        for stopped in [false, true] {
            for status in [Err("status unavailable".to_owned()), Ok(false)] {
                let mut buttons = ButtonActionCoordinator::new(&settings);
                buttons
                    .edge("back", true, None, 0, &mut |_| Ok(()))
                    .unwrap();
                tick_actions(
                    &mut buttons,
                    &service.shared,
                    &sink,
                    400,
                    stopped,
                    &mut || {
                        assert!(!stopped);
                        status.clone()
                    },
                    &mut |_| panic!("unconnected or stopped hold must not repeat"),
                );
                assert_eq!(buttons.shutdown_state, "idle");
                assert!(!buttons.has_due_action(10_000));
                tick_actions(
                    &mut buttons,
                    &service.shared,
                    &sink,
                    10_000,
                    false,
                    &mut || panic!("cancelled hold must not resume polling"),
                    &mut |_| panic!("cancelled hold must not resume"),
                );
                if !stopped {
                    assert!(service
                        .snapshot()
                        .unwrap()
                        .runtime
                        .action_error
                        .unwrap()
                        .contains("长按动作"));
                }
            }
        }
    }

    #[test]
    fn first_raw_move_press_requires_report_channel_even_with_unchanged_settings() {
        let directory = tempfile::tempdir().unwrap();
        let storage = Arc::new(StorageService::initialize(directory.path()).unwrap());
        let service = RemoteVoiceService::new(storage, KeyboardHookBroker::default());
        {
            let mut state = service.shared.lock().unwrap();
            state.settings.enabled = true;
            state
                .settings
                .button_mappings
                .iter_mut()
                .find(|mapping| mapping.button == "tv")
                .unwrap()
                .action = RemoteAction::WindowMoveHold;
        }
        let (sender, receiver) = mpsc::channel();
        sender
            .send(ButtonInput::Edge {
                source: ButtonInputSource::RawInput,
                button: "tv",
                pressed: true,
                native_action: None,
            })
            .unwrap();
        drop(sender);
        run_with_picker(
            Arc::clone(&service.shared),
            Arc::new(AtomicBool::new(false)),
            Arc::new(|event| {
                assert!(matches!(event, RemoteEvent::Changed));
                Ok(())
            }),
            receiver,
            || Ok(true),
            || false,
            |_| unreachable!(),
        );
        assert!(service
            .snapshot()
            .unwrap()
            .runtime
            .action_error
            .unwrap()
            .contains("完整按键支持"));
    }

    #[test]
    fn picker_worker_selects_confirms_or_cancels_then_restores_saved_bindings() {
        for close_button in [Some("ok"), Some("back"), None] {
            let directory = tempfile::tempdir().unwrap();
            let storage = Arc::new(StorageService::initialize(directory.path()).unwrap());
            let service = RemoteVoiceService::new(storage, KeyboardHookBroker::default());
            {
                let mut state = service.shared.lock().unwrap();
                state.settings.enabled = true;
                state.settings.voice_enabled = false;
                for (button, action) in [
                    ("tv", RemoteAction::SwitchWindow),
                    ("back", RemoteAction::Backspace),
                    ("right", RemoteAction::ArrowRight),
                    ("left", RemoteAction::ArrowLeft),
                    ("up", RemoteAction::ArrowUp),
                    ("down", RemoteAction::ArrowDown),
                    ("ok", RemoteAction::Enter),
                    ("volume_up", RemoteAction::VolumeUp),
                ] {
                    state
                        .settings
                        .button_mappings
                        .iter_mut()
                        .find(|mapping| mapping.button == button)
                        .unwrap()
                        .action = action;
                }
            }
            let visible = Arc::new(AtomicBool::new(false));
            let action_visible = Arc::clone(&visible);
            let (events, received) = mpsc::channel::<Result<RemoteAction, u16>>();
            let action_events = events.clone();
            let sink: RemoteEventSink = Arc::new(move |event| {
                if let RemoteEvent::Action(action) = event {
                    if action == RemoteAction::SwitchWindow {
                        action_visible.store(true, Ordering::Release);
                    }
                    action_events.send(Ok(action)).unwrap();
                }
                Ok(())
            });
            let stop = Arc::new(AtomicBool::new(false));
            let thread_stop = Arc::clone(&stop);
            let shared = Arc::clone(&service.shared);
            let check_visible = Arc::clone(&visible);
            let key_visible = Arc::clone(&visible);
            let (sender, receiver) = mpsc::channel();
            let thread = std::thread::spawn(move || {
                run_with_picker(
                    shared,
                    thread_stop,
                    sink,
                    receiver,
                    || Ok(true),
                    || check_visible.load(Ordering::Acquire),
                    |key| {
                        if matches!(key, 0x0d | 0x1b) {
                            key_visible.store(false, Ordering::Release);
                        }
                        events.send(Err(key)).unwrap();
                        Ok(())
                    },
                )
            });
            let report =
                |keys: Vec<&'static str>| sender.send(ButtonInput::ReportSnapshot(keys)).unwrap();
            sender.send(ButtonInput::ReportChannel(true)).unwrap();
            report(vec!["tv"]);
            assert_eq!(
                received.recv_timeout(Duration::from_secs(1)).unwrap(),
                Ok(RemoteAction::SwitchWindow)
            );
            report(vec![]);
            report(vec!["right"]);
            assert_eq!(
                received.recv_timeout(Duration::from_secs(1)).unwrap(),
                Err(0x27)
            );
            report(vec![]);
            report(vec!["volume_up"]);
            for _ in 0..2 {
                assert_eq!(
                    received.recv_timeout(Duration::from_secs(2)).unwrap(),
                    Ok(RemoteAction::VolumeUp)
                );
            }
            report(vec![]);
            if let Some(button) = close_button {
                report(vec![button]);
                assert_eq!(
                    received.recv_timeout(Duration::from_secs(1)).unwrap(),
                    Err(if button == "ok" { 0x0d } else { 0x1b })
                );
                report(vec![button]);
                report(vec![]);
            } else {
                visible.store(false, Ordering::Release);
            }
            report(vec!["back"]);
            assert_eq!(
                received.recv_timeout(Duration::from_secs(1)).unwrap(),
                Ok(RemoteAction::Backspace)
            );
            report(vec![]);
            for (button, action) in [
                ("right", RemoteAction::ArrowRight),
                ("left", RemoteAction::ArrowLeft),
                ("up", RemoteAction::ArrowUp),
                ("down", RemoteAction::ArrowDown),
                ("ok", RemoteAction::Enter),
            ] {
                report(vec![button]);
                assert_eq!(
                    received.recv_timeout(Duration::from_secs(1)).unwrap(),
                    Ok(action)
                );
                report(vec![button]);
                report(vec![]);
            }
            stop.store(true, Ordering::Release);
            thread.join().unwrap();
            assert!(received.try_iter().next().is_none());
        }
    }

    #[test]
    fn report_hold_without_input_repeats_uses_worker_timer_and_stops_with_worker() {
        use std::sync::atomic::AtomicUsize;
        let directory = tempfile::tempdir().unwrap();
        let storage = Arc::new(StorageService::initialize(directory.path()).unwrap());
        let service = RemoteVoiceService::new(storage, KeyboardHookBroker::default());
        {
            let mut state = service.shared.lock().unwrap();
            state.settings.enabled = true;
            state.settings.voice_enabled = false;
            state
                .settings
                .button_mappings
                .iter_mut()
                .find(|mapping| mapping.button == "back")
                .unwrap()
                .action = RemoteAction::Backspace;
        }
        let (action_sender, actions) = mpsc::channel();
        let sink: RemoteEventSink = Arc::new(move |event| {
            if let RemoteEvent::Action(action) = event {
                assert_eq!(action, RemoteAction::Backspace);
                action_sender.send(()).unwrap();
            }
            Ok(())
        });
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let shared = Arc::clone(&service.shared);
        let checks = Arc::new(AtomicUsize::new(0));
        let thread_checks = Arc::clone(&checks);
        let (sender, receiver) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            run(shared, thread_stop, sink, receiver, || {
                thread_checks.fetch_add(1, Ordering::Relaxed);
                Ok(true)
            })
        });
        sender.send(ButtonInput::ReportChannel(true)).unwrap();
        sender
            .send(ButtonInput::ReportSnapshot(vec!["back"]))
            .unwrap();
        let initial = actions.recv_timeout(Duration::from_secs(1));
        let repeated = actions.recv_timeout(Duration::from_secs(2));
        stop.store(true, Ordering::Release);
        thread.join().unwrap();
        initial.unwrap();
        repeated.unwrap();
        assert!(checks.load(Ordering::Relaxed) >= 1);
        assert_eq!(service.snapshot().unwrap().runtime.shutdown_state, "idle");
    }

    #[test]
    fn source_union_keeps_a_hold_until_both_sources_release_and_restarts_without_stale_state() {
        use ButtonInputSource::{RawInput, VendorHook};

        for first in [RawInput, VendorHook] {
            let second = if first == RawInput {
                VendorHook
            } else {
                RawInput
            };
            let mut merger = ButtonInputMerger::default();
            assert!(merger.edge(first, "volume_up", true));
            assert!(!merger.edge(second, "volume_up", true));
            assert!(!merger.edge(first, "volume_up", true));
            assert!(!merger.edge(first, "volume_up", false));
            assert!(!merger.edge(second, "volume_up", true));
            assert!(merger.edge(second, "volume_up", false));
            assert!(!merger.edge(first, "volume_up", false));
            assert!(merger.edge(second, "volume_up", true));
            assert!(merger.edge(second, "volume_up", false));
            assert!(merger.edge(VendorHook, "back", true));
            drop(merger);
            assert!(ButtonInputMerger::default().edge(VendorHook, "back", true));
        }
    }

    #[test]
    fn native_report_is_the_only_mapping_source_and_switching_waits_for_release() {
        use ButtonInputSource::{RawInput, ReportCapture, VendorHook};
        let mut merger = ButtonInputMerger::default();
        assert!(merger.edge(RawInput, "volume_up", true));
        assert!(!merger.edge(VendorHook, "volume_up", true));
        assert!(merger.set_report_channel(true));
        assert!(!merger.edge(RawInput, "volume_up", true));
        assert!(merger.report_snapshot(vec!["volume_up"]).is_empty());
        assert!(!merger.edge(RawInput, "volume_up", false));
        assert!(!merger.edge(VendorHook, "volume_up", false));
        assert!(merger.report_snapshot(Vec::new()).is_empty());
        assert_eq!(
            merger.report_snapshot(vec!["volume_up"]),
            vec![("volume_up", true, None)]
        );
        assert!(!merger.edge(RawInput, "volume_up", true));
        assert!(!merger.edge(VendorHook, "volume_up", true));
        assert!(merger.set_report_channel(false));
        assert!(!merger.edge(RawInput, "volume_up", true));
        assert!(!merger.edge(RawInput, "volume_up", false));
        assert!(!merger.edge(VendorHook, "volume_up", false));
        assert!(merger.edge(RawInput, "volume_up", true));
        assert!(merger.edge(RawInput, "volume_up", false));
        assert!(!merger.edge(ReportCapture, "volume_up", true));
    }

    #[test]
    fn worker_routes_hook_only_and_both_source_orders_once_per_short_hold_without_system_side_effects(
    ) {
        use ButtonInputSource::{RawInput, VendorHook};

        let mut scenarios = vec![vec![
            (VendorHook, true),
            (VendorHook, true),
            (VendorHook, false),
            (VendorHook, true),
            (VendorHook, false),
        ]];
        for first in [RawInput, VendorHook] {
            let second = if first == RawInput {
                VendorHook
            } else {
                RawInput
            };
            for released_first in [first, second] {
                let released_last = if released_first == RawInput {
                    VendorHook
                } else {
                    RawInput
                };
                scenarios.push(vec![
                    (first, true),
                    (second, true),
                    (first, true),
                    (released_first, false),
                    (released_last, true),
                    (released_last, false),
                    (VendorHook, true),
                    (VendorHook, false),
                ]);
            }
        }
        for scenario in scenarios {
            let directory = tempfile::tempdir().unwrap();
            let storage = Arc::new(StorageService::initialize(directory.path()).unwrap());
            let service = RemoteVoiceService::new(storage, KeyboardHookBroker::default());
            {
                let mut state = service.shared.lock().unwrap();
                state.settings.enabled = true;
                state.settings.voice_enabled = false;
                state
                    .settings
                    .button_mappings
                    .iter_mut()
                    .find(|mapping| mapping.button == "volume_up")
                    .unwrap()
                    .action = RemoteAction::VolumeUp;
                state.runtime.last_error = Some("ATVV unavailable".to_owned());
            }
            let actions = Arc::new(Mutex::new(Vec::new()));
            let recorded = Arc::clone(&actions);
            let sink: RemoteEventSink = Arc::new(move |event| {
                if let RemoteEvent::Action(action) = event {
                    recorded.lock().unwrap().push(action);
                }
                Ok(())
            });
            let (sender, receiver) = mpsc::channel();
            for (source, pressed) in scenario {
                sender
                    .send(ButtonInput::Edge {
                        source,
                        button: "volume_up",
                        pressed,
                        native_action: None,
                    })
                    .unwrap();
            }
            drop(sender);
            run(
                Arc::clone(&service.shared),
                Arc::new(AtomicBool::new(false)),
                Arc::clone(&sink),
                receiver,
                || panic!("volume cannot query connection or hardware"),
            );
            assert_eq!(*actions.lock().unwrap(), vec![RemoteAction::VolumeUp; 2]);
            let snapshot = service.snapshot().unwrap();
            assert_eq!(snapshot.runtime.last_button.as_deref(), Some("volume_up"));
            assert_eq!(
                snapshot.runtime.last_error.as_deref(),
                Some("ATVV unavailable")
            );
            assert!(snapshot.runtime.action_error.is_none());

            // A stopped worker ignores queued edges; a fresh worker has no inherited hold.
            for stopped in [true, false] {
                let (sender, receiver) = mpsc::channel();
                sender
                    .send(ButtonInput::Edge {
                        source: VendorHook,
                        button: "volume_up",
                        pressed: true,
                        native_action: None,
                    })
                    .unwrap();
                drop(sender);
                run(
                    Arc::clone(&service.shared),
                    Arc::new(AtomicBool::new(stopped)),
                    Arc::clone(&sink),
                    receiver,
                    || panic!("volume cannot query connection or hardware"),
                );
                assert_eq!(actions.lock().unwrap().len(), if stopped { 2 } else { 3 });
            }
        }
    }

    #[test]
    fn shutdown_unknown_or_disconnected_status_cancels_and_release_is_processed_before_due_check() {
        let directory = tempfile::tempdir().unwrap();
        let storage = Arc::new(StorageService::initialize(directory.path()).unwrap());
        let service = RemoteVoiceService::new(storage, KeyboardHookBroker::default());
        let mut settings = service.snapshot().unwrap().settings;
        settings.enabled = true;
        settings
            .button_mappings
            .iter_mut()
            .find(|mapping| mapping.button == "menu")
            .unwrap()
            .action = RemoteAction::ShutdownHold;
        let sink: RemoteEventSink = Arc::new(|event| {
            assert!(matches!(event, RemoteEvent::Changed));
            Ok(())
        });
        for status in [Err("WinRT unavailable".to_owned()), Ok(false)] {
            let mut buttons = ButtonActionCoordinator::new(&settings);
            buttons
                .edge("menu", true, None, 0, &mut |_| panic!("not due"))
                .unwrap();
            tick_actions(
                &mut buttons,
                &service.shared,
                &sink,
                3000,
                false,
                &mut || status.clone(),
                &mut |_| panic!("shutdown must not execute"),
            );
            assert_eq!(buttons.shutdown_state, "cancelled");
            assert!(service
                .shared
                .lock()
                .unwrap()
                .runtime
                .action_error
                .as_ref()
                .unwrap()
                .contains("取消本次长按动作"));
        }
        let previous_error = service.shared.lock().unwrap().runtime.action_error.clone();
        let mut buttons = ButtonActionCoordinator::new(&settings);
        buttons
            .edge("menu", true, None, 0, &mut |_| panic!("not due"))
            .unwrap();
        buttons
            .edge("menu", false, None, 2999, &mut |_| panic!("released"))
            .unwrap();
        tick_actions(
            &mut buttons,
            &service.shared,
            &sink,
            3000,
            false,
            &mut || panic!("released hold cannot query connection or execute"),
            &mut |_| panic!("shutdown must not execute"),
        );
        assert_eq!(
            service.shared.lock().unwrap().runtime.action_error,
            previous_error
        );
    }

    #[test]
    fn reconnect_while_button_remains_held_blocks_duplicate_press_until_real_release() {
        let mut merger = ButtonInputMerger::default();
        assert!(merger.set_report_channel(true));
        assert_eq!(
            merger.report_snapshot(vec!["menu"]),
            vec![("menu", true, None)]
        );

        // Disconnect closes the report channel while "menu" is still held.
        assert!(merger.set_report_channel(false));
        assert!(merger.set_report_channel(true));
        // Still-held key reported after reconnect must NOT re-trigger a press.
        assert!(merger.report_snapshot(vec!["menu"]).is_empty());
        // Only after a real empty snapshot (release) can a new press fire.
        assert!(merger.report_snapshot(Vec::new()).is_empty());
        assert_eq!(
            merger.report_snapshot(vec!["menu"]),
            vec![("menu", true, None)]
        );
    }
}

export type RemoteButton =
  | "back" | "ok" | "tv" | "home" | "right" | "left" | "down" | "up"
  | "menu" | "power" | "volume_mute" | "volume_up" | "volume_down";

export type RemoteAction =
  | "native"
  | "none" | "clipboard_panel" | "screenshot" | "pin_image" | "qr_convert" | "tool_menu"
  | "volume_up" | "volume_down" | "volume_mute" | "show_desktop" | "screen_off" | "shutdown_hold" | "backspace" | "switch_window"
  | "enter" | "arrow_up" | "arrow_down" | "arrow_left" | "arrow_right" | "window_move_hold";

export type RemoteVoiceSettings = {
  enabled: boolean;
  voiceEnabled: boolean;
  enhancedButtonsEnabled?: boolean;
  deviceId: string | null;
  audioOutputId: string | null;
  gainDb: number;
  shutdownHoldSeconds: number;
  buttonMappings: { button: RemoteButton; action: RemoteAction }[];
};

export type RemoteVoiceAudioCapture = {
  state: "idle" | "armed" | "recording" | "ready";
  sampleCount: number;
  sampleRate: 16000;
  maxSeconds: 60;
  endReason: null | "released" | "limit" | "interrupted";
  savedPath: string | null;
};

export type RemoteVoiceReportCapture = {
  state: "disabled" | "starting" | "listening" | "observed" | "error";
  error: string | null;
  hostPid: number | null;
  observedButtons: (RemoteButton | "voice")[];
  reportCount: number;
  componentLoaded: boolean;
  backend?: "native_rust" | null;
  captureMode?: "exclusive" | "selective" | null;
  suppressedReportCount?: number;
};

export type RemoteVoiceSnapshot = {
  settings: RemoteVoiceSettings;
  devices: { id: string; name: string; address: string }[];
  audioOutputs: { id: string; name: string; isVirtualCable: boolean }[];
  audioCapture?: RemoteVoiceAudioCapture;
  reportCapture?: RemoteVoiceReportCapture;
  runtime: {
    connectionState: "disabled" | "disconnected" | "connecting" | "connected" | "listening" | "error";
    voiceState: "idle" | "receiving";
    deviceName: string | null;
    lastError: string | null;
    actionError?: string | null;
    inputState?: "idle" | "waiting" | "observed" | "unconfirmed";
    audioSamples: number;
    lastButton: string | null;
    shutdownState: "idle" | "holding" | "cancelled" | "triggered";
    windowMoveState?: "idle" | "choosing";
  };
  voiceShortcut: string;
  buttons: { id: RemoteButton; label: string }[];
  actions: { id: RemoteAction; label: string }[];
  audioRouteMessage: string;
};

export function remoteButtonLabel(button: string, buttons: RemoteVoiceSnapshot["buttons"]): string {
  return button === "voice" ? "语音" : buttons.find((item) => item.id === button)?.label ?? button;
}

export function fullButtonsDisabledReason(snapshot: RemoteVoiceSnapshot | null): string | null {
  if (!snapshot?.reportCapture) return "当前完整按键支持组件不可用。";
  if (!snapshot.settings.enabled) return "先启用遥控器，再配置完整按键支持。";
  if (!snapshot.settings.deviceId) return "先选择遥控器，再配置完整按键支持。";
  return null;
}

export function audioCaptureArmDisabledReason(snapshot: RemoteVoiceSnapshot | null): string | null {
  if (!snapshot?.audioCapture) return "当前音频留样功能不可用。";
  if (!snapshot.settings.enabled) return "先启用遥控器，再录制下一段音频。";
  if (!snapshot.settings.voiceEnabled) return "先启用语音输入，再录制下一段音频。";
  if (snapshot.runtime.connectionState !== "connected") return "语音连接就绪后才能录制下一段音频。";
  if (snapshot.audioCapture.state === "armed") return "已准备好，请按住语音键录制下一段。";
  if (snapshot.audioCapture.state === "recording") return "正在录制，松开语音键结束本段。";
  if (snapshot.runtime.voiceState === "receiving") return "请先松开语音键，当前语音结束后再录制下一段。";
  return null;
}

export function isRemoteActionAvailable(button: RemoteButton, action: RemoteAction): boolean {
  if (button === "power" && action === "shutdown_hold") return false;
  const nativeVolume = ["volume_up", "volume_down", "volume_mute"].includes(button);
  const volumeAction = ["volume_up", "volume_down", "volume_mute"].includes(action);
  return !nativeVolume || !volumeAction || button === action;
}

export function remoteVoiceStatusLabel(snapshot: RemoteVoiceSnapshot | null): string {
  if (!snapshot) return "—";
  const { settings, runtime } = snapshot;
  if (!settings.enabled || !settings.voiceEnabled) return "已停用";
  if (runtime.lastError) return "未完成";
  if (runtime.inputState === "waiting") return "等待输入法响应";
  if (runtime.inputState === "observed") return "已观察输入法响应";
  if (runtime.inputState === "unconfirmed") return "未确认输入法响应";
  if (runtime.audioSamples > 0) return "已收到遥控器音频";
  if (runtime.voiceState === "receiving") return "等待遥控器音频";
  return runtime.connectionState === "connected" ? "等待语音键" : "等待连接";
}

export function remoteVoiceErrorMessage(error: unknown): string {
  if (typeof error === "string" && error.trim()) return error;
  if (error instanceof Error && error.message) return error.message;
  if (error && typeof error === "object" && "message" in error && typeof error.message === "string") {
    return error.message;
  }
  return "遥控器服务暂时不可用，请重试。";
}

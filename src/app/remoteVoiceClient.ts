import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { RemoteVoiceSettings, RemoteVoiceSnapshot } from "./remoteVoiceModel";

export const remoteVoiceClient = {
  load: () => invoke<RemoteVoiceSnapshot>("get_remote_voice_snapshot"),
  refreshDevices: () => invoke<RemoteVoiceSnapshot>("refresh_remote_voice_devices"),
  updateSettings: (input: RemoteVoiceSettings) => invoke<RemoteVoiceSnapshot>("update_remote_voice_settings", { input }),
  connect: () => invoke<RemoteVoiceSnapshot>("connect_remote_voice"),
  disconnect: () => invoke<RemoteVoiceSnapshot>("disconnect_remote_voice"),
  armAudioCapture: () => invoke<RemoteVoiceSnapshot>("arm_remote_voice_audio_capture"),
  cancelAudioCapture: () => invoke<RemoteVoiceSnapshot>("cancel_remote_voice_audio_capture"),
  saveAudioCapture: () => invoke<RemoteVoiceSnapshot>("save_remote_voice_audio_capture"),
  subscribe: (listener: () => void) => listen("remote-voice://changed", listener)
};

export type RemoteVoiceClient = typeof remoteVoiceClient;

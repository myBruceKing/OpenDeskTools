import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: mocks.listen }));
import { remoteVoiceClient } from "../../src/app/remoteVoiceClient";

beforeEach(() => { mocks.invoke.mockReset(); mocks.listen.mockReset(); });

describe("remoteVoiceClient IPC", () => {
  it("uses the native commands and sends the complete settings in input", async () => {
    const input = {
      enabled: true, voiceEnabled: true, enhancedButtonsEnabled: true, deviceId: "remote-1", audioOutputId: "cable-1", gainDb: 6, shutdownHoldSeconds: 3,
      buttonMappings: [{ button: "ok" as const, action: "screenshot" as const }]
    };
    await remoteVoiceClient.load();
    await remoteVoiceClient.refreshDevices();
    await remoteVoiceClient.updateSettings(input);
    await remoteVoiceClient.connect();
    await remoteVoiceClient.disconnect();
    expect(mocks.invoke.mock.calls).toEqual([
      ["get_remote_voice_snapshot"], ["refresh_remote_voice_devices"],
      ["update_remote_voice_settings", { input }], ["connect_remote_voice"], ["disconnect_remote_voice"]
    ]);
  });

  it("subscribes to the native change event and returns its cleanup", async () => {
    const listener = vi.fn(); const cleanup = vi.fn();
    mocks.listen.mockResolvedValue(cleanup);
    expect(await remoteVoiceClient.subscribe(listener)).toBe(cleanup);
    expect(mocks.listen).toHaveBeenCalledWith("remote-voice://changed", listener);
  });

  it("routes audio capture actions to their native commands and returns the backend snapshot unchanged", async () => {
    const result = { audioCapture: { state: "ready", sampleCount: 32000, sampleRate: 16000, maxSeconds: 60, endReason: "released", savedPath: null } };
    mocks.invoke.mockResolvedValue(result);
    expect(await remoteVoiceClient.armAudioCapture()).toBe(result);
    expect(await remoteVoiceClient.cancelAudioCapture()).toBe(result);
    expect(await remoteVoiceClient.saveAudioCapture()).toBe(result);
    expect(mocks.invoke.mock.calls).toEqual([
      ["arm_remote_voice_audio_capture"], ["cancel_remote_voice_audio_capture"], ["save_remote_voice_audio_capture"]
    ]);
  });
});

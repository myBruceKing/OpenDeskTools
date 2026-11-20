import { describe, expect, it, vi } from "vitest";
import type { RemoteVoiceClient } from "../../src/app/remoteVoiceClient";
import { RemoteVoiceController } from "../../src/app/remoteVoiceController";
import type { RemoteVoiceSnapshot } from "../../src/app/remoteVoiceModel";

const snapshot = (): RemoteVoiceSnapshot => ({
  settings: {
    enabled: false, voiceEnabled: true, deviceId: null, audioOutputId: null, gainDb: 0, shutdownHoldSeconds: 3,
    buttonMappings: [{ button: "ok", action: "none" }]
  },
  devices: [{ id: "remote-1", name: "RC001", address: "11:22:33:44:55:66" }],
  audioOutputs: [{ id: "cable-1", name: "CABLE Input", isVirtualCable: true }],
  audioCapture: { state: "idle", sampleCount: 0, sampleRate: 16000, maxSeconds: 60, endReason: null, savedPath: null },
  runtime: {
    connectionState: "disabled", voiceState: "idle", deviceName: null, lastError: null,
    audioSamples: 0, lastButton: null, shutdownState: "idle"
  },
  voiceShortcut: "Ctrl+Win", buttons: [{ id: "ok", label: "确定" }],
  actions: [{ id: "none", label: "不附加动作" }, { id: "screenshot", label: "区域截图" }],
  audioRouteMessage: "请选择虚拟音频输出，并在微信输入法中选择配对的录音端。"
});

function fixture() {
  let listener = () => {};
  const unlisten = vi.fn();
  const client = {
    load: vi.fn().mockResolvedValue(snapshot()),
    refreshDevices: vi.fn().mockResolvedValue(snapshot()),
    updateSettings: vi.fn().mockResolvedValue(snapshot()),
    connect: vi.fn().mockResolvedValue(snapshot()),
    disconnect: vi.fn().mockResolvedValue(snapshot()),
    armAudioCapture: vi.fn().mockResolvedValue(snapshot()),
    cancelAudioCapture: vi.fn().mockResolvedValue(snapshot()),
    saveAudioCapture: vi.fn().mockResolvedValue(snapshot()),
    subscribe: vi.fn().mockImplementation(async (next: () => void) => { listener = next; return unlisten; })
  } satisfies RemoteVoiceClient;
  const controller = new RemoteVoiceController(client);
  return { controller, client, emit: () => listener(), unlisten };
}

const settle = async () => { for (let index = 0; index < 4; index += 1) await Promise.resolve(); };

describe("RemoteVoiceController", () => {
  it("keeps mutations disabled until a real snapshot is available and retries a failed read", async () => {
    const { controller, client } = fixture();
    client.refreshDevices.mockRejectedValue("读取失败");
    controller.start();
    await controller.updateSettings({ enabled: true });
    expect(client.updateSettings).not.toHaveBeenCalled();
    await settle();
    expect(controller.getSnapshot()).toMatchObject({ status: "error", snapshot: null, error: "读取失败" });
    expect(client.refreshDevices).toHaveBeenCalledOnce();
    client.refreshDevices.mockResolvedValue(snapshot());
    await controller.reload();
    expect(controller.getSnapshot()).toMatchObject({ status: "ready", error: null });
    controller.stop();
  });

  it("applies the persisted settings returned by the backend and preserves settings on failure", async () => {
    const { controller, client } = fixture();
    controller.start(); await settle();
    const enabled = snapshot(); enabled.settings.enabled = true;
    client.updateSettings.mockResolvedValue(enabled);
    await controller.updateSettings({ enabled: true });
    expect(client.updateSettings).toHaveBeenCalledWith({ ...snapshot().settings, enabled: true });
    expect(controller.getSnapshot().snapshot?.settings.enabled).toBe(true);
    client.updateSettings.mockRejectedValue(new Error("无法保存"));
    await controller.updateSettings({ enabled: false });
    expect(controller.getSnapshot().snapshot?.settings.enabled).toBe(true);
    expect(controller.getSnapshot().error).toBe("无法保存");
    controller.stop();
  });

  it("rejects an older status response after a settings operation starts", async () => {
    const { controller, client, emit } = fixture();
    controller.start(); await settle();
    let resolveOld!: (value: RemoteVoiceSnapshot) => void;
    client.load.mockImplementationOnce(() => new Promise((resolve) => { resolveOld = resolve; }));
    emit();
    const enabled = snapshot(); enabled.settings.enabled = true;
    client.updateSettings.mockResolvedValue(enabled);
    await controller.updateSettings({ enabled: true });
    resolveOld(snapshot()); await settle();
    expect(controller.getSnapshot().snapshot?.settings.enabled).toBe(true);
    controller.stop();
  });

  it("enumerates devices on first entry and reads cached snapshots for change signals", async () => {
    const { controller, client, emit } = fixture();
    controller.start(); await settle();
    expect(client.refreshDevices).toHaveBeenCalledOnce();
    expect(controller.getSnapshot().snapshot?.devices[0].name).toBe("RC001");
    const reads = client.load.mock.calls.length;
    emit(); await settle();
    expect(client.load.mock.calls.length).toBe(reads + 1);
    expect(client.refreshDevices).toHaveBeenCalledOnce();
    controller.stop();
  });

  it("coalesces signals during a pending operation and blocks a second operation", async () => {
    const { controller, client, emit } = fixture();
    controller.start(); await settle();
    let resolveConnect!: (value: RemoteVoiceSnapshot) => void;
    client.connect.mockImplementationOnce(() => new Promise((resolve) => { resolveConnect = resolve; }));
    const pending = controller.connect();
    emit(); emit(); emit();
    await controller.disconnect();
    expect(client.disconnect).not.toHaveBeenCalled();
    const loads = client.load.mock.calls.length;
    resolveConnect(snapshot()); await pending; await settle();
    expect(client.load.mock.calls.length).toBe(loads + 1);
    expect(controller.getSnapshot().pending).toBeNull();
    controller.stop();
  });

  it("keeps one status read in flight and coalesces a burst into one follow-up", async () => {
    const { controller, client, emit } = fixture();
    controller.start(); await settle();
    client.load.mockClear();
    let resolveRead!: (value: RemoteVoiceSnapshot) => void;
    client.load.mockImplementationOnce(() => new Promise((resolve) => { resolveRead = resolve; }));
    emit();
    for (let index = 0; index < 30; index += 1) emit();
    expect(client.load).toHaveBeenCalledOnce();
    const latest = snapshot(); latest.runtime.lastButton = "volume_up";
    client.load.mockResolvedValue(latest);
    resolveRead(snapshot()); await settle();
    expect(client.load).toHaveBeenCalledTimes(2);
    expect(controller.getSnapshot().snapshot?.runtime.lastButton).toBe("volume_up");
    controller.stop();
  });

  it("drains a queued refresh after a read failure and does not retry without another signal", async () => {
    const { controller, client, emit } = fixture();
    controller.start(); await settle();
    client.load.mockClear();
    let rejectRead!: (error: unknown) => void;
    client.load.mockImplementationOnce(() => new Promise((_, reject) => { rejectRead = reject; }));
    emit(); emit(); emit();
    expect(client.load).toHaveBeenCalledOnce();
    const latest = snapshot(); latest.runtime.lastButton = "back";
    client.load.mockResolvedValue(latest);
    rejectRead("状态读取失败"); await settle();
    expect(client.load).toHaveBeenCalledTimes(2);
    expect(controller.getSnapshot()).toMatchObject({ status: "ready", error: null });
    expect(controller.getSnapshot().snapshot?.runtime.lastButton).toBe("back");
    client.load.mockRejectedValue("仍然失败");
    emit(); await settle();
    expect(client.load).toHaveBeenCalledTimes(3);
    expect(controller.getSnapshot()).toMatchObject({ status: "error", error: "仍然失败" });
    controller.stop();
  });

  it("does not let an old page read release the new page's in-flight gate", async () => {
    const { controller, client, emit } = fixture();
    controller.start(); await settle();
    let resolveOld!: (value: RemoteVoiceSnapshot) => void;
    client.load.mockImplementationOnce(() => new Promise((resolve) => { resolveOld = resolve; }));
    emit();
    controller.stop(); controller.start(); await settle();
    client.load.mockClear();
    let resolveCurrent!: (value: RemoteVoiceSnapshot) => void;
    client.load.mockImplementationOnce(() => new Promise((resolve) => { resolveCurrent = resolve; }));
    emit();
    const old = snapshot(); old.settings.gainDb = 20;
    resolveOld(old); await settle();
    emit(); emit();
    expect(client.load).toHaveBeenCalledOnce();
    resolveCurrent(snapshot()); await settle();
    expect(client.load).toHaveBeenCalledTimes(2);
    expect(controller.getSnapshot().snapshot?.settings.gainDb).toBe(0);
    controller.stop();
  });

  it("cleans late subscriptions and ignores responses from a previous page session", async () => {
    const { controller, client, unlisten } = fixture();
    let resolveOld!: (value: RemoteVoiceSnapshot) => void;
    let resolveSubscription!: (value: () => void) => void;
    client.refreshDevices.mockImplementationOnce(() => new Promise((resolve) => { resolveOld = resolve; }));
    client.subscribe.mockImplementationOnce(() => new Promise((resolve) => { resolveSubscription = resolve; }));
    controller.start(); controller.stop(); controller.start(); await settle();
    const old = snapshot(); old.settings.gainDb = 20;
    resolveOld(old); resolveSubscription(unlisten); await settle();
    expect(controller.getSnapshot().snapshot?.settings.gainDb).toBe(0);
    expect(unlisten).toHaveBeenCalledOnce();
    controller.stop();
  });

  it("serializes audio arming with every other operation and cancels through the same pending gate", async () => {
    const { controller, client } = fixture();
    controller.start(); await settle();
    let resolveArm!: (value: RemoteVoiceSnapshot) => void;
    client.armAudioCapture.mockImplementationOnce(() => new Promise((resolve) => { resolveArm = resolve; }));
    const pending = controller.armAudioCapture();
    expect(controller.getSnapshot().pending).toBe("audioArm");
    await controller.saveAudioCapture(); await controller.cancelAudioCapture(); await controller.disconnect();
    expect(client.saveAudioCapture).not.toHaveBeenCalled(); expect(client.cancelAudioCapture).not.toHaveBeenCalled();
    expect(client.disconnect).not.toHaveBeenCalled();
    const armed = snapshot(); armed.audioCapture!.state = "armed";
    resolveArm(armed); await pending;
    expect(controller.getSnapshot().snapshot?.audioCapture?.state).toBe("armed");
    expect(controller.getSnapshot().pending).toBeNull();
    await controller.cancelAudioCapture();
    expect(client.cancelAudioCapture).toHaveBeenCalledOnce();
    expect(controller.getSnapshot().snapshot?.audioCapture?.state).toBe("idle");
    controller.stop();
  });

  it("retains ready audio when saving is cancelled or fails instead of inventing a saved path", async () => {
    const { controller, client } = fixture();
    const ready = snapshot(); ready.audioCapture = { state: "ready", sampleCount: 32000, sampleRate: 16000, maxSeconds: 60, endReason: "released", savedPath: null };
    client.refreshDevices.mockResolvedValue(ready); client.load.mockResolvedValue(ready);
    controller.start(); await settle();
    client.saveAudioCapture.mockResolvedValue(ready);
    await controller.saveAudioCapture();
    expect(controller.getSnapshot().snapshot?.audioCapture).toEqual(ready.audioCapture);
    expect(controller.getSnapshot().error).toBeNull();
    client.saveAudioCapture.mockRejectedValue("文件保存失败");
    await controller.saveAudioCapture();
    expect(controller.getSnapshot().snapshot?.audioCapture).toEqual(ready.audioCapture);
    expect(controller.getSnapshot().error).toBe("文件保存失败");
    expect(controller.getSnapshot().pending).toBeNull();
    controller.stop();
  });

  it("persists full-button support with the complete settings and retains the confirmed value on failure", async () => {
    const { controller, client } = fixture();
    const current = snapshot(); current.settings.enabled = true; current.settings.voiceEnabled = false;
    current.settings.deviceId = "remote-1"; current.settings.enhancedButtonsEnabled = false;
    current.reportCapture = { state: "disabled", error: null, hostPid: null, observedButtons: [], reportCount: 0, componentLoaded: false };
    client.refreshDevices.mockResolvedValue(current); client.load.mockResolvedValue(current);
    controller.start(); await settle();
    const enabled: RemoteVoiceSnapshot = { ...current, settings: { ...current.settings, enhancedButtonsEnabled: true },
      reportCapture: { ...current.reportCapture, state: "listening", componentLoaded: true } };
    client.updateSettings.mockResolvedValue(enabled);
    await controller.updateSettings({ enhancedButtonsEnabled: true });
    expect(client.updateSettings).toHaveBeenCalledWith({ ...current.settings, enhancedButtonsEnabled: true });
    expect(controller.getSnapshot().snapshot?.settings.voiceEnabled).toBe(false);
    expect(controller.getSnapshot().snapshot?.reportCapture?.state).toBe("listening");
    client.updateSettings.mockRejectedValue("设置保存失败");
    await controller.updateSettings({ enhancedButtonsEnabled: false });
    expect(controller.getSnapshot().snapshot?.settings.enhancedButtonsEnabled).toBe(true);
    expect(controller.getSnapshot().snapshot?.reportCapture?.componentLoaded).toBe(true);
    expect(controller.getSnapshot().error).toBe("设置保存失败");
    controller.stop();
  });
});

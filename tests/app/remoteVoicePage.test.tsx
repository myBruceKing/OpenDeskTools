// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { RemoteVoiceAudioCapture, RemoteVoiceReportCapture, RemoteVoiceSnapshot } from "../../src/app/remoteVoiceModel";

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
const mocks = vi.hoisted(() => ({
  load: vi.fn(), refreshDevices: vi.fn(), updateSettings: vi.fn(), connect: vi.fn(), disconnect: vi.fn(),
  armAudioCapture: vi.fn(), cancelAudioCapture: vi.fn(), saveAudioCapture: vi.fn(),
  subscribe: vi.fn().mockResolvedValue(() => {})
}));
vi.mock("../../src/app/remoteVoiceClient", () => ({ remoteVoiceClient: mocks }));
import { RemoteVoicePage } from "../../src/pages/remote-voice/RemoteVoicePage";

function snapshot(): RemoteVoiceSnapshot {
  return {
    settings: { enabled: true, voiceEnabled: true, deviceId: "remote-1", audioOutputId: null, gainDb: 0, shutdownHoldSeconds: 3, buttonMappings: [{ button: "ok", action: "none" }] },
    devices: [{ id: "remote-1", name: "RC001", address: "11:22:33:44:55:66" }],
    audioOutputs: [{ id: "cable-1", name: "CABLE Input", isVirtualCable: true }],
    audioCapture: { state: "idle", sampleCount: 0, sampleRate: 16000, maxSeconds: 60, endReason: null, savedPath: null },
    runtime: { connectionState: "disconnected", voiceState: "idle", deviceName: null, lastError: null, audioSamples: 0, lastButton: null, shutdownState: "idle" },
    voiceShortcut: "Ctrl+Win", buttons: [{ id: "ok", label: "确定" }],
    actions: [{ id: "none", label: "不附加动作" }, { id: "screenshot", label: "区域截图" }],
    audioRouteMessage: "请选择虚拟音频输出，并在微信输入法中选择配对的录音端。"
  };
}

let container: HTMLDivElement;
let root: Root;
const button = (text: string) => {
  const result = [...container.querySelectorAll("button")].find((item) => item.textContent === text);
  if (!result) throw new Error(`Missing ${text}`);
  return result;
};
const render = async () => { await act(async () => root.render(<RemoteVoicePage />)); };

function audioCaptureSnapshot(state: RemoteVoiceAudioCapture["state"], sampleCount = 0): RemoteVoiceSnapshot {
  const current = snapshot(); current.runtime.connectionState = "connected";
  current.audioCapture = { state, sampleCount, sampleRate: 16000, maxSeconds: 60, endReason: state === "ready" ? "released" : null, savedPath: null };
  return current;
}

function reportCaptureSnapshot(state: RemoteVoiceReportCapture["state"]): RemoteVoiceSnapshot {
  const current = snapshot(); current.settings.enhancedButtonsEnabled = state !== "disabled";
  current.reportCapture = { state, error: state === "error" ? "完整按键组件加载失败。" : null, hostPid: null,
    observedButtons: [], reportCount: 0, componentLoaded: false, backend: "native_rust" };
  return current;
}

beforeEach(() => {
  container = document.createElement("div"); document.body.appendChild(container); root = createRoot(container);
  Object.values(mocks).forEach((mock) => mock.mockReset());
  mocks.subscribe.mockResolvedValue(() => {});
  mocks.load.mockResolvedValue(snapshot());
  mocks.refreshDevices.mockResolvedValue(snapshot());
  mocks.updateSettings.mockImplementation(async (settings) => ({ ...snapshot(), settings }));
});
afterEach(() => { act(() => root.unmount()); container.remove(); });

describe("RemoteVoicePage", () => {
  it.each([
    ["遥控器连接说明", "Windows 蓝牙设置", ["配对", "刷新设备"]],
    ["语音输入说明", "CABLE Output", ["微信输入法", "按住说话", "Ctrl+Win", "CABLE Input"]],
    ["音频留样说明", "降噪", ["虚拟声卡", "人声增强", "增益", "限幅", "保存 WAV"]],
    ["完整按键支持说明", "普通键盘不受影响", ["恢复基本模式", "语音键", "接收记录不能证明动作已完成"]],
    ["按键动作说明", "长按连发", ["保持原生", "Windows", "禁用此键", "退格", "音量加减", "松开停止"]],
    ["切换窗口与移屏说明", "方向键选择", ["确认键切换", "返回键取消", "10 秒", "恢复原绑定"]],
    ["长按关机说明", "按满设定时长才关机", ["电视键", "菜单键", "提前松开", "断开连接", "停用遥控器", "映射", "时长", "取消"]]
  ] as const)("opens %s on hover and keyboard focus without invoking the backend", async (label, hiddenDetail, details) => {
    const current = reportCaptureSnapshot("listening");
    current.settings.buttonMappings = [
      { button: "tv", action: "switch_window" }, { button: "menu", action: "shutdown_hold" }
    ];
    mocks.load.mockResolvedValue(current);
    mocks.refreshDevices.mockResolvedValue(current);
    await render();
    const hint = container.querySelector<HTMLElement>(`[aria-label="${label}"]`)!;
    expect(hint?.textContent).toBe("?");
    expect(hint.tabIndex).toBe(0);
    const backend = Object.values(mocks);
    const callsAfterLoad = backend.map((mock) => mock.mock.calls.length);
    for (const interaction of ["hover", "focus"]) {
      expect(document.body.textContent).not.toContain(hiddenDetail);
      expect(hint.hasAttribute("aria-describedby")).toBe(false);
      expect(document.querySelector('[role="tooltip"]')).toBeNull();
      await act(async () => {
        if (interaction === "focus") hint.focus();
        else hint.dispatchEvent(new MouseEvent("mouseover", { bubbles: true }));
      });
      const tooltip = document.getElementById(hint.getAttribute("aria-describedby") ?? "");
      expect(tooltip?.getAttribute("role")).toBe("tooltip");
      for (const detail of [hiddenDetail, ...details]) expect(tooltip?.textContent).toContain(detail);
      if (interaction === "hover") {
        vi.useFakeTimers();
        try {
          await act(async () => {
            hint.dispatchEvent(new MouseEvent("mouseout", { bubbles: true, relatedTarget: document.body }));
            vi.runOnlyPendingTimers();
          });
        } finally {
          vi.useRealTimers();
        }
      } else {
        await act(async () => { hint.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })); });
      }
      expect(document.querySelector('[role="tooltip"]')).toBeNull();
      expect(hint.hasAttribute("aria-describedby")).toBe(false);
      expect(document.body.textContent).not.toContain(hiddenDetail);
    }
    expect(document.activeElement).toBe(hint);
    expect(backend.map((mock) => mock.mock.calls.length)).toEqual(callsAfterLoad);
  });

  it("shows full device names and dismisses a focused hint when it scrolls out of view", async () => {
    const current = snapshot();
    current.settings.audioOutputId = "cable-1";
    current.devices[0].name = "长设备名称".repeat(12);
    current.audioOutputs[0].name = "长音频端点名称".repeat(12);
    mocks.load.mockResolvedValue(current);
    mocks.refreshDevices.mockResolvedValue(current);
    await render();
    const scroller = container.querySelector("header")!.nextElementSibling!;
    vi.spyOn(scroller, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 120, 720, 500));
    for (const [label, name] of [["遥控器连接说明", current.devices[0].name], ["语音输入说明", current.audioOutputs[0].name]]) {
      const hint = container.querySelector<HTMLElement>(`[aria-label="${label}"]`)!;
      const rect = vi.spyOn(hint, "getBoundingClientRect").mockReturnValue(new DOMRect(360, 200, 18, 18));
      await act(async () => hint.focus());
      await act(async () => { scroller.dispatchEvent(new Event("scroll")); });
      expect(document.querySelector('[role="tooltip"]')?.textContent).toContain(name);
      rect.mockReturnValue(new DOMRect(360, 80, 18, 18));
      await act(async () => { scroller.dispatchEvent(new Event("scroll")); });
      expect(document.querySelector('[role="tooltip"]')).toBeNull();
      expect(hint.hasAttribute("aria-describedby")).toBe(false);
    }
  });

  it("loads the saved Home move binding and shows the live direction-selection state", async () => {
    const current = reportCaptureSnapshot("listening");
    current.buttons = [{ id: "home", label: "主页" }];
    current.actions = [{ id: "window_move_hold", label: "移屏选择（再按左右）" }];
    current.settings.buttonMappings = [{ button: "home", action: "window_move_hold" }];
    current.runtime.windowMoveState = "choosing";
    mocks.load.mockResolvedValue(current); mocks.refreshDevices.mockResolvedValue(current);
    await render();
    expect(container.querySelector<HTMLButtonElement>('[role="combobox"][aria-label="主页动作"]')?.textContent).toBe("移屏选择（再按左右）");
    expect(container.textContent).toContain("等待左右（10 秒内）");
    expect(mocks.updateSettings).not.toHaveBeenCalled();
  });

  it.each([true, false])("offers a tap monitor-move binding only with full support enabled=%s", async (enabled) => {
    const current = reportCaptureSnapshot(enabled ? "listening" : "disabled");
    current.buttons = [{ id: "menu", label: "菜单" }, { id: "tv", label: "电视" }];
    current.settings.buttonMappings = [{ button: "menu", action: "native" }, { button: "tv", action: "switch_window" }];
    current.actions = [{ id: "native", label: "保持原生（默认）" }, { id: "window_move_hold", label: "移屏选择（再按左右）" }, { id: "switch_window", label: "切换窗口（Alt+Tab）" }];
    mocks.load.mockResolvedValue(current); mocks.refreshDevices.mockResolvedValue(current);
    mocks.updateSettings.mockImplementation(async (settings) => ({ ...current, settings }));
    await render();
    const trigger = container.querySelector<HTMLButtonElement>('[role="combobox"][aria-label="菜单动作"]')!;
    Object.defineProperty(trigger, "getBoundingClientRect", { configurable: true, value: () => new DOMRect(100, 200, 320, 36) });
    await act(async () => trigger.click());
    const option = [...document.querySelectorAll<HTMLElement>('[role="listbox"] [role="option"]')].find((item) => item.textContent?.startsWith("移屏选择"))!;
    expect(option.getAttribute("aria-disabled") === "true").toBe(!enabled);
    await act(async () => option.click());
    if (enabled) {
      expect(mocks.updateSettings).toHaveBeenCalledWith({ ...current.settings, buttonMappings: [{ button: "tv", action: "switch_window" }, { button: "menu", action: "window_move_hold" }] });
      expect(trigger.textContent).toBe("移屏选择（再按左右）");
    } else {
      expect(mocks.updateSettings).not.toHaveBeenCalled();
    }
  });

  it("uses only Ctrl+Win hold-to-talk and keeps the saved monitor-move binding", async () => {
    const current = snapshot(); current.settings.audioOutputId = "cable-1"; current.settings.gainDb = 10;
    current.settings.buttonMappings = [{ button: "home", action: "window_move_hold" }, { button: "tv", action: "switch_window" }];
    mocks.load.mockResolvedValue(current); mocks.refreshDevices.mockResolvedValue(current);
    await render();
    expect(container.querySelector('[role="combobox"][aria-label="输入法触发方式"]')).toBeNull();
    expect(container.textContent).toContain("微信输入法");
    expect(container.textContent).toContain("Ctrl+Win");
    expect([...container.querySelectorAll("summary")].some((summary) => summary.textContent?.includes("首次使用"))).toBe(false);
    expect(container.textContent).not.toContain("Ctrl+Win+Shift");
    expect(container.textContent).not.toContain("点按触发");
    expect(mocks.updateSettings).not.toHaveBeenCalled();
  });

  it("keeps sample recording tied to release after restoring fixed hold-to-talk", async () => {
    const current = audioCaptureSnapshot("recording", 16000);
    current.settings.audioOutputId = "cable-1"; current.runtime.voiceState = "receiving";
    mocks.load.mockResolvedValue(current); mocks.refreshDevices.mockResolvedValue(current);
    await render();
    expect(container.textContent).toContain("正在录制，松开语音键结束本段");
    expect(button("录制下一段").disabled).toBe(true);
  });

  it("distinguishes native default from disabling a key and displays selective capture", async () => {
    const current = reportCaptureSnapshot("listening");
    current.buttons = [{ id: "home", label: "主页" }];
    current.settings.buttonMappings = [{ button: "home", action: "native" }];
    current.actions = [{ id: "native", label: "保持原生（默认）" }, { id: "none", label: "禁用此键" }];
    current.reportCapture = { ...current.reportCapture!, captureMode: "selective" };
    mocks.load.mockResolvedValue(current); mocks.refreshDevices.mockResolvedValue(current);
    mocks.updateSettings.mockImplementation(async (settings) => ({ ...current, settings }));
    await render();
    const trigger = container.querySelector<HTMLButtonElement>('[role="combobox"][aria-label="主页动作"]')!;
    expect(trigger.textContent).toBe("保持原生（默认）");
    expect(container.textContent).toContain("接管模式：按键策略接管");
    Object.defineProperty(trigger, "getBoundingClientRect", { configurable: true, value: () => new DOMRect(100, 200, 320, 36) });
    await act(async () => trigger.click());
    const disabled = [...document.querySelectorAll<HTMLElement>('[role="listbox"] [role="option"]')].find((item) => item.textContent === "禁用此键")!;
    await act(async () => disabled.click());
    expect(mocks.updateSettings).toHaveBeenCalledWith({ ...current.settings, buttonMappings: [{ button: "home", action: "none" }] });
    expect(trigger.textContent).toBe("禁用此键");
    await act(async () => trigger.click());
    const native = [...document.querySelectorAll<HTMLElement>('[role="listbox"] [role="option"]')].find((item) => item.textContent === "保持原生（默认）")!;
    await act(async () => native.click());
    expect(mocks.updateSettings).toHaveBeenLastCalledWith(current.settings);
    expect(trigger.textContent).toBe("保持原生（默认）");
  });

  it.each([
    ["ok", "确认", "enter", "回车键"], ["up", "上", "arrow_up", "方向键 ↑"],
    ["down", "下", "arrow_down", "方向键 ↓"], ["left", "左", "arrow_left", "方向键 ←"],
    ["right", "右", "arrow_right", "方向键 →"]
  ] as const)("saves explicit navigation action %s without changing TV or other settings", async (id, label, actionId, actionLabel) => {
    const current = snapshot();
    current.settings.enhancedButtonsEnabled = true;
    current.buttons = [{ id, label }, { id: "tv", label: "电视" }];
    current.settings.buttonMappings = [{ button: id, action: "none" }, { button: "tv", action: "switch_window" }];
    current.actions = [{ id: "none", label: "不绑定动作" }, { id: actionId, label: actionLabel },
      { id: "switch_window", label: "切换窗口（Alt+Tab）" }];
    mocks.load.mockResolvedValue(current); mocks.refreshDevices.mockResolvedValue(current);
    mocks.updateSettings.mockImplementation(async (settings) => ({ ...current, settings }));
    await render();
    const trigger = container.querySelector<HTMLButtonElement>(`[role="combobox"][aria-label="${label}动作"]`)!;
    Object.defineProperty(trigger, "getBoundingClientRect", { configurable: true, value: () => new DOMRect(100, 200, 320, 36) });
    await act(async () => trigger.click());
    const option = [...document.querySelectorAll<HTMLElement>('[role="listbox"] [role="option"]')].find((item) => item.textContent === actionLabel)!;
    expect(option.getAttribute("aria-disabled")).not.toBe("true");
    await act(async () => option.click());
    expect(mocks.updateSettings).toHaveBeenCalledOnce();
    expect(mocks.updateSettings).toHaveBeenCalledWith({ ...current.settings,
      buttonMappings: [{ button: "tv", action: "switch_window" }, { button: id, action: actionId }] });
    expect(trigger.textContent).toBe(actionLabel);
    expect(document.querySelector('[role="listbox"]')).toBeNull();
  });

  it("disables settings during loading and provides retry after a read failure", async () => {
    let reject!: (error: string) => void;
    mocks.refreshDevices.mockImplementation(() => new Promise((_, fail) => { reject = fail; }));
    await render();
    expect(container.textContent).toContain("正在读取遥控器设置");
    expect([...container.querySelectorAll("button,select,input")].every((element) => (element as HTMLInputElement).disabled)).toBe(true);
    await act(async () => reject("蓝牙服务不可用"));
    expect(container.textContent).toContain("蓝牙服务不可用");
    mocks.refreshDevices.mockResolvedValue(snapshot());
    await act(async () => button("重试").click());
    expect(button("连接").disabled).toBe(false);
  });

  it("connects and disconnects through the backend and exposes receiving state without claiming transcription", async () => {
    await render();
    const connected = snapshot(); connected.runtime.connectionState = "connected"; connected.runtime.deviceName = "RC001";
    connected.runtime.voiceState = "receiving"; connected.runtime.audioSamples = 16000;
    mocks.connect.mockResolvedValue(connected);
    await act(async () => button("连接").click());
    expect(mocks.connect).toHaveBeenCalledOnce();
    expect(container.textContent).toContain("已收到遥控器音频");
    expect(container.textContent).toContain("输入法唤起与出字待验证");
    const diagnostics = [...container.querySelectorAll("details")].find((details) => details.querySelector("summary")?.textContent === "语音诊断详情")!;
    expect(diagnostics.open).toBe(false);
    expect(diagnostics.textContent).toContain("16,000");
    const visibleCopy = container.cloneNode(true) as HTMLElement;
    visibleCopy.querySelectorAll("details").forEach((details) => details.remove());
    expect(visibleCopy.textContent).not.toContain("16,000");
    mocks.disconnect.mockResolvedValue(snapshot());
    await act(async () => button("断开").click());
    expect(mocks.disconnect).toHaveBeenCalledOnce();
    expect(button("断开").disabled).toBe(true);
  });

  it("prioritizes a concrete voice failure over received-audio feedback without asking to change the working shortcut", async () => {
    const failed = snapshot(); failed.runtime.connectionState = "connected";
    failed.runtime.voiceState = "receiving"; failed.runtime.audioSamples = 36240;
    failed.runtime.inputState = "observed";
    failed.runtime.lastError = "遥控器 F5 未能抑制，本次输入法触发已取消。";
    mocks.load.mockResolvedValue(failed); mocks.refreshDevices.mockResolvedValue(failed);
    await render();
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("本次输入法触发已取消");
    expect(container.textContent).toContain("未完成");
    expect(container.textContent).not.toContain("输入法唤起与出字待验证");
    expect(container.textContent).not.toContain("把语音快捷键设为");
  });

  it("retains missing selections visibly and disables connect for an unavailable saved device", async () => {
    const missing = snapshot(); missing.devices = []; missing.settings.audioOutputId = "missing-output";
    mocks.load.mockResolvedValue(missing);
    mocks.refreshDevices.mockResolvedValue(missing);
    await render();
    expect(container.textContent).toContain("已保存设备（当前不可用）");
    expect(container.textContent).toContain("已保存音频设备（当前不可用）");
    expect(button("连接").disabled).toBe(true);
    expect(container.textContent).toContain("已保存的遥控器当前不可用");
    expect(container.textContent).not.toContain("没有发现已配对的兼容遥控器");
    expect(container.textContent).toContain(missing.audioRouteMessage);
  });

  it("shows pairing guidance when no devices are paired and none were previously selected", async () => {
    const current = snapshot();
    current.devices = [];
    current.settings.deviceId = null;
    mocks.load.mockResolvedValue(current);
    mocks.refreshDevices.mockResolvedValue(current);
    await render();
    expect(container.textContent).toContain("没有发现已配对的兼容遥控器");
    expect(container.textContent).not.toContain("已保存的遥控器当前不可用");
    expect(button("连接").disabled).toBe(true);
  });

  it("saves output and button selections using the complete current settings", async () => {
    await render();
    const output = container.querySelector<HTMLSelectElement>('[aria-label="虚拟音频输出"]')!;
    await act(async () => { output.value = "cable-1"; output.dispatchEvent(new Event("change", { bubbles: true })); });
    expect(mocks.updateSettings).toHaveBeenLastCalledWith({ ...snapshot().settings, audioOutputId: "cable-1" });
    expect(container.textContent).not.toContain(snapshot().audioRouteMessage);
    const mapping = container.querySelector<HTMLSelectElement>('[aria-label="确定动作"]')!;
    await act(async () => { mapping.value = "screenshot"; mapping.dispatchEvent(new Event("change", { bubbles: true })); });
    expect(mocks.updateSettings).toHaveBeenLastCalledWith({
      ...snapshot().settings, audioOutputId: "cable-1", buttonMappings: [{ button: "ok", action: "screenshot" }]
    });
  });

  it("persists the production return-button mapping as backspace while preserving all other settings", async () => {
    const current = snapshot();
    current.settings.enhancedButtonsEnabled = true;
    current.buttons = [{ id: "back", label: "返回" }, { id: "menu", label: "菜单" }];
    current.settings.buttonMappings = [{ button: "back", action: "none" }, { button: "menu", action: "volume_mute" }];
    current.actions = [{ id: "none", label: "不附加动作" }, { id: "volume_mute", label: "静音" }, { id: "backspace", label: "退格键" }];
    mocks.load.mockResolvedValue(current); mocks.refreshDevices.mockResolvedValue(current);
    mocks.updateSettings.mockImplementation(async (settings) => ({ ...current, settings }));
    await render();
    const trigger = container.querySelector<HTMLButtonElement>('[role="combobox"][aria-label="返回动作"]')!;
    Object.defineProperty(trigger, "getBoundingClientRect", { configurable: true, value: () => new DOMRect(100, 200, 320, 36) });
    await act(async () => trigger.click());
    const backspace = [...document.querySelectorAll<HTMLElement>('[role="listbox"] [role="option"]')].find((option) => option.textContent === "退格键")!;
    expect(backspace.getAttribute("aria-disabled")).not.toBe("true");
    await act(async () => backspace.click());
    expect(mocks.updateSettings).toHaveBeenCalledOnce();
    expect(mocks.updateSettings).toHaveBeenCalledWith({ ...current.settings,
      buttonMappings: [{ button: "menu", action: "volume_mute" }, { button: "back", action: "backspace" }]
    });
    expect(trigger.textContent).toBe("退格键");
    expect(document.querySelector('[role="listbox"]')).toBeNull();
    expect(mocks.connect).not.toHaveBeenCalled(); expect(mocks.disconnect).not.toHaveBeenCalled();
  });

  it("keeps screen off opt-in and preserves the previous button binding until a save succeeds", async () => {
    const current = snapshot();
    current.settings.audioOutputId = "cable-1";
    current.settings.buttonMappings = [{ button: "tv", action: "switch_window" }, { button: "menu", action: "screenshot" }];
    current.buttons = [{ id: "tv", label: "电视" }, { id: "menu", label: "菜单" }, { id: "power", label: "电源" }];
    current.actions = [
      { id: "native", label: "保持原生（默认）" }, { id: "switch_window", label: "切换窗口（Alt+Tab）" },
      { id: "screenshot", label: "区域截图" }, { id: "screen_off", label: "熄屏" }
    ];
    mocks.load.mockResolvedValue(current);
    mocks.refreshDevices.mockResolvedValue(current);
    mocks.updateSettings.mockRejectedValueOnce("按键设置保存失败。")
      .mockImplementation(async (settings) => ({ ...current, settings }));
    await render();

    const menu = container.querySelector<HTMLButtonElement>('[role="combobox"][aria-label="菜单动作"]')!;
    const tv = container.querySelector('[role="combobox"][aria-label="电视动作"]')!;
    const power = container.querySelector('[role="combobox"][aria-label="电源动作"]')!;
    expect(menu.textContent).toBe("区域截图");
    expect(tv.textContent).toBe("切换窗口（Alt+Tab）");
    expect(power.textContent).toBe("保持原生（默认）");
    expect(mocks.updateSettings).not.toHaveBeenCalled();

    Object.defineProperty(menu, "getBoundingClientRect", { configurable: true, value: () => new DOMRect(100, 200, 320, 36) });
    const chooseScreenOff = async () => {
      await act(async () => menu.click());
      const option = [...document.querySelectorAll<HTMLElement>('[role="listbox"] [role="option"]')]
        .find((item) => item.textContent === "熄屏")!;
      expect(option.getAttribute("aria-disabled")).not.toBe("true");
      await act(async () => option.click());
    };
    const expected = { ...current.settings, buttonMappings: [{ button: "tv", action: "switch_window" }, { button: "menu", action: "screen_off" }] };
    await chooseScreenOff();
    expect(mocks.updateSettings).toHaveBeenNthCalledWith(1, expected);
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("按键设置保存失败");
    expect(menu.textContent).toBe("区域截图");

    await chooseScreenOff();
    expect(mocks.updateSettings).toHaveBeenCalledTimes(2);
    expect(mocks.updateSettings).toHaveBeenNthCalledWith(2, expected);
    expect(menu.textContent).toBe("熄屏");
    expect(tv.textContent).toBe("切换窗口（Alt+Tab）");
    expect(power.textContent).toBe("保持原生（默认）");
    expect(container.querySelector('[role="alert"]')).toBeNull();
  });

  it("offers the backend window-switch action for TV and persists only the chosen mapping", async () => {
    const current = snapshot();
    current.settings.enhancedButtonsEnabled = true;
    current.settings.audioOutputId = "cable-1";
    current.buttons = [{ id: "tv", label: "TV" }, { id: "menu", label: "菜单" }];
    current.settings.buttonMappings = [{ button: "tv", action: "screenshot" }, { button: "menu", action: "volume_mute" }];
    current.actions = [{ id: "none", label: "不绑定动作" }, { id: "screenshot", label: "区域截图" },
      { id: "volume_mute", label: "静音" }, { id: "switch_window", label: "切换窗口（Alt+Tab）" }];
    mocks.load.mockResolvedValue(current); mocks.refreshDevices.mockResolvedValue(current);
    mocks.updateSettings.mockImplementation(async (settings) => ({ ...current, settings }));
    await render();
    const trigger = container.querySelector<HTMLButtonElement>('[role="combobox"][aria-label="TV动作"]')!;
    expect(trigger.textContent).toBe("区域截图");
    expect(mocks.updateSettings).not.toHaveBeenCalled();
    Object.defineProperty(trigger, "getBoundingClientRect", { configurable: true, value: () => new DOMRect(100, 200, 320, 36) });
    await act(async () => trigger.click());
    const switchWindow = [...document.querySelectorAll<HTMLElement>('[role="listbox"] [role="option"]')]
      .find((option) => option.textContent === "切换窗口（Alt+Tab）")!;
    expect(switchWindow.getAttribute("aria-disabled")).not.toBe("true");
    await act(async () => switchWindow.click());
    expect(mocks.updateSettings).toHaveBeenCalledOnce();
    expect(mocks.updateSettings).toHaveBeenCalledWith({ ...current.settings,
      buttonMappings: [{ button: "menu", action: "volume_mute" }, { button: "tv", action: "switch_window" }]
    });
    expect(trigger.textContent).toBe("切换窗口（Alt+Tab）");
    expect(document.querySelector('[role="listbox"]')).toBeNull();
    expect(mocks.connect).not.toHaveBeenCalled(); expect(mocks.disconnect).not.toHaveBeenCalled();
  });

  it("configures held shutdown through real controls while explaining the original power and volume key limits", async () => {
    const configured = snapshot();
    configured.buttons = [{ id: "power", label: "电源" }, { id: "volume_up", label: "音量加" }, { id: "menu", label: "菜单" }];
    configured.settings.buttonMappings = configured.buttons.map((item) => ({ button: item.id, action: "none" }));
    configured.actions = [
      { id: "none", label: "不附加动作" }, { id: "volume_up", label: "音量加" },
      { id: "volume_down", label: "音量减" }, { id: "volume_mute", label: "静音" },
      { id: "show_desktop", label: "返回桌面" }, { id: "shutdown_hold", label: "长按关机" }
    ];
    mocks.load.mockResolvedValue(configured); mocks.refreshDevices.mockResolvedValue(configured);
    mocks.updateSettings.mockImplementation(async (settings) => ({ ...configured, settings }));
    await render();
    const power = container.querySelector<HTMLSelectElement>('select[aria-label="电源动作"]')!;
    expect([...power.options].find((option) => option.value === "shutdown_hold")?.disabled).toBe(true);
    const volume = container.querySelector<HTMLSelectElement>('select[aria-label="音量加动作"]')!;
    expect([...volume.options].find((option) => option.value === "volume_down")?.disabled).toBe(true);
    expect([...volume.options].find((option) => option.value === "volume_up")?.disabled).toBe(false);
    expect(container.textContent).toContain("基本模式仍可能休眠");
    const menu = container.querySelector<HTMLButtonElement>('[role="combobox"][aria-label="菜单动作"]')!;
    Object.defineProperty(menu, "getBoundingClientRect", { configurable: true, value: () => new DOMRect(100, 200, 320, 36) });
    await act(async () => menu.click());
    const shutdown = [...document.querySelectorAll<HTMLElement>('[role="listbox"] [role="option"]')].find((option) => option.textContent === "长按关机")!;
    await act(async () => shutdown.click());
    expect(mocks.updateSettings).toHaveBeenLastCalledWith({ ...configured.settings, buttonMappings: [
      { button: "power", action: "none" }, { button: "volume_up", action: "none" }, { button: "menu", action: "shutdown_hold" }
    ] });
    const seconds = container.querySelector<HTMLInputElement>('[aria-label="关机长按时长数值"]')!;
    expect(seconds.min).toBe("2"); expect(seconds.max).toBe("10"); expect(seconds.value).toBe("3");
    await act(async () => {
      seconds.focus();
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(seconds, "5");
      seconds.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => seconds.blur());
    expect(mocks.updateSettings.mock.lastCall?.[0].shutdownHoldSeconds).toBe(5);
    expect(mocks.connect).not.toHaveBeenCalled();
    expect(container.textContent).toContain("未触发");
  });

  it("renders only the supplied physical keys while retaining mute as an assignable action and legacy mapping", async () => {
    const physical = snapshot();
    physical.buttons = [
      { id: "power", label: "电源" }, { id: "up", label: "上" }, { id: "down", label: "下" },
      { id: "left", label: "左" }, { id: "right", label: "右" }, { id: "ok", label: "确认" },
      { id: "back", label: "返回" }, { id: "home", label: "主页" }, { id: "menu", label: "菜单" },
      { id: "tv", label: "TV" }, { id: "volume_up", label: "音量加" }, { id: "volume_down", label: "音量减" }
    ];
    physical.settings.buttonMappings = [...physical.buttons.map((item) => ({ button: item.id, action: "none" as const })),
      { button: "volume_mute", action: "volume_mute" }];
    physical.actions = [{ id: "none", label: "不附加动作" }, { id: "volume_mute", label: "静音" },
      { id: "show_desktop", label: "返回桌面" }, { id: "shutdown_hold", label: "长按关机" }];
    physical.runtime.lastButton = "menu";
    mocks.load.mockResolvedValue(physical); mocks.refreshDevices.mockResolvedValue(physical);
    mocks.updateSettings.mockImplementation(async (settings) => ({ ...physical, settings }));
    await render();
    expect(container.querySelector('[role="combobox"][aria-label="静音动作"]')).toBeNull();
    expect(container.textContent).not.toContain("静音键");
    expect(container.textContent).not.toContain("报告层增强尚未接入");
    expect(container.textContent).not.toContain("尚未收到返回和音量加减的按键信号");
    expect([...container.querySelectorAll('[role="status"]')].some((status) => status.textContent === "最近按键：菜单")).toBe(true);
    const menu = container.querySelector<HTMLButtonElement>('[role="combobox"][aria-label="菜单动作"]')!;
    Object.defineProperty(menu, "getBoundingClientRect", { configurable: true, value: () => new DOMRect(100, 200, 320, 36) });
    await act(async () => menu.click());
    const mute = [...document.querySelectorAll<HTMLElement>('[role="listbox"] [role="option"]')].find((option) => option.textContent === "静音")!;
    expect(mute.getAttribute("aria-disabled")).not.toBe("true");
    await act(async () => mute.click());
    const saved = mocks.updateSettings.mock.lastCall?.[0];
    expect(saved.buttonMappings).toContainEqual({ button: "menu", action: "volume_mute" });
    expect(saved.buttonMappings).toContainEqual({ button: "volume_mute", action: "volume_mute" });
    expect(saved.shutdownHoldSeconds).toBe(3);
    expect(container.querySelector<HTMLInputElement>('[aria-label="关机长按时长数值"]')?.value).toBe("3");
    expect(container.textContent).toContain("关机状态");
    expect(mocks.connect).not.toHaveBeenCalled();
  });

  it.each([
    ["waiting", "等待输入法响应", "正在等待输入法响应，识别与出字尚未确认"],
    ["observed", "已观察输入法响应", "此处只表示输入法作出响应，识别与出字仍需在目标编辑框确认"],
    ["unconfirmed", "未确认输入法响应", "本次尚未取得输入法响应证据，请以目标编辑框的实际结果为准"]
  ] as const)("distinguishes input observation stage %s from recognition or text input success", async (inputState, label, detail) => {
    const current = snapshot();
    current.runtime.connectionState = "connected"; current.runtime.voiceState = "receiving";
    current.runtime.audioSamples = 16000; current.runtime.inputState = inputState;
    mocks.load.mockResolvedValue(current); mocks.refreshDevices.mockResolvedValue(current);
    await render();
    const voiceStatus = [...container.querySelectorAll("strong")].find((value) => value.parentElement?.firstElementChild?.textContent === "语音状态");
    expect(voiceStatus?.textContent).toBe(label);
    expect(container.textContent).toContain(detail);
    expect(container.textContent).not.toContain("语音输入成功");
    expect(container.textContent).not.toContain("识别成功");
    expect(container.textContent).not.toContain("输入法唤起与出字待验证");
    expect(container.querySelector('[role="alert"]')).toBeNull();
    expect(mocks.connect).not.toHaveBeenCalled(); expect(mocks.updateSettings).not.toHaveBeenCalled();
  });

  it("keeps action failures and recovery inside the action area without changing the voice state", async () => {
    let notify!: () => void;
    mocks.subscribe.mockImplementation(async (listener: () => void) => { notify = listener; return () => {}; });
    const current = snapshot(); current.runtime.connectionState = "connected";
    current.runtime.inputState = "observed"; current.runtime.actionError = "系统音量动作未能完成。";
    mocks.load.mockResolvedValue(current); mocks.refreshDevices.mockResolvedValue(current);
    await render();
    const voiceLabel = () => [...container.querySelectorAll("strong")].find((value) => value.parentElement?.firstElementChild?.textContent === "语音状态")?.textContent;
    expect(voiceLabel()).toBe("已观察输入法响应");
    const actionIssue = container.querySelector('[role="alert"]')!;
    expect(actionIssue.textContent).toContain("系统音量动作未能完成");
    expect(actionIssue.closest("section")?.textContent).toContain("按键动作");
    expect(actionIssue.closest("section")?.textContent).not.toContain("语音输入");
    expect(container.textContent).not.toContain("未完成");
    const recovered = { ...current, runtime: { ...current.runtime, actionError: null } };
    mocks.load.mockResolvedValue(recovered);
    await act(async () => notify());
    expect(container.querySelector('[role="alert"]')).toBeNull();
    expect(voiceLabel()).toBe("已观察输入法响应");
    expect(mocks.connect).not.toHaveBeenCalled(); expect(mocks.updateSettings).not.toHaveBeenCalled();
  });

  it.each([null, "停止语音时未能释放输入法快捷键。"])("keeps listening resources disconnectable with voice disabled and error %s", async (lastError) => {
    const current = snapshot(); current.settings.voiceEnabled = false;
    current.runtime.connectionState = "listening"; current.runtime.lastError = lastError;
    mocks.load.mockResolvedValue(current); mocks.refreshDevices.mockResolvedValue(current);
    await render();
    expect(container.textContent).toContain("按键监听中");
    const voiceStatus = [...container.querySelectorAll("strong")].find((value) => value.parentElement?.firstElementChild?.textContent === "语音状态");
    expect(voiceStatus?.textContent).toBe("已停用");
    expect(button("断开").disabled).toBe(false); expect(button("连接").disabled).toBe(true);
    expect(container.querySelector<HTMLButtonElement>('[role="combobox"][aria-label="已配对遥控器"]')?.disabled).toBe(true);
    if (lastError) expect(container.querySelector('[role="alert"]')?.textContent).toContain(lastError);
    else expect(container.querySelector('[role="alert"]')).toBeNull();
    const disconnected = snapshot(); disconnected.settings.voiceEnabled = false;
    mocks.disconnect.mockResolvedValue(disconnected);
    await act(async () => button("断开").click());
    expect(mocks.disconnect).toHaveBeenCalledOnce();
    expect(container.querySelector<HTMLButtonElement>('[role="combobox"][aria-label="已配对遥控器"]')?.disabled).toBe(false);
  });

  it("offers a voice retry while degraded to button listening and keeps action configuration usable", async () => {
    const current = snapshot(); current.runtime.connectionState = "listening";
    current.runtime.lastError = "蓝牙语音连接失败，按键监听继续运行。";
    mocks.load.mockResolvedValue(current); mocks.refreshDevices.mockResolvedValue(current);
    await render();
    expect(container.textContent).toContain("按键监听中");
    expect(container.querySelector('[role="alert"]')?.textContent).toContain(current.runtime.lastError);
    expect(container.querySelector<HTMLButtonElement>('[role="combobox"][aria-label="确定动作"]')?.disabled).toBe(false);
    expect(button("断开").disabled).toBe(false); expect(button("重试语音").disabled).toBe(false);
    const connected = snapshot(); connected.runtime.connectionState = "connected";
    mocks.connect.mockResolvedValue(connected);
    await act(async () => button("重试语音").click());
    expect(mocks.connect).toHaveBeenCalledOnce();
    expect(container.querySelector('[role="alert"]')).toBeNull();
  });

  it.each([
    ["module", "先启用遥控器"], ["voice", "先启用语音输入"], ["connection", "语音连接就绪后"],
    ["receiving", "请先松开语音键"], ["legacy", "当前音频留样功能不可用"]
  ] as const)("explains why audio capture cannot be armed for %s", async (kind, reason) => {
    const current = audioCaptureSnapshot("idle");
    if (kind === "module") current.settings.enabled = false;
    if (kind === "voice") current.settings.voiceEnabled = false;
    if (kind === "connection") current.runtime.connectionState = "listening";
    if (kind === "receiving") current.runtime.voiceState = "receiving";
    if (kind === "legacy") delete current.audioCapture;
    mocks.load.mockResolvedValue(current); mocks.refreshDevices.mockResolvedValue(current);
    await render();
    expect(button("录制下一段").disabled).toBe(true);
    expect(container.querySelector('section[aria-label="音频留样"]')?.textContent).toContain(reason);
    expect(button("保存 WAV").disabled).toBe(true);
    expect(mocks.armAudioCapture).not.toHaveBeenCalled();
  });

  it("arms only on request and follows recording and ready snapshots without claiming a cancelled save succeeded", async () => {
    let notify!: () => void;
    mocks.subscribe.mockImplementation(async (listener: () => void) => { notify = listener; return () => {}; });
    const idle = audioCaptureSnapshot("idle");
    mocks.load.mockResolvedValue(idle); mocks.refreshDevices.mockResolvedValue(idle);
    await render();
    expect(mocks.armAudioCapture).not.toHaveBeenCalled(); expect(mocks.saveAudioCapture).not.toHaveBeenCalled();
    expect(container.querySelector('section[aria-label="音频留样"]')?.textContent).toContain("最长 60 秒");
    mocks.armAudioCapture.mockResolvedValue(audioCaptureSnapshot("armed"));
    await act(async () => button("录制下一段").click());
    expect(mocks.armAudioCapture).toHaveBeenCalledOnce();
    expect(container.textContent).toContain("等待下一段语音");
    expect(button("录制下一段").disabled).toBe(true); expect(button("保存 WAV").disabled).toBe(true);
    const recording = audioCaptureSnapshot("recording", 8000); recording.runtime.voiceState = "receiving";
    mocks.load.mockResolvedValue(recording); await act(async () => notify());
    const audioArea = container.querySelector('section[aria-label="音频留样"]')!;
    expect(audioArea.textContent).toContain("正在录制"); expect(audioArea.textContent).toContain("留样时长：0.5 秒");
    expect(button("保存 WAV").disabled).toBe(true); expect(button("取消录制").disabled).toBe(false);
    const ready = audioCaptureSnapshot("ready", 32000);
    mocks.load.mockResolvedValue(ready); await act(async () => notify());
    expect(audioArea.textContent).toContain("留样时长：2.0 秒");
    expect(audioArea.textContent).toContain("再次录制会替换内存中的旧音频");
    expect(button("保存 WAV").disabled).toBe(false);
    mocks.saveAudioCapture.mockResolvedValue(ready);
    await act(async () => button("保存 WAV").click());
    expect(mocks.saveAudioCapture).toHaveBeenCalledOnce();
    expect(audioArea.textContent).toContain("音频已留在内存"); expect(audioArea.textContent).toContain("留样时长：2.0 秒");
    expect(audioArea.textContent).not.toContain("保存位置"); expect(audioArea.textContent).not.toContain("保存成功");
  });

  it.each(["armed", "recording"] as const)("cancels %s audio capture without disconnecting or stopping normal voice", async (state) => {
    const current = audioCaptureSnapshot(state, state === "recording" ? 16000 : 0);
    current.runtime.voiceState = "receiving";
    mocks.load.mockResolvedValue(current); mocks.refreshDevices.mockResolvedValue(current);
    const cancelled = { ...current, audioCapture: audioCaptureSnapshot("idle").audioCapture };
    mocks.cancelAudioCapture.mockResolvedValue(cancelled);
    await render();
    expect(button("录制下一段").disabled).toBe(true); expect(button("保存 WAV").disabled).toBe(true);
    await act(async () => button("取消录制").click());
    expect(mocks.cancelAudioCapture).toHaveBeenCalledOnce();
    expect(container.querySelector('section[aria-label="音频留样"]')?.textContent).toContain("未录制");
    expect(container.textContent).toContain("等待遥控器音频");
    expect(mocks.disconnect).not.toHaveBeenCalled(); expect(mocks.updateSettings).not.toHaveBeenCalled();
  });

  it.each([
    ["limit", "已达到 60 秒上限"], ["interrupted", "本段录制因中断结束"]
  ] as const)("keeps %s audio savable after disconnect and shows a path only after native save returns one", async (endReason, detail) => {
    const current = audioCaptureSnapshot("ready", 32000);
    current.settings.enabled = false; current.settings.voiceEnabled = false;
    current.runtime.connectionState = "disconnected"; current.audioCapture!.endReason = endReason;
    mocks.load.mockResolvedValue(current); mocks.refreshDevices.mockResolvedValue(current);
    await render();
    expect(container.textContent).toContain(detail);
    expect(button("录制下一段").disabled).toBe(true); expect(button("保存 WAV").disabled).toBe(false);
    const savedPath = `C:\\Audio\\${"long-folder\\".repeat(8)}remote-voice.wav`;
    mocks.saveAudioCapture.mockResolvedValue({ ...current, audioCapture: { ...current.audioCapture!, savedPath } });
    await act(async () => button("保存 WAV").click());
    expect(container.querySelector('section[aria-label="音频留样"]')?.textContent).toContain(`保存位置：${savedPath}`);
    mocks.cancelAudioCapture.mockResolvedValue({ ...current, audioCapture: audioCaptureSnapshot("idle").audioCapture });
    await act(async () => button("清除音频").click());
    expect(mocks.cancelAudioCapture).toHaveBeenCalledOnce(); expect(button("保存 WAV").disabled).toBe(true);
    expect(container.querySelector('section[aria-label="音频留样"]')?.textContent).not.toContain("保存位置");
  });

  it("allows replacing ready audio only after displaying the in-memory replacement notice", async () => {
    const current = audioCaptureSnapshot("ready", 32000);
    mocks.load.mockResolvedValue(current); mocks.refreshDevices.mockResolvedValue(current);
    mocks.armAudioCapture.mockResolvedValue(audioCaptureSnapshot("armed"));
    await render();
    expect(container.textContent).toContain("再次录制会替换内存中的旧音频，请先保存需要保留的内容");
    expect(button("录制下一段").disabled).toBe(false);
    await act(async () => button("录制下一段").click());
    expect(mocks.armAudioCapture).toHaveBeenCalledOnce();
    expect(container.querySelector('section[aria-label="音频留样"]')?.textContent).toContain("等待下一段语音");
  });

  it.each([
    ["disabled", "已停用"], ["starting", "启动中"], ["listening", "接收中"], ["observed", "已收到"], ["error", "异常"]
  ] as const)("shows the independent full-button state %s without assuming a target key was received", async (state, label) => {
    const current = reportCaptureSnapshot(state);
    mocks.load.mockResolvedValue(current); mocks.refreshDevices.mockResolvedValue(current);
    await render();
    const group = container.querySelector('section[aria-label="完整按键支持"]')!;
    expect(group.querySelector("strong")?.textContent).toBe(label);
    expect(group.querySelector("details")?.textContent).toContain("本轮组件：尚未确认加载");
    expect(group.querySelector("details")?.textContent).toContain("接收组件：Rust 原生 DLL");
    expect(group.querySelector('p[role="status"]')).toBeNull();
    expect(mocks.updateSettings).not.toHaveBeenCalled();
  });

  it.each([
    ["missing", "当前完整按键支持组件不可用"], ["off", "先启用遥控器"], ["device", "先选择遥控器"]
  ] as const)("keeps full-button support unavailable for %s with a readable reason", async (kind, reason) => {
    const current = reportCaptureSnapshot("disabled"); delete current.settings.enhancedButtonsEnabled;
    if (kind === "missing") delete current.reportCapture;
    if (kind === "off") current.settings.enabled = false;
    if (kind === "device") current.settings.deviceId = null;
    mocks.load.mockResolvedValue(current); mocks.refreshDevices.mockResolvedValue(current);
    await render();
    const toggle = container.querySelector<HTMLButtonElement>('[role="switch"][aria-label="完整按键支持"]')!;
    expect(toggle.disabled).toBe(true); expect(toggle.getAttribute("aria-checked")).toBe("false");
    expect(container.querySelector('section[aria-label="完整按键支持"]')?.textContent).toContain(reason);
    await act(async () => toggle.click()); expect(mocks.updateSettings).not.toHaveBeenCalled();
  });

  it("uses the confirmed settings for full-button changes and preserves the prior toggle on save failure", async () => {
    const current = reportCaptureSnapshot("disabled"); current.settings.voiceEnabled = false;
    current.runtime.connectionState = "listening";
    mocks.load.mockResolvedValue(current); mocks.refreshDevices.mockResolvedValue(current);
    await render();
    const toggle = container.querySelector<HTMLButtonElement>('[role="switch"][aria-label="完整按键支持"]')!;
    expect(toggle.disabled).toBe(false); expect(toggle.getAttribute("aria-checked")).toBe("false");
    let resolveSettings!: (value: RemoteVoiceSnapshot) => void;
    mocks.updateSettings.mockImplementationOnce(() => new Promise((resolve) => { resolveSettings = resolve; }));
    await act(async () => toggle.click());
    expect(mocks.updateSettings).toHaveBeenCalledWith({ ...current.settings, enhancedButtonsEnabled: true });
    expect(toggle.disabled).toBe(true); expect(toggle.getAttribute("aria-checked")).toBe("false");
    expect(container.querySelector('section[aria-label="完整按键支持"]')?.textContent).toContain("请等待当前操作完成");
    const enabled: RemoteVoiceSnapshot = { ...current, settings: { ...current.settings, enhancedButtonsEnabled: true }, reportCapture: { ...current.reportCapture!, state: "starting" } };
    await act(async () => resolveSettings(enabled));
    expect(toggle.getAttribute("aria-checked")).toBe("true"); expect(toggle.disabled).toBe(false);
    expect(container.querySelector('section[aria-label="完整按键支持"]')?.textContent).toContain("启动中");
    mocks.updateSettings.mockRejectedValueOnce("完整按键设置保存失败。");
    await act(async () => toggle.click());
    expect(toggle.getAttribute("aria-checked")).toBe("true");
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("完整按键设置保存失败");
    expect(mocks.connect).not.toHaveBeenCalled(); expect(mocks.disconnect).not.toHaveBeenCalled();
  });

  it("reports only observed target buttons and keeps host and report counters in collapsed diagnostics", async () => {
    let notify!: () => void;
    mocks.subscribe.mockImplementation(async (listener: () => void) => { notify = listener; return () => {}; });
    const current = reportCaptureSnapshot("listening");
    current.buttons = [...current.buttons, { id: "back", label: "返回" }, { id: "volume_down", label: "音量减" }];
    current.reportCapture = { ...current.reportCapture!, componentLoaded: true, hostPid: 654321, reportCount: 777 };
    mocks.load.mockResolvedValue(current); mocks.refreshDevices.mockResolvedValue(current);
    await render();
    const group = container.querySelector('section[aria-label="完整按键支持"]')!;
    expect(group.querySelector('p[role="status"]')).toBeNull();
    expect(group.querySelector("details")?.open).toBe(false);
    const visibleCopy = group.cloneNode(true) as HTMLElement; visibleCopy.querySelector("details")?.remove();
    expect(visibleCopy.textContent).not.toContain("654321"); expect(visibleCopy.textContent).not.toContain("777");
    const observed: RemoteVoiceSnapshot = { ...current, reportCapture: { ...current.reportCapture!, state: "observed", observedButtons: ["back", "volume_down"] } };
    mocks.load.mockResolvedValue(observed); await act(async () => notify());
    expect(group.querySelector('p[role="status"]')?.textContent).toBe("已收到：返回、音量减");
    expect(group.textContent).not.toContain("动作成功");
  });

  it("renders all fourteen observed native-report button names from the snapshot plus the voice label", async () => {
    const current = reportCaptureSnapshot("observed");
    current.buttons = [
      { id: "back", label: "返回" }, { id: "ok", label: "确认" }, { id: "tv", label: "设备电视入口" },
      { id: "home", label: "主页" }, { id: "right", label: "右" }, { id: "left", label: "左" },
      { id: "down", label: "下" }, { id: "up", label: "上" }, { id: "menu", label: "菜单" },
      { id: "power", label: "电源" }, { id: "volume_mute", label: "静音" },
      { id: "volume_up", label: "音量加" }, { id: "volume_down", label: "音量减" }
    ];
    current.reportCapture = { ...current.reportCapture!, observedButtons: [...current.buttons.map((button) => button.id), "voice"],
      componentLoaded: true, backend: "native_rust", reportCount: 14 };
    current.runtime.lastButton = "voice";
    mocks.load.mockResolvedValue(current); mocks.refreshDevices.mockResolvedValue(current);
    await render();
    const group = container.querySelector('section[aria-label="完整按键支持"]')!;
    expect(group.querySelector('p[role="status"]')?.textContent).toBe(`已收到：${current.buttons.map((button) => button.label).join("、")}、语音`);
    expect(group.textContent).toContain("管理员权限");
    expect(group.querySelector("details")?.textContent).toContain("接收组件：Rust 原生 DLL");
    const primaryCopy = group.cloneNode(true) as HTMLElement; primaryCopy.querySelector("details")?.remove();
    expect(primaryCopy.textContent).not.toContain("Rust 原生 DLL");
    expect(container.textContent).toContain("最近按键：语音");
    expect(container.textContent).not.toContain("全部按键验证通过");
    expect(mocks.updateSettings).not.toHaveBeenCalled();
  });

  it.each([null, undefined])("keeps a legacy unconfirmed receiver identity %s instead of assuming a native DLL", async (backend) => {
    const current = reportCaptureSnapshot("disabled"); current.reportCapture!.backend = backend;
    mocks.load.mockResolvedValue(current); mocks.refreshDevices.mockResolvedValue(current);
    await render();
    const group = container.querySelector('section[aria-label="完整按键支持"]')!;
    expect(group.querySelector("details")?.textContent).toContain("接收组件：尚未确认");
    expect(group.querySelector("details")?.textContent).toContain("接管模式：尚未确认");
    expect(group.querySelector("details")?.textContent).toContain("已屏蔽报告数：尚未确认");
    expect(group.querySelector("strong")?.textContent).toBe("已停用");
    expect(group.querySelector('p[role="status"]')).toBeNull();
    expect(group.textContent).not.toContain("Rust 原生 DLL");
  });

  it("retains the loaded-component distinction after disabling full-button reception", async () => {
    const current = reportCaptureSnapshot("listening"); current.reportCapture!.componentLoaded = true;
    mocks.load.mockResolvedValue(current); mocks.refreshDevices.mockResolvedValue(current);
    const stopped: RemoteVoiceSnapshot = { ...current, settings: { ...current.settings, enhancedButtonsEnabled: false }, reportCapture: { ...current.reportCapture!, state: "disabled" } };
    mocks.updateSettings.mockResolvedValue(stopped);
    await render();
    await act(async () => container.querySelector<HTMLButtonElement>('[role="switch"][aria-label="完整按键支持"]')!.click());
    const group = container.querySelector('section[aria-label="完整按键支持"]')!;
    expect(group.querySelector("strong")?.textContent).toBe("已停用");
    expect(group.textContent).toContain("接管已停止；本轮加载的组件可能仍驻留至设备宿主退出");
    expect(group.querySelector("details")?.textContent).toContain("本轮组件：已加载");
    expect(group.textContent).not.toContain("已卸载");
    expect(mocks.updateSettings).toHaveBeenCalledWith({ ...current.settings, enhancedButtonsEnabled: false });
  });

  it.each([0, 7])("keeps exclusive capture mode separate from actual suppressed reports (%s)", async (suppressedReportCount) => {
    const current = reportCaptureSnapshot(suppressedReportCount === 0 ? "listening" : "observed");
    current.reportCapture = { ...current.reportCapture!, captureMode: "exclusive", suppressedReportCount,
      reportCount: 999, componentLoaded: true, observedButtons: suppressedReportCount > 0 ? ["ok"] : [] };
    current.actions = [{ id: "none", label: "不绑定动作" }, { id: "backspace", label: "退格键" }];
    mocks.load.mockResolvedValue(current); mocks.refreshDevices.mockResolvedValue(current);
    await render();
    const group = container.querySelector('section[aria-label="完整按键支持"]')!;
    expect(group.querySelector("details")?.textContent).toContain("接管模式：独占接管");
    const counter = [...group.querySelectorAll("details p")].find((value) => value.textContent?.startsWith("已屏蔽报告数："));
    expect(counter?.textContent).toBe(`已屏蔽报告数：${suppressedReportCount}`);
    const mainCopy = group.cloneNode(true) as HTMLElement; mainCopy.querySelector("details")?.remove();
    expect(mainCopy.textContent).not.toContain("已屏蔽");
    expect(mainCopy.textContent).not.toContain("已接管成功");
    if (suppressedReportCount === 0) expect(group.querySelector('p[role="status"]')).toBeNull();
    expect(container.querySelector<HTMLButtonElement>('[role="combobox"][aria-label="确定动作"]')?.textContent).toBe("不绑定动作");
    expect(mocks.updateSettings).not.toHaveBeenCalled();
  });

  it("keeps a long full-button error separate from voice and action errors", async () => {
    const current = reportCaptureSnapshot("error"); current.runtime.inputState = "observed";
    current.runtime.actionError = "基础按键动作未能完成。";
    const error = `完整按键组件加载失败：${"设备宿主暂不可用。".repeat(50)}`;
    current.reportCapture!.error = error;
    mocks.load.mockResolvedValue(current); mocks.refreshDevices.mockResolvedValue(current);
    await render();
    const group = container.querySelector('section[aria-label="完整按键支持"]')!;
    expect(group.querySelector('[role="alert"]')?.textContent).toBe(error);
    expect([...container.querySelectorAll('[role="alert"]')].map((notice) => notice.textContent)).toContain("按键动作：基础按键动作未能完成。");
    const voiceStatus = [...container.querySelectorAll("strong")].find((value) => value.parentElement?.firstElementChild?.textContent === "语音状态");
    expect(voiceStatus?.textContent).toBe("已观察输入法响应");
    expect(mocks.updateSettings).not.toHaveBeenCalled();
  });

  it.each([
    ["holding", "正在长按"], ["cancelled", "已取消"], ["triggered", "已触发"]
  ] as const)("renders the backend shutdown state %s without executing a system action", async (status, label) => {
    const current = snapshot(); current.runtime.shutdownState = status;
    mocks.load.mockResolvedValue(current); mocks.refreshDevices.mockResolvedValue(current);
    await render();
    expect(container.textContent).toContain(label);
    expect(mocks.updateSettings).not.toHaveBeenCalled(); expect(mocks.connect).not.toHaveBeenCalled();
  });
});

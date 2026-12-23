// @vitest-environment jsdom
import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import App from "../../src/app/App";
import type { OverviewBackendSnapshot } from "../../src/app/overviewModel";

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

function snapshot(count: number): OverviewBackendSnapshot {
  return {
    version: "0.1.0", serviceState: "running", startupEnabled: false, hotkeys: [],
    statistics: { todayTriggers: count, weekTriggers: count, monthTriggers: count, savedSecondsThisMonth: 0 }
  };
}

describe("overview usage refresh", () => {
  let root: Root;
  let host: HTMLDivElement;
  let reads: { resolve: (value: OverviewBackendSnapshot) => void; reject: (reason: Error) => void }[];

  beforeEach(async () => {
    reads = [];
    vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} });
    vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener() {}, removeEventListener() {} }));
    mockIPC((command) => {
      if (command === "get_overview_view_model") {
        return new Promise<OverviewBackendSnapshot>((resolve, reject) => reads.push({ resolve, reject }));
      }
      if (command === "get_quick_launch_snapshot") {
        return { pinnedApps: [], discoveredApps: [], toolMenu: { layout: "wheel", keepOpenOnKeyRelease: false } };
      }
      return null;
    }, { shouldMockEvents: true });
    window.history.replaceState(null, "", "#overview");
    host = document.createElement("div");
    document.body.append(host);
    root = createRoot(host);
    await act(async () => root.render(<App />));
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    host.remove();
    clearMocks();
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  function today() {
    return host.querySelector('[aria-label="使用统计"] strong')?.textContent;
  }

  it("coalesces 20 notifications during a read and displays the trailing snapshot", async () => {
    expect(reads).toHaveLength(1);
    await act(async () => reads[0].resolve(snapshot(1)));
    expect(today()).toBe("1");
    await act(async () => {
      for (let i = 0; i < 20; i++) await emit("usage://statistics-changed");
    });
    expect(reads).toHaveLength(2);
    vi.spyOn(console, "error").mockImplementation(() => {});
    await act(async () => reads[1].reject(new Error("temporary read failure")));
    expect(reads).toHaveLength(3);
    expect(today()).toBe("1");
    await act(async () => reads[2].resolve(snapshot(21)));
    expect(today()).toBe("21");
  });

  it("refreshes immediately on returning to overview and ignores the superseded read", async () => {
    await act(async () => emit("usage://statistics-changed"));
    for (const label of ["快捷键", "概览"]) {
      const button = Array.from(host.querySelectorAll<HTMLButtonElement>("nav button"))
        .find((item) => item.textContent === label);
      expect(button).toBeDefined();
      await act(async () => button!.click());
    }
    expect(reads).toHaveLength(2);
    await act(async () => reads[1].resolve(snapshot(12)));
    await act(async () => reads[0].resolve(snapshot(1)));
    expect(reads).toHaveLength(2);
    expect(today()).toBe("12");
  });

  it("drops queued work on unmount", async () => {
    await act(async () => emit("usage://statistics-changed"));
    await act(async () => root.render(null));
    await act(async () => reads[0].resolve(snapshot(1)));
    expect(reads).toHaveLength(1);
  });

  it("retries from the overview error state after the last read fails", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    await act(async () => reads[0].reject(new Error("could not read overview")));
    const retry = Array.from(host.querySelectorAll<HTMLButtonElement>("button"))
      .find((item) => item.textContent === "重试");
    expect(retry).toBeDefined();
    await act(async () => retry!.click());
    expect(reads).toHaveLength(2);
    await act(async () => reads[1].resolve(snapshot(34)));
    expect(today()).toBe("34");
  });
});

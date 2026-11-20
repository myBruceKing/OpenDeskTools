// @vitest-environment jsdom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { RangeNumberField } from "../../src/components/primitives/Field";

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

describe("RangeNumberField", () => {
  let host: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    host = document.createElement("div");
    document.body.append(host);
    root = createRoot(host);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    document.body.replaceChildren();
  });

  it("updates continuously from the slider and clamps direct numeric input", async () => {
    const onChange = vi.fn();
    await act(async () => {
      root.render(
        <RangeNumberField
          label="背景遮罩"
          value={24}
          min={0}
          max={100}
          unit="%"
          onChange={onChange}
        />
      );
    });

    const slider = host.querySelector('[aria-label="背景遮罩滑杆"]') as HTMLInputElement;
    const number = host.querySelector('[aria-label="背景遮罩数值"]') as HTMLInputElement;

    await act(async () => {
      setInputValue(slider, "100");
      slider.dispatchEvent(new Event("change", { bubbles: true }));
      slider.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(onChange).not.toHaveBeenCalled();

    await act(async () => {
      slider.dispatchEvent(new Event("pointerup", { bubbles: true }));
    });
    expect(onChange).toHaveBeenCalledWith(100);

    await act(async () => {
      number.focus();
      setInputValue(number, "132");
      number.dispatchEvent(new Event("input", { bubbles: true }));
      number.dispatchEvent(new Event("change", { bubbles: true }));
      number.blur();
    });
    expect(onChange).toHaveBeenLastCalledWith(100);
    expect(number.value).toBe("100");
  });

  it("cancels numeric draft edits on Escape without committing the discarded value", async () => {
    const onChange = vi.fn();
    await act(async () => {
      root.render(
        <RangeNumberField
          label="背景遮罩"
          value={24}
          min={0}
          max={100}
          unit="%"
          onChange={onChange}
        />
      );
    });

    const number = host.querySelector('[aria-label="背景遮罩数值"]') as HTMLInputElement;
    await act(async () => {
      number.focus();
      setInputValue(number, "88");
      number.dispatchEvent(new Event("input", { bubbles: true }));
      number.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await act(async () => {
      number.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });

    expect(onChange).not.toHaveBeenCalled();
    expect(number.value).toBe("24");
  });

  it("reverts to the persisted value and allows retry when async save fails", async () => {
    const onChange = vi.fn<(_: number) => Promise<boolean>>()
      .mockResolvedValueOnce(false)
      .mockResolvedValueOnce(true);

    await act(async () => {
      root.render(
        <RangeNumberField
          label="关机长按时长"
          value={3}
          min={2}
          max={10}
          unit="秒"
          onChange={onChange}
        />
      );
    });

    const number = host.querySelector('[aria-label="关机长按时长数值"]') as HTMLInputElement;
    await act(async () => {
      number.focus();
      setInputValue(number, "10");
      number.dispatchEvent(new Event("input", { bubbles: true }));
      number.dispatchEvent(new Event("change", { bubbles: true }));
      number.blur();
    });
    expect(onChange).toHaveBeenCalledTimes(1);
    expect(onChange).toHaveBeenLastCalledWith(10);
    expect(number.value).toBe("3");

    await act(async () => {
      number.focus();
      setInputValue(number, "10");
      number.dispatchEvent(new Event("input", { bubbles: true }));
      number.dispatchEvent(new Event("change", { bubbles: true }));
      number.blur();
    });
    expect(onChange).toHaveBeenCalledTimes(2);
    expect(onChange).toHaveBeenLastCalledWith(10);
  });
});

function setInputValue(input: HTMLInputElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  setter?.call(input, value);
}

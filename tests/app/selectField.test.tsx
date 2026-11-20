// @vitest-environment jsdom
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { SelectField, positionSelectPopup } from "../../src/components/primitives/SelectField";

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
let container: HTMLDivElement;
let root: Root;
let anchor: DOMRect;
const change = vi.fn();
const trigger = () => container.querySelector<HTMLButtonElement>('[role="combobox"]')!;
const popup = () => document.querySelector<HTMLElement>('[role="listbox"]');
const key = async (value: string) => { await act(async () => trigger().dispatchEvent(new KeyboardEvent("keydown", { key: value, bubbles: true }))); };
const options = <><option>7 天</option><option disabled>30 天</option><option value="forever">永久保留</option></>;

function ControlledField({ disabled = false }: { disabled?: boolean }) {
  const [value, setValue] = useState("7 天");
  return <label><span>保留天数</span><SelectField aria-label="保留天数" name="retention" value={value} disabled={disabled} onChange={(event) => {
    change({ target: event.target.tagName, currentTarget: event.currentTarget.tagName, value: event.target.value });
    setValue(event.target.value);
  }}>{options}</SelectField></label>;
}

beforeEach(() => {
  container = document.createElement("div"); document.body.appendChild(container); root = createRoot(container);
  anchor = new DOMRect(100, 200, 320, 36);
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
    return this.getAttribute("role") === "combobox" ? anchor : new DOMRect(0, 0, 1000, 700);
  });
  change.mockClear();
});
afterEach(() => { act(() => root.unmount()); container.remove(); vi.restoreAllMocks(); });

describe("SelectField accessible popup", () => {
  it("opens a same-width themed listbox and commits a mouse selection using the native change contract", async () => {
    await act(async () => root.render(<div data-theme="dark"><ControlledField /></div>));
    await act(async () => { trigger().focus(); trigger().click(); });
    expect(trigger().getAttribute("aria-expanded")).toBe("true");
    expect(popup()?.style.width).toBe("320px");
    expect(popup()?.style.left).toBe("100px");
    expect(popup()?.dataset.theme).toBe("dark");
    const option = popup()!.querySelectorAll<HTMLElement>('[role="option"]')[2];
    await act(async () => option.click());
    expect(change).toHaveBeenCalledWith({ target: "SELECT", currentTarget: "SELECT", value: "forever" });
    expect(trigger().textContent).toBe("永久保留");
    expect(popup()).toBeNull();
    expect(document.activeElement).toBe(trigger());
  });

  it("navigates enabled options without saving until Enter or Space, and supports Home/End/Escape", async () => {
    await act(async () => root.render(<ControlledField />));
    act(() => trigger().focus());
    await key(" ");
    await key("ArrowDown");
    expect(trigger().getAttribute("aria-activedescendant")).toMatch(/-2$/);
    expect(change).not.toHaveBeenCalled();
    await key("Home"); expect(trigger().getAttribute("aria-activedescendant")).toMatch(/-0$/);
    await key("End"); expect(trigger().getAttribute("aria-activedescendant")).toMatch(/-2$/);
    await key("Escape"); expect(popup()).toBeNull(); expect(change).not.toHaveBeenCalled();
    await key("ArrowDown"); await key("End"); await key("Enter");
    expect(change).toHaveBeenCalledOnce();
    expect(trigger().textContent).toBe("永久保留");
  });

  it("keeps implicit option text values, label clicks, and form values compatible", async () => {
    await act(async () => root.render(<form><label><span>期限</span><SelectField aria-label="期限" name="retention" defaultValue="7 天">{options}</SelectField></label></form>));
    await act(async () => container.querySelector("label > span")!.dispatchEvent(new MouseEvent("click", { bubbles: true })));
    expect(document.activeElement).toBe(trigger());
    expect(popup()).not.toBeNull();
    await key("End"); await key(" ");
    expect(new FormData(container.querySelector("form")!).get("retention")).toBe("forever");
    const native = container.querySelector("select")!;
    await act(async () => { native.value = "7 天"; native.dispatchEvent(new Event("change", { bubbles: true })); });
    expect(trigger().textContent).toBe("7 天");
  });

  it("ignores held Enter/Space repeats while keeping arrow-key repeat navigation", async () => {
    await act(async () => root.render(<ControlledField />));
    await key("Enter");
    await act(async () => trigger().dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", repeat: true, bubbles: true })));
    expect(popup()).not.toBeNull(); expect(change).not.toHaveBeenCalled();
    await act(async () => trigger().dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", repeat: true, bubbles: true })));
    expect(trigger().getAttribute("aria-activedescendant")).toMatch(/-2$/);
    await key(" "); expect(popup()).toBeNull(); expect(change).toHaveBeenCalledOnce();
    await act(async () => trigger().dispatchEvent(new KeyboardEvent("keydown", { key: " ", repeat: true, bubbles: true })));
    expect(popup()).toBeNull();
  });

  it("reconciles a removed or disabled active option without closing on equivalent option renders", async () => {
    const renderOptions = async (disabled = false, removed = false) => act(async () => root.render(
      <SelectField aria-label="测试选项" value="a"><option value="a">A</option>{!removed && <option value="b" disabled={disabled}>B</option>}</SelectField>
    ));
    await renderOptions(); await key("Enter"); await key("End");
    expect(trigger().getAttribute("aria-activedescendant")).toMatch(/-1$/);
    await renderOptions();
    expect(popup()).not.toBeNull(); expect(trigger().getAttribute("aria-activedescendant")).toMatch(/-1$/);
    await renderOptions(true);
    expect(trigger().getAttribute("aria-activedescendant")).toMatch(/-0$/);
    await renderOptions(false); await key("End"); await renderOptions(false, true);
    const activeId = trigger().getAttribute("aria-activedescendant")!;
    expect(document.getElementById(activeId)?.getAttribute("aria-disabled")).not.toBe("true");
    expect(document.getElementById(activeId)?.textContent).toBe("A");
  });

  it("closes on outside pointer, blur, and Tab while preserving ordinary tab navigation", async () => {
    await act(async () => root.render(<ControlledField />));
    await act(async () => trigger().click());
    await act(async () => document.body.dispatchEvent(new Event("pointerdown", { bubbles: true })));
    expect(popup()).toBeNull();
    await key("Enter"); await act(async () => window.dispatchEvent(new Event("blur")));
    expect(popup()).toBeNull();
    await key("Enter");
    const tab = new KeyboardEvent("keydown", { key: "Tab", bubbles: true, cancelable: true });
    await act(async () => trigger().dispatchEvent(tab));
    expect(tab.defaultPrevented).toBe(false); expect(popup()).toBeNull();
  });

  it("repositions after parent scrolling, keeps its own scroll open, and closes when the anchor leaves view", async () => {
    await act(async () => root.render(<ControlledField />));
    await act(async () => trigger().click());
    anchor = new DOMRect(100, 150, 320, 36);
    await act(async () => container.dispatchEvent(new Event("scroll", { bubbles: true })));
    expect(popup()?.style.top).toBe("190px");
    await act(async () => popup()!.dispatchEvent(new Event("scroll", { bubbles: true })));
    expect(popup()).not.toBeNull();
    anchor = new DOMRect(100, -50, 320, 36);
    await act(async () => container.dispatchEvent(new Event("scroll", { bubbles: true })));
    expect(popup()).toBeNull();
  });

  it("does not open when disabled and closes an open list when the control becomes disabled", async () => {
    await act(async () => root.render(<ControlledField disabled />));
    await act(async () => trigger().click()); expect(popup()).toBeNull();
    await act(async () => root.render(<ControlledField />)); await key("Enter"); expect(popup()).not.toBeNull();
    await act(async () => root.render(<ControlledField disabled />));
    expect(popup()).toBeNull(); expect(trigger().disabled).toBe(true); expect(change).not.toHaveBeenCalled();
  });
});

describe("positionSelectPopup", () => {
  it("preserves both trigger edges at normal width and flips above the lower viewport edge", () => {
    const result = positionSelectPopup({ left: 500, top: 600, bottom: 636, width: 320 }, { width: 1000, height: 700 }, 180);
    expect(result).toEqual({ left: 500, top: 416, width: 320, maxHeight: 280 });
    expect(result.left + result.width).toBe(820);
  });
  it("keeps a wide popup inside the viewport and bounds its scrolling height", () => {
    const result = positionSelectPopup({ left: 500, top: 30, bottom: 66, width: 600 }, { width: 640, height: 360 }, 1000);
    expect(result).toEqual({ left: 32, top: 70, width: 600, maxHeight: 280 });
  });
});

import { Checkmark16Regular, ChevronDown16Regular } from "@fluentui/react-icons";
import {
  Children, Fragment, isValidElement, useCallback, useEffect, useId, useLayoutEffect, useRef, useState,
  type CSSProperties, type KeyboardEvent, type ReactNode, type SelectHTMLAttributes
} from "react";
import { createPortal } from "react-dom";
import styles from "./SelectField.module.css";

type SelectOption = { value: string; label: string; disabled: boolean };
type PopupPosition = { left: number; top: number; width: number; maxHeight: number; theme?: string };
const useFieldLayoutEffect = typeof window === "undefined" ? useEffect : useLayoutEffect;

function optionText(children: ReactNode): string {
  return Children.toArray(children).map((child) => {
    if (typeof child === "string" || typeof child === "number") return String(child);
    return isValidElement<{ children?: ReactNode }>(child) ? optionText(child.props.children) : "";
  }).join("");
}

function selectOptions(children: ReactNode, groupDisabled = false): SelectOption[] {
  return Children.toArray(children).flatMap((child) => {
    if (!isValidElement<{ children?: ReactNode; value?: string | number; label?: string; disabled?: boolean }>(child)) return [];
    if (child.type === Fragment || child.type === "optgroup") {
      return selectOptions(child.props.children, groupDisabled || Boolean(child.props.disabled));
    }
    if (child.type !== "option") return [];
    const text = optionText(child.props.children);
    return [{ value: String(child.props.value ?? text), label: child.props.label ?? text, disabled: groupDisabled || Boolean(child.props.disabled) }];
  });
}

export function positionSelectPopup(
  anchor: { left: number; top: number; bottom: number; width: number },
  viewport: { width: number; height: number },
  contentHeight: number
): Omit<PopupPosition, "theme"> {
  const gap = 4;
  const edge = 8;
  const width = Math.min(anchor.width, viewport.width - edge * 2);
  const below = viewport.height - anchor.bottom - gap - edge;
  const above = anchor.top - gap - edge;
  const preferredHeight = Math.min(contentHeight, 280);
  const opensBelow = below >= Math.min(preferredHeight, 120) || below >= above;
  const maxHeight = Math.max(0, Math.min(280, opensBelow ? below : above));
  return {
    left: Math.max(edge, Math.min(anchor.left, viewport.width - edge - width)),
    top: opensBelow ? anchor.bottom + gap : anchor.top - gap - Math.min(preferredHeight, maxHeight),
    width,
    maxHeight
  };
}

export function SelectField({ className = "", children, disabled = false, value, defaultValue, onChange, ...props }: SelectHTMLAttributes<HTMLSelectElement>) {
  const options = selectOptions(children);
  const optionSignature = JSON.stringify(options.map((option) => [option.value, option.disabled]));
  const previousOptions = useRef(optionSignature);
  const [uncontrolledValue, setUncontrolledValue] = useState(String(defaultValue ?? options[0]?.value ?? ""));
  const selectedValue = value === undefined ? uncontrolledValue : String(value);
  const selectedIndex = options.findIndex((option) => option.value === selectedValue);
  const selected = options[selectedIndex] ?? options[0];
  const [open, setOpen] = useState(false);
  const [activeIndex, setActiveIndex] = useState(-1);
  const [position, setPosition] = useState<PopupPosition | null>(null);
  const nativeRef = useRef<HTMLSelectElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const popupRef = useRef<HTMLDivElement>(null);
  const typeahead = useRef({ text: "", time: 0 });
  const listId = useId();
  const label = props["aria-label"] ?? props.name ?? "选择选项";

  const close = useCallback((restoreFocus = false) => {
    setOpen(false);
    setPosition(null);
    typeahead.current.text = "";
    if (restoreFocus) triggerRef.current?.focus();
  }, []);

  const openList = (edge?: "first" | "last") => {
    if (disabled) return;
    const enabledIndexes = options.flatMap((option, index) => option.disabled ? [] : [index]);
    const initial = edge === "last" ? enabledIndexes[enabledIndexes.length - 1] : edge === "first" ? enabledIndexes[0]
      : selectedIndex >= 0 && !options[selectedIndex].disabled ? selectedIndex : enabledIndexes[0];
    setActiveIndex(initial ?? -1);
    setOpen(true);
  };

  const updatePosition = useCallback(() => {
    const trigger = triggerRef.current;
    const popup = popupRef.current;
    if (!trigger || !popup) return;
    const rect = trigger.getBoundingClientRect();
    let visibleTop = 0;
    let visibleBottom = window.innerHeight;
    for (let parent = trigger.parentElement; parent; parent = parent.parentElement) {
      if (/(auto|scroll|hidden|clip)/.test(window.getComputedStyle(parent).overflowY)) {
        const bounds = parent.getBoundingClientRect();
        visibleTop = Math.max(visibleTop, bounds.top);
        visibleBottom = Math.min(visibleBottom, bounds.bottom);
      }
    }
    if (rect.bottom <= visibleTop || rect.top >= visibleBottom) { close(); return; }
    popup.style.width = `${Math.min(rect.width, window.innerWidth - 16)}px`;
    setPosition({
      ...positionSelectPopup(rect, { width: window.innerWidth, height: window.innerHeight }, popup.scrollHeight + popup.offsetHeight - popup.clientHeight),
      theme: trigger.closest<HTMLElement>("[data-theme]")?.dataset.theme
    });
  }, [close]);

  useFieldLayoutEffect(() => {
    if (open) updatePosition();
  }, [open, children, updatePosition]);

  useFieldLayoutEffect(() => {
    const changed = previousOptions.current !== optionSignature;
    previousOptions.current = optionSignature;
    if (open && changed) setActiveIndex(selectedIndex >= 0 && !options[selectedIndex].disabled
      ? selectedIndex : options.findIndex((option) => !option.disabled));
  }, [open, optionSignature, selectedIndex]);

  useEffect(() => {
    if (disabled) close();
  }, [close, disabled]);

  useEffect(() => {
    if (!open) return;
    const outside = (event: Event) => {
      const target = event.target as Node;
      if (!triggerRef.current?.contains(target) && !popupRef.current?.contains(target)) close();
    };
    const viewportChanged = (event: Event) => {
      if (!popupRef.current?.contains(event.target as Node)) updatePosition();
    };
    const hidden = () => { if (document.visibilityState === "hidden") close(); };
    const blurred = () => close();
    document.addEventListener("pointerdown", outside, true);
    document.addEventListener("click", outside, true);
    document.addEventListener("visibilitychange", hidden);
    window.addEventListener("blur", blurred);
    window.addEventListener("resize", updatePosition);
    window.addEventListener("scroll", viewportChanged, true);
    return () => {
      document.removeEventListener("pointerdown", outside, true);
      document.removeEventListener("click", outside, true);
      document.removeEventListener("visibilitychange", hidden);
      window.removeEventListener("blur", blurred);
      window.removeEventListener("resize", updatePosition);
      window.removeEventListener("scroll", viewportChanged, true);
    };
  }, [close, open, updatePosition]);

  useFieldLayoutEffect(() => {
    if (open && activeIndex >= 0) popupRef.current?.querySelector<HTMLElement>(`[data-option-index="${activeIndex}"]`)?.scrollIntoView?.({ block: "nearest" });
  }, [activeIndex, open, position?.top, position?.maxHeight]);

  const choose = (index: number) => {
    const option = options[index];
    if (!option || option.disabled || disabled) return;
    close(true);
    if (option.value === selected?.value) return;
    const native = nativeRef.current;
    if (!native) return;
    native.value = option.value;
    native.dispatchEvent(new Event("change", { bubbles: true }));
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLButtonElement>) => {
    if (event.key === "Escape" && open) {
      event.preventDefault(); event.stopPropagation(); close(true); return;
    }
    if (event.key === "Tab") { if (open) close(); return; }
    if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      if (event.repeat) return;
      if (open) choose(activeIndex); else openList();
      return;
    }
    if (["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) {
      event.preventDefault();
      if (!open) { openList(event.key === "Home" ? "first" : event.key === "End" ? "last" : undefined); return; }
      const indexes = options.flatMap((option, index) => option.disabled ? [] : [index]);
      const current = indexes.indexOf(activeIndex);
      const next = event.key === "Home" ? 0 : event.key === "End" ? indexes.length - 1
        : Math.min(indexes.length - 1, Math.max(0, current + (event.key === "ArrowDown" ? 1 : -1)));
      setActiveIndex(indexes[next] ?? -1);
      return;
    }
    if (event.key.length === 1 && !event.ctrlKey && !event.altKey && !event.metaKey) {
      const now = Date.now();
      typeahead.current.text = (now - typeahead.current.time < 700 ? typeahead.current.text : "") + event.key.toLocaleLowerCase();
      typeahead.current.time = now;
      const match = options.findIndex((option) => !option.disabled && option.label.toLocaleLowerCase().startsWith(typeahead.current.text));
      if (match >= 0) { event.preventDefault(); setActiveIndex(match); setOpen(true); }
    }
  };

  const popupStyle: CSSProperties = position
    ? { left: position.left, top: position.top, width: position.width, maxHeight: position.maxHeight }
    : { left: 0, top: 0, width: 0, visibility: "hidden" };
  return (
    <span className={[styles.selectRoot, className].filter(Boolean).join(" ")}>
      <select {...props} id={undefined} ref={nativeRef} className={styles.nativeSelect} value={value} defaultValue={defaultValue} disabled={disabled} aria-hidden="true" tabIndex={-1} onClick={(event) => {
        event.preventDefault();
        triggerRef.current?.focus();
        openList();
        props.onClick?.(event);
      }} onChange={(event) => {
        if (value === undefined) setUncontrolledValue(event.currentTarget.value);
        onChange?.(event);
      }}>{children}</select>
      <button ref={triggerRef} id={props.id} type="button" className={styles.trigger} role="combobox" disabled={disabled}
        aria-label={label} aria-labelledby={props["aria-labelledby"]} aria-describedby={props["aria-describedby"]}
        aria-expanded={open} aria-controls={open ? listId : undefined} aria-haspopup="listbox" aria-required={props.required}
        aria-activedescendant={open && activeIndex >= 0 ? `${listId}-${activeIndex}` : undefined}
        onKeyDown={handleKeyDown} onClick={() => open ? close() : openList()} onBlur={(event) => {
          if (event.relatedTarget && !popupRef.current?.contains(event.relatedTarget as Node)) close();
        }}>
        <span className={styles.value}>{selected?.label ?? "—"}</span><ChevronDown16Regular className={styles.chevron} aria-hidden="true" />
      </button>
      {open && createPortal(
        <div ref={popupRef} id={listId} role="listbox" aria-label={label} className={styles.popup} style={popupStyle} data-theme={position?.theme}>
          {options.map((option, index) => (
            <div id={`${listId}-${index}`} key={`${option.value}-${index}`} role="option" aria-selected={option.value === selected?.value} aria-disabled={option.disabled || undefined}
              data-option-index={index} className={[styles.option, index === activeIndex ? styles.active : "", option.value === selected?.value ? styles.selected : ""].filter(Boolean).join(" ")}
              onPointerMove={() => { if (!option.disabled) setActiveIndex(index); }} onMouseDown={(event) => event.preventDefault()} onClick={() => choose(index)}>
              <span>{option.label}</span><span className={styles.check} aria-hidden="true">{option.value === selected?.value ? <Checkmark16Regular /> : null}</span>
            </div>
          ))}
        </div>, triggerRef.current?.closest('[role="dialog"]') ?? document.body
      )}
    </span>
  );
}

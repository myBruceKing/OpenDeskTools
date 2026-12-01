import { isRecord } from "./tauriPayload";

export type ClipboardItemKind = "text" | "image" | "files";
export type ClipboardDisplayCategory = "text" | "image" | "files";

export type ClipboardSettings = {
  retentionDays: 7 | 30 | 90 | 365 | null;
  maxItems: number;
  ignoredApps: string[];
  historyReuseStrategy: "promote" | "keep";
  sensitiveRules: string[];
};

export type ClipboardMonitoringState = "paused" | "running" | "unavailable";

export type ClipboardHistoryQuery = {
  scope: "all" | "favorites";
  search?: string | null;
  limit?: number | null;
};

export type ClipboardHistoryItem = {
  id: string;
  revision: number;
  kind: ClipboardItemKind;
  textContent: string | null;
  sourceApplication: string | null;
  sourceProcess: string | null;
  capturedAtMs: number;
  byteSize: number;
  isFavorite: boolean;
  sourceIconAvailable: boolean;
  fileCount?: number | null;
  fileNames?: string[] | null;
  displayCategory?: ClipboardDisplayCategory;
};

export type ClipboardHistoryResult = {
  items: ClipboardHistoryItem[];
  totalCount: number;
  monitoring: ClipboardMonitoringState;
  surfaceActive: boolean;
  inputAvailable: boolean;
  settings?: ClipboardSettings;
};

export type ClipboardItemActionResult = {
  action: "copied" | "input";
  clipboardUpdated: true;
};

export type ClipboardSurfaceCloseResult = {
  closed: true;
  inputAvailable: false;
};

function requiredString(record: Record<string, unknown>, key: string) {
  const value = record[key];
  if (typeof value !== "string" || value.length === 0) {
    throw new Error(`Invalid clipboard payload field: ${key}`);
  }
  return value;
}

function canonicalPositiveI64(record: Record<string, unknown>, key: string) {
  const value = requiredString(record, key);
  if (!/^[1-9]\d*$/.test(value) || BigInt(value) > 9_223_372_036_854_775_807n) {
    throw new Error(`Invalid clipboard payload field: ${key}`);
  }
  return value;
}

function nullableString(record: Record<string, unknown>, key: string) {
  const value = record[key];
  if (value !== null && typeof value !== "string") {
    throw new Error(`Invalid clipboard payload field: ${key}`);
  }
  return value as string | null;
}

function nonNegativeInteger(record: Record<string, unknown>, key: string) {
  const value = record[key];
  if (!Number.isSafeInteger(value) || Number(value) < 0) {
    throw new Error(`Invalid clipboard payload field: ${key}`);
  }
  return Number(value);
}

function parseFileMetadata(value: Record<string, unknown>, kind: ClipboardItemKind) {
  const fileCount = value.fileCount == null ? null : nonNegativeInteger(value, "fileCount");
  let fileNames: string[] | null = null;
  if (value.fileNames != null) {
    if (!Array.isArray(value.fileNames) || value.fileNames.some((name) => (
      typeof name !== "string" || name.length === 0 || /[\\/]/.test(name)
    ))) {
      throw new Error("Invalid clipboard payload field: fileNames");
    }
    fileNames = [...value.fileNames];
  }

  if (kind === "files") {
    if (fileCount === null || fileCount === 0 || fileNames === null || fileNames.length !== fileCount) {
      throw new Error("Invalid clipboard payload field: fileCount");
    }
  } else if (fileCount !== null || fileNames !== null) {
    throw new Error("Invalid clipboard payload field: fileNames");
  }
  return { fileCount, fileNames };
}

function requiredBoolean(record: Record<string, unknown>, key: string) {
  const value = record[key];
  if (typeof value !== "boolean") {
    throw new Error(`Invalid clipboard payload field: ${key}`);
  }
  return value;
}

export function parseClipboardHistoryItem(value: unknown): ClipboardHistoryItem {
  if (!isRecord(value)) {
    throw new Error("Invalid clipboard item payload");
  }
  const kind = value.kind;
  if (kind !== "text" && kind !== "image" && kind !== "files") {
    throw new Error("Invalid clipboard payload field: kind");
  }
  const textContent = nullableString(value, "textContent");
  if (
    (kind === "text" && textContent === null)
    || ((kind === "image" || kind === "files") && textContent !== null)
  ) {
    throw new Error("Invalid clipboard payload field: textContent");
  }
  const isFavorite = requiredBoolean(value, "isFavorite");
  const { fileCount, fileNames } = parseFileMetadata(value, kind);
  const displayCategory = value.displayCategory ?? (kind === "files" ? null : kind);
  if (displayCategory !== "text" && displayCategory !== "image" && displayCategory !== "files") {
    throw new Error("Invalid clipboard payload field: displayCategory");
  }
  if (kind !== "files" && displayCategory !== kind) {
    throw new Error("Invalid clipboard payload field: displayCategory");
  }

  return {
    id: canonicalPositiveI64(value, "id"),
    revision: nonNegativeInteger(value, "revision"),
    kind,
    textContent,
    sourceApplication: nullableString(value, "sourceApplication"),
    sourceProcess: nullableString(value, "sourceProcess"),
    capturedAtMs: nonNegativeInteger(value, "capturedAtMs"),
    byteSize: nonNegativeInteger(value, "byteSize"),
    isFavorite,
    sourceIconAvailable: requiredBoolean(value, "sourceIconAvailable"),
    fileCount,
    fileNames,
    displayCategory
  };
}

export function parseClipboardHistoryResult(value: unknown): ClipboardHistoryResult {
  if (!isRecord(value) || !Array.isArray(value.items)) {
    throw new Error("Invalid clipboard history payload");
  }
  const items = value.items.map(parseClipboardHistoryItem);
  const ids = new Set(items.map((item) => item.id));
  if (ids.size !== items.length) {
    throw new Error("Invalid clipboard history payload: duplicate id");
  }
  const totalCount = nonNegativeInteger(value, "totalCount");
  if (totalCount < items.length) {
    throw new Error("Invalid clipboard payload field: totalCount");
  }
  if (
    value.monitoring !== "running"
    && value.monitoring !== "paused"
    && value.monitoring !== "unavailable"
  ) {
    throw new Error("Invalid clipboard payload field: monitoring");
  }
  if (typeof value.inputAvailable !== "boolean") {
    throw new Error("Invalid clipboard payload field: inputAvailable");
  }
  if (typeof value.surfaceActive !== "boolean") {
    throw new Error("Invalid clipboard payload field: surfaceActive");
  }
  const settings = value.settings === undefined ? undefined : parseClipboardSettings(value.settings);
  return {
    items,
    totalCount,
    monitoring: value.monitoring,
    surfaceActive: value.surfaceActive,
    inputAvailable: value.inputAvailable,
    settings
  };
}

export function parseClipboardSettings(value: unknown): ClipboardSettings {
  if (!isRecord(value) || !Array.isArray(value.ignoredApps) || !Array.isArray(value.sensitiveRules)) {
    throw new Error("Invalid clipboard settings payload");
  }
  const retentionDays = value.retentionDays;
  if (retentionDays !== null && retentionDays !== 7 && retentionDays !== 30 && retentionDays !== 90 && retentionDays !== 365) {
    throw new Error("Invalid clipboard settings payload");
  }
  if (!Number.isInteger(value.maxItems) || Number(value.maxItems) < 10 || Number(value.maxItems) > 1000) {
    throw new Error("Invalid clipboard settings payload");
  }
  if (value.historyReuseStrategy !== "promote" && value.historyReuseStrategy !== "keep") {
    throw new Error("Invalid clipboard settings payload");
  }
  if (value.ignoredApps.some((app) => typeof app !== "string") || value.sensitiveRules.some((rule) => typeof rule !== "string")) {
    throw new Error("Invalid clipboard settings payload");
  }
  return {
    retentionDays: retentionDays as ClipboardSettings["retentionDays"],
    maxItems: Number(value.maxItems),
    ignoredApps: value.ignoredApps as string[],
    historyReuseStrategy: value.historyReuseStrategy,
    sensitiveRules: value.sensitiveRules as string[]
  };
}

export function parseClipboardDeleteResult(value: unknown): { deleted: boolean } {
  if (!isRecord(value) || typeof value.deleted !== "boolean") {
    throw new Error("Invalid clipboard delete payload");
  }
  return { deleted: value.deleted };
}

export function parseClipboardClearResult(value: unknown): { deletedCount: number } {
  if (!isRecord(value)) {
    throw new Error("Invalid clipboard clear payload");
  }
  return { deletedCount: nonNegativeInteger(value, "deletedCount") };
}

export function parseClipboardItemActionResult(
  value: unknown,
  expectedAction: ClipboardItemActionResult["action"]
): ClipboardItemActionResult {
  if (
    !isRecord(value)
    || value.action !== expectedAction
    || value.clipboardUpdated !== true
  ) {
    throw new Error("Invalid clipboard item action payload");
  }
  return {
    action: expectedAction,
    clipboardUpdated: true
  };
}

export function parseClipboardSurfaceCloseResult(value: unknown): ClipboardSurfaceCloseResult {
  if (
    !isRecord(value)
    || value.closed !== true
    || value.inputAvailable !== false
  ) {
    throw new Error("Invalid clipboard surface close payload");
  }
  return { closed: true, inputAvailable: false };
}

export function parseClipboardMonitoringState(value: unknown): ClipboardMonitoringState {
  if (value !== "running" && value !== "paused" && value !== "unavailable") {
    throw new Error("Invalid clipboard monitoring payload");
  }
  return value;
}

export function parseClipboardSettingsUpdate(value: unknown) {
  if (!isRecord(value) || !Number.isSafeInteger(value.removedCount)) {
    throw new Error("Invalid clipboard settings update payload");
  }
  return { settings: parseClipboardSettings(value.settings), removedCount: Number(value.removedCount) };
}

export type ClipboardPreviewSurfaceState = {
  recordId: string | null;
  visible: boolean;
};

export type ClipboardPreviewSurfaceChange = ClipboardPreviewSurfaceState & {
  change: "opened" | "selection_changed" | "closed";
};

export type ClipboardPreviewHoverChange = {
  inside: boolean;
  recordId: string | null;
};

export type ClipboardPreviewDebugEvent =
  | "open_requested"
  | "open_resolved"
  | "open_failed"
  | "close_scheduled"
  | "close_canceled"
  | "close_fired"
  | "close_requested"
  | "close_resolved"
  | "close_failed"
  | "hover_inside"
  | "hover_outside"
  | "window_blur_ignored"
  | "surface_metrics";

export type ClipboardSurfaceNavigationKey =
  | "arrow_up"
  | "arrow_down"
  | "page_up"
  | "page_down"
  | "home"
  | "end"
  | "enter";

export function parseClipboardPreviewSurfaceState(value: unknown): ClipboardPreviewSurfaceState {
  if (!isRecord(value)) throw new Error("Invalid clipboard preview surface payload");
  if ((value.recordId !== null && typeof value.recordId !== "string") || typeof value.visible !== "boolean") {
    throw new Error("Invalid clipboard preview surface payload");
  }
  return { recordId: value.recordId, visible: value.visible };
}

export function parseClipboardPreviewSurfaceChange(value: unknown): ClipboardPreviewSurfaceChange {
  const state = parseClipboardPreviewSurfaceState(value);
  const change = (value as Record<string, unknown>).change;
  if (change !== "opened" && change !== "selection_changed" && change !== "closed") {
    throw new Error("Invalid clipboard preview change payload");
  }
  return { ...state, change };
}

export function parseClipboardPreviewHoverChange(value: unknown): ClipboardPreviewHoverChange {
  if (!isRecord(value)) throw new Error("Invalid clipboard preview hover payload");
  if (typeof value.inside !== "boolean" || (value.recordId !== null && typeof value.recordId !== "string")) {
    throw new Error("Invalid clipboard preview hover payload");
  }
  return { inside: value.inside, recordId: value.recordId };
}

export function parseClipboardSurfaceNavigationKey(value: unknown): ClipboardSurfaceNavigationKey {
  if (!isRecord(value)) {
    throw new Error("Invalid clipboard surface navigation payload");
  }
  const key = value.key;
  if (
    key !== "arrow_up"
    && key !== "arrow_down"
    && key !== "page_up"
    && key !== "page_down"
    && key !== "home"
    && key !== "end"
    && key !== "enter"
  ) {
    throw new Error("Invalid clipboard surface navigation payload");
  }
  return key;
}

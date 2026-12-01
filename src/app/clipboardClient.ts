import { invoke } from "@tauri-apps/api/core";
import { emit, listen } from "@tauri-apps/api/event";
import {
  parseClipboardClearResult,
  parseClipboardDeleteResult,
  parseClipboardHistoryItem,
  parseClipboardHistoryResult,
  parseClipboardItemActionResult,
  parseClipboardMonitoringState,
  parseClipboardPreviewHoverChange,
  parseClipboardPreviewSurfaceChange,
  parseClipboardPreviewSurfaceState,
  parseClipboardSettingsUpdate,
  parseClipboardSurfaceCloseResult,
  parseClipboardSurfaceNavigationKey,
  type ClipboardHistoryItem,
  type ClipboardHistoryQuery,
  type ClipboardHistoryResult,
  type ClipboardItemActionResult,
  type ClipboardPreviewDebugEvent,
  type ClipboardPreviewHoverChange,
  type ClipboardPreviewSurfaceChange,
  type ClipboardPreviewSurfaceState,
  type ClipboardSettings,
  type ClipboardSurfaceCloseResult,
  type ClipboardSurfaceNavigationKey
} from "./clipboardContract";
import { pngBlob, type InvokeFunction, type ListenFunction } from "./tauriPayload";

type EmitFunction = (event: string, payload?: unknown) => Promise<void>;

export type ClipboardClient = {
  getHistory: (query: ClipboardHistoryQuery) => Promise<ClipboardHistoryResult>;
  setMonitoring: (enabled: boolean) => Promise<ClipboardHistoryResult["monitoring"]>;
  updateSettings?: (settings: ClipboardSettings) => Promise<{ settings: ClipboardSettings; removedCount: number }>;
  getImage: (id: string) => Promise<Blob>;
  getSourceIcon: (id: string) => Promise<Blob>;
  copyItem: (id: string) => Promise<ClipboardItemActionResult>;
  inputItem: (id: string) => Promise<ClipboardItemActionResult>;
  closeSurface: () => Promise<ClipboardSurfaceCloseResult>;
  openPreviewSurface: (recordId: string) => Promise<void>;
  closePreviewSurface: () => Promise<void>;
  getPreviewSurfaceState: () => Promise<ClipboardPreviewSurfaceState>;
  subscribePreviewSurface: (listener: (change: ClipboardPreviewSurfaceChange) => void) => Promise<() => void>;
  publishPreviewHover: (change: ClipboardPreviewHoverChange) => Promise<void>;
  subscribePreviewHover: (listener: (change: ClipboardPreviewHoverChange) => void) => Promise<() => void>;
  subscribeSurfaceNavigation: (
    listener: (key: ClipboardSurfaceNavigationKey) => void
  ) => Promise<() => void>;
  tracePreviewDebug: (
    event: ClipboardPreviewDebugEvent,
    recordId?: string | null,
    detail?: string | null
  ) => Promise<void>;
  setSurfaceUnderlayColor: (color: string) => Promise<void>;
  setFavorite: (id: string, isFavorite: boolean) => Promise<ClipboardHistoryItem>;
  updateText: (id: string, textContent: string, expectedRevision: number) => Promise<ClipboardHistoryItem>;
  deleteItem: (id: string) => Promise<{ deleted: boolean }>;
  clearUnfavoriteHistory: () => Promise<{ deletedCount: number }>;
  subscribe: (listener: () => void) => Promise<() => void>;
};

export function createClipboardClient({
  invokeFunction = invoke,
  listenFunction = listen,
  emitFunction = emit
}: {
  invokeFunction?: InvokeFunction;
  listenFunction?: ListenFunction;
  emitFunction?: EmitFunction;
} = {}): ClipboardClient {
  return {
    async getHistory(query) {
      return parseClipboardHistoryResult(
        await invokeFunction("get_clipboard_history", { query })
      );
    },

    async setMonitoring(enabled) {
      const value = await invokeFunction("set_clipboard_monitoring", { input: { enabled } });
      return parseClipboardMonitoringState(value);
    },

    async updateSettings(settings) {
      const value = await invokeFunction("update_clipboard_settings", { input: settings });
      return parseClipboardSettingsUpdate(value);
    },

    async getImage(id) {
      return pngBlob(
        await invokeFunction("get_clipboard_history_image", { input: { id } }),
        "Invalid clipboard image payload"
      );
    },

    async getSourceIcon(id) {
      return pngBlob(
        await invokeFunction("get_clipboard_history_source_icon", { input: { id } }),
        "Invalid clipboard image payload"
      );
    },

    async copyItem(id) {
      return parseClipboardItemActionResult(
        await invokeFunction("copy_clipboard_history_item", { input: { id } }),
        "copied"
      );
    },

    async inputItem(id) {
      return parseClipboardItemActionResult(
        await invokeFunction("input_clipboard_history_item", { input: { id } }),
        "input"
      );
    },

    async closeSurface() {
      return parseClipboardSurfaceCloseResult(
        await invokeFunction("close_clipboard_surface")
      );
    },

    async openPreviewSurface(recordId) {
      await invokeFunction("open_clipboard_preview_surface", { recordId });
    },

    async closePreviewSurface() {
      await invokeFunction("close_clipboard_preview_surface");
    },

    async getPreviewSurfaceState() {
      return parseClipboardPreviewSurfaceState(
        await invokeFunction("get_clipboard_preview_surface_state")
      );
    },

    async subscribePreviewSurface(listener) {
      return listenFunction("clipboard://preview-changed", (event) => {
        listener(parseClipboardPreviewSurfaceChange(event.payload));
      });
    },

    publishPreviewHover(change) {
      return emitFunction("clipboard://preview-hover-changed", change);
    },

    async subscribePreviewHover(listener) {
      return listenFunction("clipboard://preview-hover-changed", (event) => {
        listener(parseClipboardPreviewHoverChange(event.payload));
      });
    },

    async subscribeSurfaceNavigation(listener) {
      return listenFunction("clipboard://surface-navigation", (event) => {
        listener(parseClipboardSurfaceNavigationKey(event.payload));
      });
    },

    async tracePreviewDebug(event, recordId = null, detail = null) {
      await invokeFunction("trace_clipboard_preview_debug", { event, recordId, detail });
    },

    async setSurfaceUnderlayColor(color) {
      await invokeFunction("set_clipboard_surface_underlay_color", { color });
    },

    async setFavorite(id, isFavorite) {
      return parseClipboardHistoryItem(
        await invokeFunction("set_clipboard_history_favorite", {
          input: { id, isFavorite }
        })
      );
    },

    async updateText(id, textContent, expectedRevision) {
      return parseClipboardHistoryItem(
        await invokeFunction("update_clipboard_history_text", {
          input: { id, textContent, expectedRevision }
        })
      );
    },

    async deleteItem(id) {
      return parseClipboardDeleteResult(
        await invokeFunction("delete_clipboard_history_item", { input: { id } })
      );
    },

    async clearUnfavoriteHistory() {
      return parseClipboardClearResult(
        await invokeFunction("clear_unfavorite_clipboard_history")
      );
    },

    subscribe(listener) {
      return listenFunction("clipboard://history-changed", () => listener());
    }
  };
}

export const clipboardClient = createClipboardClient();

import { isRecord } from "./tauriPayload";
import type {
  ClipboardDisplayCategory,
  ClipboardHistoryItem,
  ClipboardHistoryResult,
  ClipboardItemKind,
  ClipboardMonitoringState,
  ClipboardSettings
} from "./clipboardContract";

export type ClipboardFilter = "all" | "text" | "image" | "favorite";

export type ClipboardPrivacy = "normal" | "sensitive" | "unknown";

export type ClipboardItemViewModel = {
  id: string;
  revision: number;
  kind: ClipboardItemKind;
  title: string;
  preview: string;
  sourceApp: string;
  sourceProcess: string;
  capturedAt: string;
  time: string;
  size: string;
  favorite: boolean;
  locked: boolean;
  privacy: ClipboardPrivacy;
  sourceIconAvailable: boolean;
  iconTone: "note" | "chrome" | "image" | "excel" | "word";
  displayCategory?: ClipboardDisplayCategory;
};

export type ClipboardSettingsViewModel = {
  retentionDays: string | null;
  maxItems: string | null;
  ignoredApps: string | null;
  historyReuseStrategy: string | null;
  sensitiveRules: string | null;
};

export type ClipboardCommandError = {
  code: string;
  message: string;
  retryable: boolean;
};

export type ClipboardItemAction = "copy" | "input";

export type ClipboardItemActionState = {
  action: ClipboardItemAction;
  itemId: string;
  status: "pending" | "success" | "error";
  message: string;
  code: string | null;
  retryable: boolean;
};

export type ClipboardTextEditState = {
  itemId: string;
  status: "pending" | "success" | "error";
  message: string;
  code: string | null;
  retryable: boolean;
};

export function getClipboardMonitoringPresentation(monitoring: ClipboardMonitoringState) {
  switch (monitoring) {
    case "running":
      return { label: "监控运行中", checked: true, disabled: false } as const;
    case "paused":
      return { label: "监控已暂停", checked: false, disabled: false } as const;
    case "unavailable":
    default:
      return { label: "监控不可用", checked: null, disabled: true } as const;
  }
}

export type ClipboardActionAvailability = {
  canCopy: boolean;
  canTypeIntoTarget: boolean;
  canFavorite: boolean;
  canDelete: boolean;
  canOpenSource: boolean;
  canClearHistory: boolean;
  canEditText: boolean;
};

export type ClipboardPageViewModel = {
  monitoring: ClipboardMonitoringState;
  totalCount: number;
  items: ClipboardItemViewModel[];
  settings: ClipboardSettingsViewModel;
  actions: ClipboardActionAvailability;
};

export type ClipboardControllerStatus = "loading" | "ready" | "unavailable";

export type ClipboardControllerState = {
  status: ClipboardControllerStatus;
  viewModel: ClipboardPageViewModel;
  error: ClipboardCommandError | null;
  realtimeError: ClipboardCommandError | null;
  pendingItemIds: readonly string[];
  itemAction: ClipboardItemActionState | null;
  textEdit: ClipboardTextEditState | null;
  surfaceActive: boolean;
  surfaceClosing: boolean;
  surfaceError: ClipboardCommandError | null;
  clearing: boolean;
  monitoringPending?: boolean;
  settingsPending?: boolean;
  settingsMessage?: string | null;
};

const READY_SETTINGS: ClipboardSettingsViewModel = {
  retentionDays: "30 天",
  maxItems: "100",
  ignoredApps: null,
  historyReuseStrategy: "使用后移到最前",
  sensitiveRules: null
};

export const DEFAULT_CLIPBOARD_SETTINGS: ClipboardSettings = {
  retentionDays: 30,
  maxItems: 100,
  ignoredApps: [],
  historyReuseStrategy: "promote",
  sensitiveRules: []
};

export function toClipboardSettingsViewModel(settings: ClipboardSettings): ClipboardSettingsViewModel {
  return {
    retentionDays: settings.retentionDays === null ? "永久保留" : `${settings.retentionDays} 天`,
    maxItems: String(settings.maxItems),
    ignoredApps: settings.ignoredApps.join(", "),
    historyReuseStrategy: settings.historyReuseStrategy === "keep" ? "使用后保持位置" : "使用后移到最前",
    sensitiveRules: settings.sensitiveRules.join("\n")
  };
}

const DISABLED_ACTIONS: ClipboardActionAvailability = {
  canCopy: false,
  canTypeIntoTarget: false,
  canFavorite: false,
  canDelete: false,
  canOpenSource: false,
  canClearHistory: false,
  canEditText: false
};

const READY_ACTIONS: ClipboardActionAvailability = {
  ...DISABLED_ACTIONS,
  canCopy: true,
  canFavorite: true,
  canDelete: true,
  canClearHistory: true,
  canEditText: true
};

export const EMPTY_CLIPBOARD_VIEW_MODEL: ClipboardPageViewModel = {
  monitoring: "unavailable",
  totalCount: 0,
  items: [],
  settings: {
    retentionDays: null,
    maxItems: null,
    ignoredApps: null,
    historyReuseStrategy: null,
    sensitiveRules: null
  },
  actions: DISABLED_ACTIONS
};

export function createClipboardLoadingState(surfaceActive = false): ClipboardControllerState {
  return {
    status: "loading",
    viewModel: {
      ...EMPTY_CLIPBOARD_VIEW_MODEL,
      monitoring: "paused",
      settings: READY_SETTINGS
    },
    error: null,
    realtimeError: null,
    pendingItemIds: [],
    itemAction: null,
    textEdit: null,
    surfaceActive,
    surfaceClosing: false,
    surfaceError: null,
    clearing: false,
    monitoringPending: false,
    settingsPending: false,
    settingsMessage: null
  };
}

const MAX_TITLE_CHARACTERS = 72;

function clipboardTextTitle(text: string) {
  const start = text.search(/\S/);
  if (start === -1) return "空文本";
  const newline = text.indexOf("\n", start);
  const line = text.slice(start, newline === -1 ? text.length : newline).trimEnd();
  if (line.length <= MAX_TITLE_CHARACTERS) return line;

  let characters = 0;
  let end = 0;
  for (const character of line) {
    if (characters === MAX_TITLE_CHARACTERS) return `${line.slice(0, end)}…`;
    end += character.length;
    characters++;
  }
  return line;
}

function codePointCount(text: string) {
  if (!/[\uD800-\uDBFF]/.test(text)) return text.length;
  let count = 0;
  for (const _ of text) count++;
  return count;
}

function formatBytes(byteSize: number) {
  if (byteSize < 1024) {
    return `${byteSize} B`;
  }
  if (byteSize < 1024 * 1024) {
    return `${(byteSize / 1024).toFixed(byteSize < 10 * 1024 ? 1 : 0)} KB`;
  }
  return `${(byteSize / (1024 * 1024)).toFixed(byteSize < 10 * 1024 * 1024 ? 1 : 0)} MB`;
}

function formatDateParts(capturedAtMs: number) {
  const date = new Date(capturedAtMs);
  if (Number.isNaN(date.getTime())) {
    return { capturedAt: "时间不可用", time: "—" };
  }
  const pad = (value: number) => String(value).padStart(2, "0");
  const time = `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;
  return {
    capturedAt: `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${time}`,
    time
  };
}

export function toClipboardItemViewModel(item: ClipboardHistoryItem): ClipboardItemViewModel {
  const sourceApp = item.sourceApplication?.trim() || "来源不可用";
  const sourceProcess = item.sourceProcess?.trim() || "来源不可用";
  const date = formatDateParts(item.capturedAtMs);
  const displayCategory = item.displayCategory ?? item.kind;

  if (item.kind === "image") {
    return {
      id: item.id,
      revision: item.revision,
      kind: "image",
      title: "图片内容",
      preview: "图片预览暂不可用",
      sourceApp,
      sourceProcess,
      ...date,
      size: formatBytes(item.byteSize),
      favorite: item.isFavorite,
      locked: false,
      privacy: "unknown",
      sourceIconAvailable: item.sourceIconAvailable,
      iconTone: "image",
      displayCategory
    };
  }

  if (item.kind === "files") {
    const names = item.fileNames ?? [];
    const count = item.fileCount ?? names.length;
    return {
      id: item.id,
      revision: item.revision,
      kind: "files",
      title: count === 1 ? (names[0] ?? "文件") : `${count} 个文件`,
      preview: names.join("\n"),
      sourceApp,
      sourceProcess,
      ...date,
      size: formatBytes(item.byteSize),
      favorite: item.isFavorite,
      locked: false,
      privacy: "unknown",
      sourceIconAvailable: item.sourceIconAvailable,
      iconTone: displayCategory === "image" ? "image" : "note",
      displayCategory
    };
  }

  const rawText = item.textContent ?? "";
  const title = clipboardTextTitle(rawText);
  const preview = rawText.length > 0 ? rawText : "（空文本）";

  return {
    id: item.id,
    revision: item.revision,
    kind: "text",
    title,
    preview,
    sourceApp,
    sourceProcess,
    ...date,
    size: `${codePointCount(rawText)} 字符（${formatBytes(item.byteSize)}）`,
    favorite: item.isFavorite,
    locked: false,
    privacy: "unknown",
    sourceIconAvailable: item.sourceIconAvailable,
    iconTone: "note",
    displayCategory
  };
}

export function createClipboardReadyViewModel(result: ClipboardHistoryResult): ClipboardPageViewModel {
  return {
    monitoring: result.monitoring,
    totalCount: result.totalCount,
    items: result.items.map(toClipboardItemViewModel),
    settings: toClipboardSettingsViewModel(result.settings ?? DEFAULT_CLIPBOARD_SETTINGS),
    actions: {
      ...READY_ACTIONS,
      canTypeIntoTarget: result.inputAvailable
    }
  };
}

export function normalizeClipboardCommandError(value: unknown): ClipboardCommandError {
  const code = isRecord(value) && typeof value.code === "string"
    ? value.code
    : "clipboard_client_failed";
  const known: Record<string, Omit<ClipboardCommandError, "code">> = {
    invalid_clipboard_item_id: {
      message: "剪贴板记录标识无效。",
      retryable: false
    },
    clipboard_content_unavailable: {
      message: "当前剪贴板内容类型暂不支持。",
      retryable: false
    },
    invalid_clipboard_history_query: {
      message: "剪贴板历史查询条件无效。",
      retryable: false
    },
    clipboard_item_not_found: {
      message: "这条剪贴板记录已不存在，请重新打开页面。",
      retryable: false
    },
    invalid_clipboard_content: {
      message: "剪贴板内容无效，无法完成操作。",
      retryable: false
    },
    clipboard_history_unavailable: {
      message: "剪贴板历史服务暂时不可用，请稍后重试。",
      retryable: true
    },
    clipboard_operation_not_applied: {
      message: "剪贴板已被其他操作更新，本次未覆盖，请重试。",
      retryable: true
    },
    clipboard_write_unavailable: {
      message: "无法写入系统剪贴板，请重试。",
      retryable: true
    },
    clipboard_busy: {
      message: "系统剪贴板仍被其他程序占用，请重试。",
      retryable: true
    },
    clipboard_write_failed: {
      message: "Windows 未完成剪贴板写入，请重试该记录。",
      retryable: true
    },
    clipboard_target_unavailable: {
      message: "目标窗口已不可用，请重新选择目标。",
      retryable: false
    },
    clipboard_target_focus_denied: {
      message: "暂时无法聚焦目标窗口，请重试。",
      retryable: true
    },
    clipboard_input_denied: {
      message: "权限级别不一致，无法输入到目标窗口。",
      retryable: false
    },
    clipboard_input_cleanup_failed: {
      message: "按键释放未确认，输入已暂停。",
      retryable: false
    },
    clipboard_subscription_unavailable: {
      message: "剪贴板实时更新暂时不可用，当前历史仍可查看。",
      retryable: true
    },
    clipboard_edit_empty: {
      message: "内容不能为空。",
      retryable: false
    },
    clipboard_edit_duplicate: {
      message: "已存在相同内容，未保存。",
      retryable: false
    },
    clipboard_revision_conflict: {
      message: "内容已在其他位置更新，请重新编辑。",
      retryable: true
    },
    clipboard_source_icon_unavailable: {
      message: "来源图标暂不可用。",
      retryable: false
    },
    clipboard_files_unavailable: {
      message: "一个或多个原文件已不存在，无法复制或输入。",
      retryable: false
    },
    invalid_clipboard_settings: {
      message: "剪贴板设置无效，请检查保留天数、最大数量或敏感规则正则。",
      retryable: false
    },
    clipboard_monitoring_unavailable: {
      message: "剪贴板监听服务暂不可用，请稍后重试。",
      retryable: true
    },
    clipboard_monitoring_persistence_failed: {
      message: "剪贴板监听状态保存失败，请稍后重试。",
      retryable: true
    },
    clipboard_monitoring_rollback_failed: {
      message: "剪贴板监听状态回滚失败，建议重启应用后重试。",
      retryable: true
    },
    clipboard_history_empty: {
      message: "当前没有可用的剪贴板历史记录。",
      retryable: false
    }
  };
  const presentation = known[code];
  if (presentation) {
    return { code, ...presentation };
  }
  return {
    code: "clipboard_client_failed",
    message: "剪贴板历史服务暂时不可用，请稍后重试。",
    retryable: true
  };
}

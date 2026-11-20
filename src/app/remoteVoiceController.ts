import { ControllerListeners } from "./controllerListeners";
import type { RemoteVoiceClient } from "./remoteVoiceClient";
import { remoteVoiceErrorMessage, type RemoteVoiceSettings, type RemoteVoiceSnapshot } from "./remoteVoiceModel";

export type RemoteVoicePending = "refresh" | "settings" | "connect" | "disconnect" | "audioArm" | "audioCancel" | "audioSave";
export type RemoteVoiceState = {
  status: "loading" | "ready" | "error";
  snapshot: RemoteVoiceSnapshot | null;
  pending: RemoteVoicePending | null;
  error: string | null;
  realtimeError: string | null;
};

export class RemoteVoiceController {
  private state: RemoteVoiceState = {
    status: "loading", snapshot: null, pending: null, error: null, realtimeError: null
  };
  private readonly listeners = new ControllerListeners();
  private active = false;
  private session = 0;
  private request = 0;
  private inventoryLoaded = false;
  private refreshInFlight = false;
  private queuedRefresh = false;
  private unlisten: (() => void) | null = null;

  constructor(private readonly client: RemoteVoiceClient) {}

  getSnapshot = () => this.state;
  subscribe = this.listeners.subscribe;

  start() {
    this.stop();
    this.active = true;
    this.inventoryLoaded = false;
    const session = this.session;
    this.setState({ status: "loading", snapshot: null, pending: null, error: null, realtimeError: null });
    void this.reload();
    void this.client.subscribe(() => {
      if (!this.isActive(session)) return;
      void this.reload(false);
    }).then((unlisten) => {
      if (!this.isActive(session)) return unlisten();
      this.unlisten = unlisten;
      void this.reload(false);
    }).catch(() => {
      if (this.isActive(session)) this.setState({
        ...this.state, realtimeError: "实时状态订阅失败，可点击刷新设备重新读取。"
      });
    });
  }

  stop() {
    this.active = false;
    this.session += 1;
    this.request += 1;
    this.refreshInFlight = false;
    this.queuedRefresh = false;
    this.unlisten?.();
    this.unlisten = null;
  }

  async reload(showLoading = true) {
    if (!this.active) return;
    if (!showLoading && !this.inventoryLoaded && this.state.status === "error") return;
    if (this.state.pending || this.refreshInFlight) {
      this.queuedRefresh = true;
      return;
    }
    const session = this.session;
    const request = ++this.request;
    this.refreshInFlight = true;
    if (showLoading) this.setState({ ...this.state, status: "loading", error: null });
    try {
      const snapshot = await (this.inventoryLoaded
        ? this.client.load()
        : this.client.refreshDevices());
      if (this.isCurrent(session, request)) {
        this.inventoryLoaded = true;
        this.setState({ ...this.state, status: "ready", snapshot, error: null });
      }
    } catch (error: unknown) {
      if (this.isCurrent(session, request)) {
        this.setState({ ...this.state, status: "error", error: remoteVoiceErrorMessage(error) });
      }
    } finally {
      if (this.isActive(session)) {
        this.refreshInFlight = false;
        // Device discovery failures require the visible retry, not another scan
        // triggered by subscription setup while the first scan was pending.
        if (!this.inventoryLoaded) this.queuedRefresh = false;
        this.flushQueuedRefresh();
      }
    }
  }

  refreshDevices = () => this.perform("refresh", () => this.client.refreshDevices());
  connect = () => this.perform("connect", () => this.client.connect());
  disconnect = () => this.perform("disconnect", () => this.client.disconnect());
  armAudioCapture = () => this.perform("audioArm", () => this.client.armAudioCapture());
  cancelAudioCapture = () => this.perform("audioCancel", () => this.client.cancelAudioCapture());
  saveAudioCapture = () => this.perform("audioSave", () => this.client.saveAudioCapture());

  updateSettings = (patch: Partial<RemoteVoiceSettings>): Promise<boolean> => {
    const snapshot = this.state.snapshot;
    if (!snapshot) return Promise.resolve(false);
    return this.perform("settings", () => this.client.updateSettings({ ...snapshot.settings, ...patch }));
  };

  private async perform(pending: RemoteVoicePending, operation: () => Promise<RemoteVoiceSnapshot>): Promise<boolean> {
    if (!this.active || this.state.status !== "ready" || this.state.pending) return false;
    const session = this.session;
    const request = ++this.request;
    this.setState({ ...this.state, pending, error: null });
    try {
      const snapshot = await operation();
      if (this.isCurrent(session, request)) this.setState({ ...this.state, snapshot, pending: null });
      return true;
    } catch (error: unknown) {
      if (this.isCurrent(session, request)) this.setState({
        ...this.state, pending: null, error: remoteVoiceErrorMessage(error)
      });
      return false;
    } finally {
      if (this.isCurrent(session, request)) this.flushQueuedRefresh();
    }
  }

  private flushQueuedRefresh() {
    if (!this.queuedRefresh || this.state.pending || this.refreshInFlight) return;
    this.queuedRefresh = false;
    void this.reload(false);
  }

  private isActive(session: number) { return this.active && this.session === session; }
  private isCurrent(session: number, request: number) { return this.isActive(session) && this.request === request; }
  private setState(state: RemoteVoiceState) { this.state = state; this.listeners.notify(); }
}

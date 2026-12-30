import { ArrowSync20Regular, Bluetooth24Regular, Mic24Regular } from "@fluentui/react-icons";
import { useRemoteVoice } from "../../app/useRemoteVoice";
import { audioCaptureArmDisabledReason, fullButtonsDisabledReason, isRemoteActionAvailable, remoteButtonLabel, remoteVoiceStatusLabel, type RemoteAction } from "../../app/remoteVoiceModel";
import { PageScaffold } from "../../components/layout/PageScaffold";
import { SettingsCard } from "../../components/layout/SettingsCard";
import { ToolbarRow } from "../../components/layout/ToolbarRow";
import { SectionTitle } from "../../components/patterns/Section";
import { ListRowTitle } from "../../components/patterns/ListRow";
import { Button } from "../../components/primitives/Button";
import { RangeNumberField, SelectField } from "../../components/primitives/Field";
import { HintTooltip } from "../../components/primitives/HintTooltip";
import { InlineNotice } from "../../components/primitives/InlineNotice";
import { FieldRow, SwitchRow } from "../static/SettingsRows";
import styles from "./RemoteVoicePage.module.css";

const connectionLabels = {
  disabled: "已停用", disconnected: "未连接", connecting: "连接中", connected: "已连接", listening: "按键监听中", error: "连接异常"
};
const shutdownLabels = { idle: "未触发", holding: "正在长按", cancelled: "已取消", triggered: "已触发" };
const audioCaptureLabels = { idle: "未录制", armed: "等待下一段语音", recording: "正在录制", ready: "音频已留在内存" };
const reportCaptureLabels = { disabled: "已停用", starting: "启动中", listening: "接收中", observed: "已收到", error: "异常" };

function RemoteHelp({ topic, detail, children }: { topic: string; detail?: string; children: string }) {
  const content = detail ? `${children}\n${detail}` : children;
  return <HintTooltip symbol="?" label={`${topic}说明`} content={content} className={styles.help} hideWhenDetached />;
}

export function RemoteVoicePage() {
  const { state, controller } = useRemoteVoice();
  const { snapshot, pending } = state;
  const settings = snapshot?.settings;
  const runtime = snapshot?.runtime;
  const busy = state.status !== "ready" || pending !== null;
  const selectedDevice = snapshot?.devices.find((device) => device.id === settings?.deviceId);
  const deviceMissing = Boolean(settings?.deviceId && !selectedDevice);
  const outputMissing = Boolean(settings?.audioOutputId && !snapshot?.audioOutputs.some((output) => output.id === settings.audioOutputId));
  const connected = runtime?.connectionState === "connected";
  const connecting = runtime?.connectionState === "connecting";
  const listening = runtime?.connectionState === "listening";
  const selectedOutput = snapshot?.audioOutputs.find((output) => output.id === settings?.audioOutputId);
  const inputState = runtime?.inputState ?? "idle";
  const showInputFeedback = Boolean(runtime && settings?.enabled && settings.voiceEnabled && !runtime.lastError);
  const audioCapture = snapshot?.audioCapture;
  const audioCaptureActive = audioCapture?.state === "armed" || audioCapture?.state === "recording";
  const audioArmIssue = state.status !== "ready" ? "设置读取成功后可使用音频留样。"
    : pending ? "请等待当前操作完成。" : audioCaptureArmDisabledReason(snapshot);
  const reportCapture = snapshot?.reportCapture;
  const fullButtonsIssue = state.status !== "ready" ? "设置读取成功后可配置完整按键支持。"
    : pending ? "请等待当前操作完成。" : fullButtonsDisabledReason(snapshot);
  const fullButtonsStateLabel = state.status === "loading" ? "读取中" : state.status === "error" ? "读取失败"
    : reportCapture ? reportCaptureLabels[reportCapture.state] : "组件不可用";

  return (
    <PageScaffold title="遥控器与语音" description="连接蓝牙遥控器，配置语音输入和按键动作。" contentClassName={styles.scrollArea}>
      {state.status === "loading" ? <InlineNotice variant="pending">正在读取遥控器设置…</InlineNotice> : null}
      {state.error ? <InlineNotice variant="error" className={styles.message}>{state.error}</InlineNotice> : null}
      {state.status === "error" ? <ToolbarRow><Button onClick={() => void controller.reload()}>重试</Button></ToolbarRow> : null}
      {state.realtimeError ? <InlineNotice variant="warning">{state.realtimeError}</InlineNotice> : null}
      <div className={styles.connectionGrid}>
        <SettingsCard>
          <div className={styles.cardHeader}>
            <div className={styles.cardTitle}>
              <Bluetooth24Regular aria-hidden="true" /><SectionTitle>遥控器连接</SectionTitle>
              <RemoteHelp topic="遥控器连接" detail={selectedDevice && `当前设备：${selectedDevice.name} · ${selectedDevice.address}`}>
                先在 Windows 蓝牙设置中配对，再点“刷新设备”。启用遥控器，选择设备后点“连接”。遥控器与工具箱共用托盘。
              </RemoteHelp>
            </div>
            <Button size="inline" icon={<ArrowSync20Regular aria-hidden="true" />} disabled={busy} onClick={() => void controller.refreshDevices()}>
              {pending === "refresh" ? "刷新中…" : "刷新设备"}
            </Button>
          </div>
          <SwitchRow title="启用遥控器" description="随 OpenDeskTools 运行" checked={settings?.enabled ?? null} disabled={busy} onChange={(enabled) => void controller.updateSettings({ enabled })} />
          <FieldRow label="已配对设备">
            <SelectField aria-label="已配对遥控器" value={settings?.deviceId ?? ""} disabled={busy || connected || connecting || listening} onChange={(event) => void controller.updateSettings({ deviceId: event.target.value || null })}>
              <option value="">请选择遥控器</option>
              {deviceMissing && <option value={settings?.deviceId ?? ""}>已保存设备（当前不可用）</option>}
              {snapshot?.devices.map((device) => <option value={device.id} key={device.id}>{device.name} · {device.address}</option>)}
            </SelectField>
          </FieldRow>
          {snapshot && snapshot.devices.length === 0 && !deviceMissing ? <InlineNotice variant="info">没有发现已配对的兼容遥控器。请先配对，再刷新设备。</InlineNotice> : null}
          {deviceMissing ? <InlineNotice variant="warning">已保存的遥控器当前不可用，请打开遥控器并刷新设备。</InlineNotice> : null}
          <div className={styles.statusRow} role="status" aria-live="polite"><span>连接状态</span><strong>{runtime ? connectionLabels[runtime.connectionState] : "—"}</strong></div>
          {runtime?.deviceName && runtime.deviceName !== selectedDevice?.name ? <p className={styles.deviceName}>{runtime.deviceName}</p> : null}
          {runtime?.lastError && runtime.connectionState === "error" ? <InlineNotice variant="error" className={styles.message}>{runtime.lastError}</InlineNotice> : null}
          <ToolbarRow wrap>
            <Button variant="primary" disabled={busy || !settings?.enabled || !settings.deviceId || deviceMissing || connected || connecting || (listening && !settings.voiceEnabled)} onClick={() => void controller.connect()}>
              {pending === "connect" || connecting ? "连接中…" : listening && settings?.voiceEnabled ? "重试语音" : "连接"}
            </Button>
            <Button disabled={busy || (!connected && !connecting && !listening)} onClick={() => void controller.disconnect()}>{pending === "disconnect" ? "断开中…" : "断开"}</Button>
          </ToolbarRow>
        </SettingsCard>
        <SettingsCard>
          <div className={styles.cardTitle}>
            <Mic24Regular aria-hidden="true" /><SectionTitle>语音输入</SectionTitle>
            <RemoteHelp topic="语音输入" detail={selectedOutput && `当前输出：${selectedOutput.name}`}>
              将微信输入法的“按住说话”设为 Ctrl+Win。这里选 CABLE Input 时，输入法麦克风选 CABLE Output。工具箱不会更改系统默认设备。在编辑框中切到微信输入法，按住遥控器语音键说话，松开结束。
            </RemoteHelp>
          </div>
          <SwitchRow title="启用语音输入" description="微信输入法 · 按住说话 Ctrl+Win" checked={settings?.voiceEnabled ?? null} disabled={busy} onChange={(voiceEnabled) => void controller.updateSettings({ voiceEnabled })} />
          <FieldRow label="虚拟音频输出">
            <SelectField aria-label="虚拟音频输出" value={settings?.audioOutputId ?? ""} disabled={busy || settings?.voiceEnabled === false} onChange={(event) => void controller.updateSettings({ audioOutputId: event.target.value || null })}>
              <option value="">请选择虚拟音频输出</option>
              {outputMissing && <option value={settings?.audioOutputId ?? ""}>已保存音频设备（当前不可用）</option>}
              {snapshot?.audioOutputs.map((output) => <option value={output.id} key={output.id}>{output.name}{output.isVirtualCable ? "（虚拟音频）" : "（非虚拟音频）"}</option>)}
            </SelectField>
          </FieldRow>
          {snapshot && !selectedOutput?.isVirtualCable ? <InlineNotice variant="warning" className={styles.message}>{snapshot.audioRouteMessage}</InlineNotice> : null}
          <FieldRow label="音量增益"><RangeNumberField label="遥控器音量增益" min={0} max={24} unit="dB" value={settings?.gainDb ?? 0} disabled={busy || settings?.voiceEnabled === false} onChange={(gainDb) => controller.updateSettings({ gainDb })} /></FieldRow>
          <div className={styles.statusRow} role="status" aria-live="polite"><span>语音状态</span><strong>{remoteVoiceStatusLabel(snapshot)}</strong></div>
          {runtime?.lastError && runtime.connectionState !== "error" ? <InlineNotice variant="error" className={styles.message}>{runtime.lastError}</InlineNotice> : null}
          {showInputFeedback && inputState === "waiting" ? <InlineNotice variant="pending">正在等待输入法响应，识别与出字尚未确认。</InlineNotice> : null}
          {showInputFeedback && inputState === "observed" ? <InlineNotice variant="info">此处只表示输入法作出响应，识别与出字仍需在目标编辑框确认。</InlineNotice> : null}
          {showInputFeedback && inputState === "unconfirmed" ? <InlineNotice variant="warning">本次尚未取得输入法响应证据，请以目标编辑框的实际结果为准。</InlineNotice> : null}
          {showInputFeedback && inputState === "idle" && runtime && runtime.audioSamples > 0 ? <InlineNotice variant="info">输入法唤起与出字待验证，请在目标编辑框确认。</InlineNotice> : null}
          {runtime && runtime.audioSamples > 0 ? <details className={styles.setupGuide}>
            <summary>语音诊断详情</summary>
            <p>遥控器音频采样：{runtime.audioSamples.toLocaleString()}。此数值仅反映收到的遥控器音频量。</p>
          </details> : null}
          <section className={styles.audioCapture} aria-label="音频留样">
            <div className={styles.cardTitle}>
              <ListRowTitle role="heading" aria-level={3}>音频留样</ListRowTitle>
              <RemoteHelp topic="音频留样">点击“录制下一段”后，按住语音键录制，松开结束。音频取自送入虚拟声卡之前，已做降噪、人声增强、增益和限幅处理。点击“保存 WAV”才会写入文件。</RemoteHelp>
              <span className={styles.note}>仅下一段，最长 60 秒</span>
            </div>
            <div className={styles.statusRow} role="status" aria-live="polite"><span>留样状态</span><strong>{audioCapture ? audioCaptureLabels[audioCapture.state] : "当前不可用"}</strong></div>
            {audioCapture && audioCapture.sampleCount > 0 ? <p className={styles.note}>留样时长：{(audioCapture.sampleCount / audioCapture.sampleRate).toFixed(1)} 秒</p> : null}
            {audioCapture?.state === "ready" ? <p className={styles.note}>再次录制会替换内存中的旧音频，请先保存需要保留的内容。</p> : null}
            {audioCapture?.endReason === "limit" ? <InlineNotice variant="info">已达到 60 秒上限，本段录制已结束。</InlineNotice> : null}
            {audioCapture?.endReason === "interrupted" ? <InlineNotice variant="warning">本段录制因中断结束，已有音频仍可保存。</InlineNotice> : null}
            <ToolbarRow wrap>
              <Button disabled={Boolean(audioArmIssue)} onClick={() => void controller.armAudioCapture()}>{pending === "audioArm" ? "准备中…" : "录制下一段"}</Button>
              <Button disabled={busy || audioCapture?.state !== "ready" || audioCapture.sampleCount === 0} onClick={() => void controller.saveAudioCapture()}>{pending === "audioSave" ? "保存中…" : "保存 WAV"}</Button>
              {audioCaptureActive || audioCapture?.state === "ready" ? <Button disabled={busy} onClick={() => void controller.cancelAudioCapture()}>{pending === "audioCancel" ? "处理中…" : audioCaptureActive ? "取消录制" : "清除音频"}</Button> : null}
            </ToolbarRow>
            {audioArmIssue ? <p className={styles.note}>{audioArmIssue}</p> : null}
            {audioCapture?.savedPath ? <p className={styles.note}>保存位置：{audioCapture.savedPath}</p> : null}
          </section>
        </SettingsCard>
      </div>
      <SettingsCard>
        <div className={styles.cardHeader}>
          <div className={styles.cardTitle}>
            <SectionTitle>按键动作</SectionTitle>
            <RemoteHelp topic="按键动作">“保持原生”交给 Windows 处理，选择动作会执行映射，“禁用此键”则不响应。方向键、退格和音量加减支持长按连发，松开停止。回车每次只触发一次。音量加减键只能绑定同方向的音量动作。</RemoteHelp>
          </div>
          <span className={styles.note}>更改即时保存</span>
        </div>
        {runtime?.actionError ? <InlineNotice variant="error" className={styles.message}>按键动作：{runtime.actionError}</InlineNotice> : null}
        <section className={styles.settingsGroup} aria-label="完整按键支持">
          <SwitchRow title="完整按键支持" description="以管理员权限加载原生组件，接管遥控器已知按键" checked={settings ? settings.enhancedButtonsEnabled ?? false : null} disabled={Boolean(fullButtonsIssue)} onChange={(enhancedButtonsEnabled) => void controller.updateSettings({ enhancedButtonsEnabled })} />
          {fullButtonsIssue ? <p className={styles.note}>{fullButtonsIssue}</p> : null}
          <div className={styles.statusRow}>
            <span className={styles.cardTitle}>接管状态
              <RemoteHelp topic="完整按键支持">停用或失效后恢复基本模式，普通键盘不受影响，语音键仍使用工具箱语音。组件可能驻留至设备宿主退出。仅收到的按键信号可触发映射，接收记录不能证明动作已完成。</RemoteHelp>
            </span>
            <strong role="status">{fullButtonsStateLabel}</strong>
          </div>
          {reportCapture?.error ? <InlineNotice variant="error" className={styles.message}>{reportCapture.error}</InlineNotice> : null}
          {reportCapture && reportCapture.observedButtons.length > 0 ? <p className={styles.note} role="status">已收到：{reportCapture.observedButtons.map((key) => remoteButtonLabel(key, snapshot?.buttons ?? [])).join("、")}</p> : null}
          {reportCapture?.componentLoaded && reportCapture.state === "disabled" ? <InlineNotice variant="info">接管已停止；本轮加载的组件可能仍驻留至设备宿主退出。</InlineNotice> : null}
          {reportCapture ? <details className={styles.setupGuide}>
            <summary>完整按键诊断详情</summary>
            <p>接收组件：{reportCapture.backend === "native_rust" ? "Rust 原生 DLL" : "尚未确认"}</p>
            <p>接管模式：{reportCapture.captureMode === "selective" ? "按键策略接管" : reportCapture.captureMode === "exclusive" ? "独占接管" : "尚未确认"}</p>
            <p>已屏蔽报告数：{reportCapture.suppressedReportCount ?? "尚未确认"}</p>
            <p>本轮组件：{reportCapture.componentLoaded ? "已加载" : "尚未确认加载"}</p>
            <p>设备宿主进程：{reportCapture.hostPid ?? "未取得"}</p>
            <p>收到报告：{reportCapture.reportCount}</p>
          </details> : null}
        </section>
        <div className={styles.cardHeader}>
          {runtime ? <p className={styles.note} role="status">最近按键：{runtime.lastButton ? remoteButtonLabel(runtime.lastButton, snapshot?.buttons ?? []) : "尚未检测到信号"}</p> : null}
          <span className={styles.cardTitle}>切换窗口与移屏
            <RemoteHelp topic="切换窗口与移屏">切换窗口时可用鼠标选择。完整按键支持生效后，可用方向键选择、确认键切换、返回键取消。移屏也需要完整按键支持。选好窗口后按移屏键，10 秒内按左或右移动一次。再按移屏键或返回键可取消，结束后恢复原绑定。</RemoteHelp>
          </span>
        </div>
        {settings?.buttonMappings.some((mapping) => mapping.action === "window_move_hold") ? <div className={styles.statusRow} role="status" aria-live="polite"><span>移屏选择</span><strong>{runtime?.windowMoveState === "choosing" ? "等待左右（10 秒内）" : "未开启"}</strong></div> : null}
        <div className={styles.mappingGrid}>
          {snapshot?.buttons.map((button) => (
            <FieldRow label={button.label} key={button.id}>
              <SelectField aria-label={`${button.label}动作`} value={settings?.buttonMappings.find((mapping) => mapping.button === button.id)?.action ?? "native"} disabled={busy} onChange={(event) => {
                if (!settings) return;
                const action = event.target.value as RemoteAction;
                const buttonMappings = settings.buttonMappings.filter((mapping) => mapping.button !== button.id);
                void controller.updateSettings({ buttonMappings: [...buttonMappings, { button: button.id, action }] });
              }}>
                {snapshot.actions.map((action) => {
                  const available = isRemoteActionAvailable(button.id, action.id) && (action.id !== "window_move_hold" || settings?.enhancedButtonsEnabled === true);
                  return <option value={action.id} key={action.id} disabled={!available}>{action.label}{available ? "" : "（不可用）"}</option>;
                })}
              </SelectField>
              {button.id === "power" ? <span className={styles.note}>仅完整接管时可屏蔽电源键，基本模式仍可能休眠。</span> : null}
            </FieldRow>
          ))}
        </div>
        <div className={styles.shutdownSettings}>
          <FieldRow label="关机长按时长"><RangeNumberField label="关机长按时长" min={2} max={10} unit="秒" value={settings?.shutdownHoldSeconds ?? 3} disabled={busy} onChange={(shutdownHoldSeconds) => controller.updateSettings({ shutdownHoldSeconds })} /></FieldRow>
          <div className={styles.cardTitle}>
            <span className={styles.note}>仅对“长按关机”生效，提前松开可取消。</span>
            <RemoteHelp topic="长按关机">可将电视键或菜单键设为“长按关机”。电源键保持原生时沿用 Windows 电源行为。按满设定时长才关机，提前松开、断开连接、停用遥控器、更改按键映射或长按时长都会取消。</RemoteHelp>
          </div>
        </div>
        <div className={styles.statusRow} role="status" aria-live="polite"><span>关机状态</span><strong>{runtime ? shutdownLabels[runtime.shutdownState] : "—"}</strong></div>
      </SettingsCard>
    </PageScaffold>
  );
}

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
import { InlineNotice } from "../../components/primitives/InlineNotice";
import { FieldRow, SwitchRow } from "../static/SettingsRows";
import styles from "./RemoteVoicePage.module.css";

const connectionLabels = {
  disabled: "已停用", disconnected: "未连接", connecting: "连接中", connected: "已连接", listening: "按键监听中", error: "连接异常"
};
const shutdownLabels = { idle: "未触发", holding: "正在长按", cancelled: "已取消", triggered: "已触发" };
const audioCaptureLabels = { idle: "未录制", armed: "等待下一段语音", recording: "正在录制", ready: "音频已留在内存" };
const reportCaptureLabels = { disabled: "已停用", starting: "启动中", listening: "接收中", observed: "已收到", error: "异常" };

export function RemoteVoicePage() {
  const { state, controller } = useRemoteVoice();
  const { snapshot, pending } = state;
  const settings = snapshot?.settings;
  const runtime = snapshot?.runtime;
  const busy = state.status !== "ready" || pending !== null;
  const deviceMissing = Boolean(settings?.deviceId && !snapshot?.devices.some((device) => device.id === settings.deviceId));
  const outputMissing = Boolean(settings?.audioOutputId && !snapshot?.audioOutputs.some((output) => output.id === settings.audioOutputId));
  const connected = runtime?.connectionState === "connected";
  const connecting = runtime?.connectionState === "connecting";
  const listening = runtime?.connectionState === "listening";
  const selectedOutput = snapshot?.audioOutputs.find((output) => output.id === settings?.audioOutputId);
  const selectedDeviceName = runtime?.deviceName ?? snapshot?.devices.find((device) => device.id === settings?.deviceId)?.name;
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
    <PageScaffold title="遥控器与语音" description="连接已配对的蓝牙遥控器，通过现有输入法说话输入，并调用桌面工具。" contentClassName={styles.scrollArea}>
      {state.status === "loading" ? <InlineNotice variant="pending">正在读取遥控器设置…</InlineNotice> : null}
      {state.error ? <InlineNotice variant="error" className={styles.message}>{state.error}</InlineNotice> : null}
      {state.status === "error" ? <ToolbarRow><Button onClick={() => void controller.reload()}>重试</Button></ToolbarRow> : null}
      {state.realtimeError ? <InlineNotice variant="warning">{state.realtimeError}</InlineNotice> : null}
      <div className={styles.connectionGrid}>
        <SettingsCard>
          <div className={styles.cardHeader}>
            <div className={styles.cardTitle}><Bluetooth24Regular aria-hidden="true" /><SectionTitle>遥控器连接</SectionTitle></div>
            <Button size="inline" icon={<ArrowSync20Regular aria-hidden="true" />} disabled={busy} onClick={() => void controller.refreshDevices()}>
              {pending === "refresh" ? "刷新中…" : "刷新设备"}
            </Button>
          </div>
          <SwitchRow title="启用遥控器" description="随 OpenDeskTools 运行，共用现有托盘" checked={settings?.enabled ?? null} disabled={busy} onChange={(enabled) => void controller.updateSettings({ enabled })} />
          <FieldRow label="已配对设备">
            <SelectField aria-label="已配对遥控器" value={settings?.deviceId ?? ""} disabled={busy || connected || connecting || listening} onChange={(event) => void controller.updateSettings({ deviceId: event.target.value || null })}>
              <option value="">请选择遥控器</option>
              {deviceMissing && <option value={settings?.deviceId ?? ""}>已保存设备（当前不可用）</option>}
              {snapshot?.devices.map((device) => <option value={device.id} key={device.id}>{device.name} · {device.address}</option>)}
            </SelectField>
          </FieldRow>
          <p className={styles.note}>先在 Windows 蓝牙设置中完成配对，再刷新设备。</p>
          {snapshot && snapshot.devices.length === 0 ? <InlineNotice variant="info">没有发现已配对的兼容遥控器。</InlineNotice> : null}
          {deviceMissing ? <InlineNotice variant="warning">已保存的遥控器当前不可用，请打开遥控器并刷新设备。</InlineNotice> : null}
          <div className={styles.statusRow} role="status" aria-live="polite"><span>连接状态</span><strong>{runtime ? connectionLabels[runtime.connectionState] : "—"}</strong></div>
          {selectedDeviceName ? <p className={styles.deviceName}>{selectedDeviceName}</p> : null}
          {runtime?.lastError && runtime.connectionState === "error" ? <InlineNotice variant="error" className={styles.message}>{runtime.lastError}</InlineNotice> : null}
          <ToolbarRow wrap>
            <Button variant="primary" disabled={busy || !settings?.enabled || !settings.deviceId || deviceMissing || connected || connecting || (listening && !settings.voiceEnabled)} onClick={() => void controller.connect()}>
              {pending === "connect" || connecting ? "连接中…" : listening && settings?.voiceEnabled ? "重试语音" : "连接"}
            </Button>
            <Button disabled={busy || (!connected && !connecting && !listening)} onClick={() => void controller.disconnect()}>{pending === "disconnect" ? "断开中…" : "断开"}</Button>
          </ToolbarRow>
        </SettingsCard>
        <SettingsCard>
          <div className={styles.cardTitle}><Mic24Regular aria-hidden="true" /><SectionTitle>语音输入</SectionTitle></div>
          <SwitchRow title="启用语音输入" description="按住遥控器语音键说话，松开后结束" checked={settings?.voiceEnabled ?? null} disabled={busy} onChange={(voiceEnabled) => void controller.updateSettings({ voiceEnabled })} />
          <FieldRow label="虚拟音频输出">
            <SelectField aria-label="虚拟音频输出" value={settings?.audioOutputId ?? ""} disabled={busy || settings?.voiceEnabled === false} onChange={(event) => void controller.updateSettings({ audioOutputId: event.target.value || null })}>
              <option value="">请选择虚拟音频输出</option>
              {outputMissing && <option value={settings?.audioOutputId ?? ""}>已保存音频设备（当前不可用）</option>}
              {snapshot?.audioOutputs.map((output) => <option value={output.id} key={output.id}>{output.name}{output.isVirtualCable ? "（虚拟音频）" : "（非虚拟音频）"}</option>)}
            </SelectField>
          </FieldRow>
          {selectedOutput ? <p className={styles.note}>输出端点：{selectedOutput.name}</p> : null}
          {snapshot ? <InlineNotice variant={selectedOutput?.isVirtualCable ? "info" : "warning"} className={styles.message}>{snapshot.audioRouteMessage}</InlineNotice> : null}
          <p className={styles.note}>按住遥控器语音键说话，松开结束。请将微信输入法“按住说话”设为 Ctrl+Win。</p>
          <details className={styles.setupGuide}>
            <summary>首次使用：输入法与麦克风设置</summary>
            <p>请让目标编辑框使用微信输入法，并将“按住说话”快捷键设为 Ctrl+Win。遥控器按住时开始录音，松开后结束。</p>
            <p>在微信输入法中选择与虚拟输出配对的录音端。例如输出 CABLE Input，对应录音端 CABLE Output。这里的选择仅用于遥控器音频，不会替你修改输入法麦克风或系统默认设备。</p>
          </details>
          <FieldRow label="音量增益"><RangeNumberField label="遥控器音量增益" min={0} max={24} unit="dB" value={settings?.gainDb ?? 0} disabled={busy || settings?.voiceEnabled === false} onChange={(gainDb) => void controller.updateSettings({ gainDb })} /></FieldRow>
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
            <ListRowTitle role="heading" aria-level={3}>音频留样</ListRowTitle>
            <p className={styles.note}>只录下一段按住说话，松开语音键结束，最长 60 秒；保存送入虚拟声卡前的音频，包含当前平滑和音量增益，未增加降噪。</p>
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
        <div className={styles.cardHeader}><SectionTitle>按键动作</SectionTitle><span className={styles.note}>更改即时保存</span></div>
        {runtime?.actionError ? <InlineNotice variant="error" className={styles.message}>按键动作：{runtime.actionError}</InlineNotice> : null}
        <section className={styles.settingsGroup} aria-label="完整按键支持">
          <SwitchRow title="完整按键支持" description="以管理员权限加载原生组件，接管遥控器已知按键" checked={settings ? settings.enhancedButtonsEnabled ?? false : null} disabled={Boolean(fullButtonsIssue)} onChange={(enhancedButtonsEnabled) => void controller.updateSettings({ enhancedButtonsEnabled })} />
          <p className={styles.note}>停用会停止接管并恢复系统基本路径，已加载组件可能驻留至设备宿主退出。</p>
          {fullButtonsIssue ? <p className={styles.note}>{fullButtonsIssue}</p> : null}
          <div className={styles.statusRow} role="status" aria-live="polite"><span>完整按键状态</span><strong>{fullButtonsStateLabel}</strong></div>
          {reportCapture?.error ? <InlineNotice variant="error" className={styles.message}>{reportCapture.error}</InlineNotice> : null}
          {reportCapture && reportCapture.observedButtons.length > 0 ? <p className={styles.note} role="status">已收到：{reportCapture.observedButtons.map((key) => remoteButtonLabel(key, snapshot?.buttons ?? [])).join("、")}。这里只表示收到按键，系统音量和其他动作需分别确认。</p> : null}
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
        <p className={styles.note}>为遥控器已知按键选择 OpenDeskTools 动作。</p>
        <p className={styles.note}>默认“保持原生”会保留按键原有的 Windows 行为。选择工具箱动作后按映射执行；只有选择“禁用此键”才会停用。回车映射每次按住只触发一次，方向键映射支持长按。</p>
        <InlineNotice variant="info">完整按键支持生效后，保持原生的按键直接交给 Windows，设置了映射的按键执行工具箱动作，禁用的按键不响应。关闭或失效后恢复系统基本路径，普通键盘不受影响，语音键仍使用工具箱语音。接收情况看“最近按键”，动作效果需分别确认。</InlineNotice>
        <p className={styles.note}>动作配置仅作用于实际收到的按键信号。可将能被检测到的返回、方向、菜单或 TV 等按键绑定为退格键、音量加、音量减、静音、返回桌面等动作。退格和音量加减支持长按连续触发，松开停止。音量加、音量减键只支持同名音量动作。</p>
        {settings?.buttonMappings.some((mapping) => mapping.action === "switch_window") ? <p className={styles.note}>切换窗口会保持选择器；完整按键支持生效时，用方向键选择、确认键切换、返回键取消，关闭后恢复原绑定。也可使用鼠标选择。</p> : null}
        <p className={styles.note}>双屏移窗：可将主页等按键设为“移屏选择（再按左右）”。先用 TV 选择窗口，再点一下移屏键，10 秒内点左或右移动一次并结束。再点移屏键或按返回可取消；需要完整按键支持生效，左右键结束后恢复原用途。</p>
        {settings?.buttonMappings.some((mapping) => mapping.action === "window_move_hold") ? <div className={styles.statusRow} role="status" aria-live="polite"><span>移屏选择</span><strong>{runtime?.windowMoveState === "choosing" ? "等待左右（10 秒内）" : "未开启"}</strong></div> : null}
        {runtime ? <p className={styles.note} role="status">最近按键：{runtime.lastButton ? remoteButtonLabel(runtime.lastButton, snapshot?.buttons ?? []) : "尚未检测到信号"}。此处反映收到的按键信号，动作是否完成需分别确认。</p> : null}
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
              {button.id === "power" ? <span className={styles.note}>电源键选择“保持原生”时沿用 Windows 电源行为；完整按键支持生效时选择“禁用此键”可屏蔽，基本模式仍可能休眠。长按关机暂用电视键或菜单键。</span> : null}
            </FieldRow>
          ))}
        </div>
        <div className={styles.shutdownSettings}>
          <FieldRow label="关机长按时长"><RangeNumberField label="关机长按时长" min={2} max={10} unit="秒" value={settings?.shutdownHoldSeconds ?? 3} disabled={busy} onChange={(shutdownHoldSeconds) => void controller.updateSettings({ shutdownHoldSeconds })} /></FieldRow>
          <p className={styles.note}>只有映射为“长按关机”的按键，持续按住满 {settings?.shutdownHoldSeconds ?? 3} 秒才会触发关机；提前松开、断开连接、停用遥控器模块，或更改按键映射和长按时长，会取消本次长按。</p>
        </div>
        <div className={styles.statusRow} role="status" aria-live="polite"><span>关机状态</span><strong>{runtime ? shutdownLabels[runtime.shutdownState] : "—"}</strong></div>
        {!snapshot ? <p className={styles.note}>设置读取成功后显示可配置的遥控器按键。</p> : null}
      </SettingsCard>
    </PageScaffold>
  );
}

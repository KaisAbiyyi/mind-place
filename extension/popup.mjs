import { resolveCaptureAdapter, captureMatchesIdentity } from './providers/index.mjs';
import { NATIVE_HOST, validReceipt, withTimeout, isLocked } from './native.mjs';
import { AUTO_PROVIDERS, AUTO_PROVIDER_ORIGINS } from './automatic.mjs';
import { createTranslator, uiLanguage } from './i18n.mjs';
const PROVIDER_NAMES = Object.freeze({ chatgpt: 'ChatGPT', claude: 'Claude', gemini: 'Gemini' });
const DEFAULT_TIMEOUT_MS = 15_000;

export function initPopup({ chromeApi = globalThis.chrome, documentRef = globalThis.document, saveTimeoutMs = DEFAULT_TIMEOUT_MS } = {}) {
  const button = documentRef?.querySelector('#save');
  const status = documentRef?.querySelector('#status');
  const warning = documentRef?.querySelector('#warning');
  const loadHistory = documentRef?.querySelector('#load-history');
  const stop = documentRef?.querySelector('#stop');
  const cancel = documentRef?.querySelector('#cancel');
  const autoToggles = Object.fromEntries(AUTO_PROVIDERS.map(provider => [provider, {
    box: documentRef?.querySelector(`#auto-save-${provider}`),
    tag: documentRef?.querySelector(`#auto-status-${provider}`),
    detail: documentRef?.querySelector(`#auto-detail-${provider}`),
    flight: null,
  }]).filter(([, toggle]) => toggle.box));
  if (!button || !status) return { whenIdle: () => Promise.resolve(), destroy() {} };
  const t = createTranslator(chromeApi);
  const warningBox = documentRef?.querySelector('#warning-box');
  if (documentRef?.documentElement) documentRef.documentElement.lang = uiLanguage(chromeApi);
  for (const node of documentRef?.querySelectorAll?.('[data-i18n]') ?? []) node.textContent = t(node.dataset.i18n);

  let inFlight = null;
  let workerJob = null;
  let pollTimer;
  let destroyed = false;
  let initializing = Boolean(loadHistory && chromeApi?.runtime?.sendMessage);
  const showStatus = (message) => { status.textContent = message; };
  const showWarning = (message = '') => {
    if (!warning) return;
    warning.textContent = message;
    warning.hidden = !message;
    if (warningBox) warningBox.hidden = !message;
  };
  const showFailure = (message) => {
    showWarning('');
    showStatus(message);
  };
  const releaseLostWorker = () => {
    workerJob = null;
    button.disabled = false;
    if (loadHistory) loadHistory.disabled = false;
    if (stop) stop.hidden = true;
    if (cancel) cancel.hidden = true;
    clearTimeout(pollTimer);
    showFailure(t('lostWorker'));
  };
  const renderWorkerJob = (job) => {
    if (destroyed || !job) return;
    workerJob = job;
    showStatus(job.status);
    showWarning(job.warning);
    button.disabled = Boolean(job.active);
    if (loadHistory) loadHistory.disabled = Boolean(job.active);
    const canControl = job.active && ['loading', 'stopping'].includes(job.phase);
    if (stop) { stop.hidden = !canControl; stop.disabled = job.phase !== 'loading'; }
    if (cancel) { cancel.hidden = !canControl; cancel.disabled = false; }
    clearTimeout(pollTimer);
    if (job.active) pollTimer = setTimeout(() => { void refreshWorker(); }, 700);
  };
  const refreshWorker = async () => {
    if (destroyed || !chromeApi?.runtime?.sendMessage || !loadHistory) return;
    try {
      const result = await withTimeout(chromeApi.runtime.sendMessage({ type: 'capture-status' }), 5000);
      if (!result?.job && workerJob?.active) { releaseLostWorker(); return; }
      renderWorkerJob(result?.job);
    } catch {
      if (workerJob?.active) releaseLostWorker();
    }
  };
  const runScrollingSave = async () => {
    showWarning('');
    showStatus(t('startingHistory'));
    const result = await withTimeout(chromeApi.runtime.sendMessage({ type: 'start-capture', loadHistory: true }), 5000);
    if (!result?.job) throw new Error(t('workerNotStarted'));
    renderWorkerJob(result.job);
  };
  const onControl = (action) => {
    if (!workerJob?.active) return;
    void withTimeout(chromeApi.runtime.sendMessage({ type: 'capture-control', operationId: workerJob.operationId, action }), 5000)
      .then((response) => renderWorkerJob(response?.job))
      .catch(() => showStatus(t('useControls')));
  };
  const onStop = () => onControl('stop');
  const onCancel = () => onControl('cancel');
  stop?.addEventListener('click', onStop);
  cancel?.addEventListener('click', onCancel);
  if (initializing) button.disabled = true;
  const initialization = refreshWorker().finally(() => {
    initializing = false;
    if (!workerJob?.active && !inFlight) button.disabled = false;
  });
  const setRow = (provider, label, tone = '', detail = '') => {
    const toggle = autoToggles[provider];
    if (!toggle) return;
    if (toggle.tag) { toggle.tag.textContent = label; toggle.tag.dataset.tone = tone; }
    if (toggle.detail) { toggle.detail.textContent = detail; toggle.detail.hidden = !detail; }
  };
  const renderProvider = (provider, enabled, statusValue, error) => {
    const toggle = autoToggles[provider];
    if (destroyed || !toggle) return;
    toggle.box.checked = enabled === true;
    if (error) setRow(provider, enabled ? t('tag.error') : t('tag.off'), 'warn', error);
    else if (!enabled) setRow(provider, t('tag.off'));
    else if (statusValue?.state === 'locked') setRow(provider, t('tag.locked'), 'warn', t('locked'));
    else if (statusValue?.state === 'error') setRow(provider, t('tag.error'), 'warn', statusValue.message);
    else if (statusValue?.state === 'saved' && Number.isInteger(statusValue.messageCount)) {
      setRow(provider, t('tag.saved', { count: statusValue.messageCount }), 'ok');
    } else setRow(provider, t('tag.on'), 'ok');
  };
  const renderAutomatic = response => {
    for (const provider of Object.keys(autoToggles)) {
      renderProvider(provider, response?.providers?.[provider] === true, response?.statusByProvider?.[provider]);
    }
  };
  const anyToggle = Object.keys(autoToggles).length > 0;
  const automaticInitialization = anyToggle && chromeApi?.runtime?.sendMessage
    ? withTimeout(chromeApi.runtime.sendMessage({ type: 'auto-saving-state' }), 5000)
      .then(renderAutomatic, error => {
        for (const provider of Object.keys(autoToggles)) setRow(provider, t('tag.error'), 'warn', t('statusUnavailable', { detail: String(error?.message ?? error).slice(0, 300) }));
      })
      .finally(() => { if (!destroyed) for (const toggle of Object.values(autoToggles)) toggle.box.disabled = false; })
    : Promise.resolve();
  for (const toggle of Object.values(autoToggles)) toggle.box.disabled = true;
  const onAutoChange = event => {
    const provider = event?.currentTarget?.dataset?.provider ?? event?.target?.dataset?.provider;
    const toggle = autoToggles[provider];
    if (!toggle || toggle.flight) return;
    const requested = toggle.box.checked;
    const name = PROVIDER_NAMES[provider] ?? provider;
    let requesting = requested;
    let activationStage = requested ? t('stageRequest', { name }) : t('stageUpdate');
    toggle.box.disabled = true;
    // Request in the checkbox gesture, before any await, as required by Chromium.
    // Only this provider's own origin is requested.
    let permission;
    try { permission = requested ? chromeApi.permissions.request({ origins: [...AUTO_PROVIDER_ORIGINS[provider]] }) : Promise.resolve(true); }
    catch (error) { permission = Promise.reject(error); }
    toggle.flight = Promise.resolve(permission).then(async granted => {
      if (!granted) { renderProvider(provider, false, undefined, t('notGranted', { name })); return; }
      requesting = false;
      activationStage = t('stageUpdate');
      const response = await withTimeout(chromeApi.runtime.sendMessage({ type: 'set-auto-saving', provider, enabled: requested }), 10_000);
      if (typeof response?.enabled !== 'boolean') throw new Error(t('noAcknowledgement'));
      renderProvider(provider, response.enabled, undefined, response.error);
    }).catch(async error => {
      if (requesting) toggle.box.checked = false;
      const detail = error?.message === 'MIND_PLACE_TIMEOUT' ? t('settingTimeout') : String(error?.message ?? error).slice(0, 300);
      setRow(provider, t('tag.error'), 'warn', t('changeFailed', { stage: activationStage, detail }));
      if (!requesting) {
        try {
          const current = await withTimeout(chromeApi.runtime.sendMessage({ type: 'auto-saving-state' }), 3000);
          if (!destroyed && typeof current?.providers?.[provider] === 'boolean') toggle.box.checked = current.providers[provider];
        } catch { /* Keep the explicit uncertain acknowledgement visible. */ }
      }
    }).finally(() => { if (!destroyed) toggle.box.disabled = false; toggle.flight = null; });
  };
  for (const toggle of Object.values(autoToggles)) toggle.box.addEventListener('click', onAutoChange);
  const onAutoStorage = (changes, area) => {
    if (destroyed || area !== 'local') return;
    if (changes.automaticSavingProviders) {
      for (const provider of Object.keys(autoToggles)) {
        const enabled = changes.automaticSavingProviders.newValue?.[provider] === true;
        if (autoToggles[provider].box.checked !== enabled) renderProvider(provider, enabled);
      }
    }
    for (const [provider, value] of Object.entries(changes.automaticSavingStatusByProvider?.newValue ?? {})) {
      if (autoToggles[provider]?.box.checked) renderProvider(provider, true, value);
    }
  };
  chromeApi.storage?.onChanged?.addListener(onAutoStorage);

  const runSave = async () => {
    if (!chromeApi?.tabs || !chromeApi?.scripting || !chromeApi?.runtime) {
      showFailure(t('apisUnavailable'));
      return;
    }
    const deadline = Date.now() + saveTimeoutMs;
    const bounded = (startRequest) => {
      const remainingMs = deadline - Date.now();
      if (remainingMs <= 0) return Promise.reject(new Error('MIND_PLACE_TIMEOUT'));
      try {
        return withTimeout(Promise.resolve(startRequest()), remainingMs);
      } catch (error) {
        return Promise.reject(error);
      }
    };
    showWarning('');
    showStatus(t('checkingTab'));

    let tab;
    try {
      const activeTabs = await bounded(() => chromeApi.tabs.query({ active: true, currentWindow: true }));
      tab = activeTabs?.[0];
    } catch {
      showFailure(t('tabReadFailed'));
      return;
    }
    if (!tab || !Number.isInteger(tab.id) || typeof tab.url !== 'string') {
      showFailure(t('noTab'));
      return;
    }
    if (tab.incognito === true) {
      showFailure(t('privateTab'));
      return;
    }
    const selected = resolveCaptureAdapter(tab.url);
    if (!selected || !selected.adapter.capabilities.manualDom) {
      showFailure(t('unsupported'));
      return;
    }
    const { adapter, identity } = selected;

    showStatus(t('reading'));
    let frames;
    try {
      frames = await bounded(() => chromeApi.scripting.executeScript({
        target: { tabId: tab.id },
        func: adapter.capture,
      }));
    } catch {
      showFailure(t('pageReadFailed'));
      return;
    }
    const result = frames?.find(frame => frame.frameId === 0)?.result;
    if (!result?.ok || !result.capture) {
      showFailure(result?.error || t('notReadable'));
      return;
    }
    const capture = result.capture;
    if (!captureMatchesIdentity(adapter, identity, capture, false)) {
      showFailure(t('contractChanged'));
      return;
    }

    let currentTab;
    try {
      currentTab = await bounded(() => chromeApi.tabs.get(tab.id));
    } catch {
      showFailure(t('tabClosed'));
      return;
    }
    if (!currentTab || currentTab.incognito === true || currentTab.url !== identity.sourceUrl) {
      showFailure(t('tabNavigated'));
      return;
    }

    showStatus(t('saving'));
    let receipt;
    try {
      const request = { protocol: 1, operation: 'save', capture };
      receipt = await bounded(() => chromeApi.runtime.sendNativeMessage(NATIVE_HOST, request));
    } catch (error) {
      if (error?.message === 'MIND_PLACE_TIMEOUT') {
        showFailure(t('saveTimeout'));
      } else {
        showFailure(t('hostUnavailable'));
      }
      return;
    }
    if (receipt?.ok === false) {
      if (isLocked(receipt.error)) { showFailure(t('locked')); return; }
      const detail = typeof receipt.error === 'string' ? ` ${receipt.error.slice(0, 300)}` : '';
      showFailure(t('rejected', { detail }));
      return;
    }
    if (!validReceipt(receipt, capture.completeness, capture.messages.length)) {
      showFailure(t('noReceipt'));
      return;
    }

    showStatus(t(receipt.unchanged ? 'unchangedResult' : 'savedResult', { count: receipt.message_count }));
    const receiptWarnings = [...new Set([...(capture.warnings ?? []), ...receipt.warnings])].slice(0, 4);
    showWarning(receiptWarnings.join(' '));
  };

  const onClick = () => {
    if (initializing || inFlight || workerJob?.active) return;
    button.disabled = true;
    const providerSave = async () => {
      // One-shot saves already bound every browser operation to a deadline.
      // Only query first when the user requested history scrolling, and bound
      // this new routing query too (a suspended Chrome tab may never reply).
      if (!loadHistory?.checked) return runSave();
      if (!chromeApi?.tabs?.query) return runScrollingSave();
      let tabs;
      try {
        tabs = await withTimeout(
          chromeApi.tabs.query({ active: true, currentWindow: true }),
          Math.min(saveTimeoutMs, 5000),
        );
      } catch {
        showFailure(t('checkTimeout'));
        return;
      }
      const selected = resolveCaptureAdapter(tabs?.[0]?.url ?? '');
      if (!selected || selected.adapter.capabilities.manualHistory) return runScrollingSave();
      loadHistory.checked = false;
      return runSave();
    };
    inFlight = providerSave().catch(() => {
      showFailure(t('timedOutSave'));
    }).finally(() => {
      button.disabled = Boolean(workerJob?.active);
      inFlight = null;
    });
  };
  button.addEventListener('click', onClick);
  return {
    whenIdle: () => inFlight ?? Object.values(autoToggles).find(toggle => toggle.flight)?.flight ?? Promise.all([initialization, automaticInitialization]),
    destroy: () => {
      destroyed = true;
      clearTimeout(pollTimer);
      button.removeEventListener('click', onClick);
      stop?.removeEventListener('click', onStop);
      cancel?.removeEventListener('click', onCancel);
      for (const toggle of Object.values(autoToggles)) toggle.box.removeEventListener('click', onAutoChange);
      chromeApi.storage?.onChanged?.removeListener(onAutoStorage);
    },
  };
}

if (typeof document !== 'undefined' && globalThis.chrome) initPopup({ chromeApi: globalThis.chrome, documentRef: document });

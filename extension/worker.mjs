import { resolveCaptureAdapter, captureMatchesIdentity } from './providers/index.mjs';
import { NATIVE_HOST, validReceipt, withTimeout, isLocked } from './native.mjs';
import { initAutomaticSaving } from './automatic.mjs';
import { createTranslator, overlayLabels } from './i18n.mjs';

// Manual jobs require a popup action. The separate automatic coordinator is dormant unless opted in.
export function createCaptureWorker(chromeApi, { saveTimeoutMs = 15_000, captureTimeoutMs = 195_000 } = {}) {
  let job = null;
  const t = createTranslator(chromeApi);
  const publicJob = () => job && ({ operationId: job.operationId, phase: job.phase, active: job.active, status: job.status, warning: job.warning, messageCount: job.messageCount });
  const setStatus = (target, phase, status) => { target.phase = phase; target.status = status; };
  const control = async (target, action) => {
    if (!Number.isInteger(target.tabId) || !target.adapter) return;
    try {
      await withTimeout(chromeApi.scripting.executeScript({ target: { tabId: target.tabId }, func: target.adapter.control, args: [target.operationId, action] }), 3000);
    } catch { /* A closed/navigated tab has no job left to control. */ }
  };
  const run = async (target, loadHistory) => {
    let port;
    let submitted = false;
    let injectionStarted = false;
    let onMessage;
    let onDisconnect;
    try {
      const tabs = await withTimeout(chromeApi.tabs.query({ active: true, currentWindow: true }), 5000);
      const tab = tabs?.[0];
      if (!tab || !Number.isInteger(tab.id)) throw new Error(t('jobNoTab'));
      if (tab.incognito) throw new Error(t('jobPrivate'));
      const selected = resolveCaptureAdapter(tab.url);
      if (!selected) throw new Error(t('unsupported'));
      const { adapter, identity } = selected;
      if (!adapter.capabilities.manualDom) {
        throw new Error(t('jobNoManual'));
      }
      // The worker owns the provider decision so the popup never needs a second
      // tab/permission read; an adapter without manual history reads loaded turns only.
      loadHistory = loadHistory && adapter.capabilities.manualHistory;
      target.adapter = adapter;
      target.tabId = tab.id;
      target.sourceUrl = identity.sourceUrl;
      if (target.cancelled) throw new Error(t('jobCancelled'));

      // connectNative keeps the worker alive only for this bounded job, including popup closure.
      // The one-request Rust host waits for input, then exits after its durable response.
      port = chromeApi.runtime.connectNative(NATIVE_HOST);
      const response = new Promise((resolve, reject) => {
        onMessage = resolve;
        onDisconnect = () => {
          const detail = chromeApi.runtime.lastError?.message;
          reject(new Error(submitted
            ? t('jobAckLost')
            : `${t('jobHostUnavailable')}${detail ? ` ${detail.slice(0, 160)}` : ''}`));
        };
        port.onMessage.addListener(onMessage);
        port.onDisconnect.addListener(onDisconnect);
      });
      // A disconnect can arrive during browser API calls; retain the rejection until awaited.
      response.catch(() => {});
      setStatus(target, 'loading', loadHistory ? t('jobLoadingHistory') : t('jobReadingLoaded'));
      injectionStarted = true;
      const frames = await withTimeout(Promise.race([
        chromeApi.scripting.executeScript({
          target: { tabId: tab.id }, func: adapter.capture,
          args: [{ loadHistory, operationId: target.operationId, maxDurationMs: Math.max(40, Math.min(180_000, captureTimeoutMs - 15_000)), labels: overlayLabels(t) }],
        }),
        response.then(() => { throw new Error('Unexpected native response before a save request.'); }),
      ]), captureTimeoutMs);
      if (target.cancelled) throw new Error(t('jobCancelled'));
      const result = frames?.find((frame) => frame.frameId === 0)?.result;
      if (!result?.ok || !result.capture) throw new Error(result?.error || t('jobPageUnreadable'));
      const capture = result.capture;
      if (!captureMatchesIdentity(adapter, identity, capture, false)) throw new Error(t('jobContractChanged'));
      const currentTab = await withTimeout(chromeApi.tabs.get(tab.id), 5000);
      if (target.cancelled) throw new Error(t('jobCancelled'));
      if (!currentTab || currentTab.incognito || currentTab.url !== identity.sourceUrl) throw new Error(t('jobTabChanged'));
      setStatus(target, 'saving', t('saving'));
      submitted = true;
      port.postMessage({ protocol: 1, operation: 'save', capture });
      const receipt = await withTimeout(response, saveTimeoutMs);
      if (receipt?.ok === false) throw new Error(isLocked(receipt.error) ? t('locked') : t('rejected', { detail: ` ${String(receipt.error ?? '').slice(0, 300)}` }));
      if (!validReceipt(receipt, capture.completeness, capture.messages.length)) throw new Error(t('jobNoReceipt'));
      target.messageCount = receipt.message_count;
      target.warning = [...new Set([...(capture.warnings ?? []), ...receipt.warnings])].slice(0, 4).join(' ');
      setStatus(target, 'saved', t(receipt.unchanged ? 'unchangedResult' : 'savedResult', { count: receipt.message_count }));
    } catch (error) {
      if (injectionStarted && !submitted) await control(target, 'cancel');
      const message = error?.message === 'MIND_PLACE_TIMEOUT'
        ? submitted ? t('jobAckTimeout') : t('jobLoadTimeout')
        : error?.message || t('jobFailed');
      setStatus(target, 'error', message);
    } finally {
      if (port) {
        port.onMessage.removeListener(onMessage);
        port.onDisconnect.removeListener(onDisconnect);
        try { port.disconnect(); } catch { /* Already disconnected. */ }
      }
      target.active = false;
      if (Number.isInteger(target.tabId) && loadHistory) {
        try {
          await withTimeout(chromeApi.scripting.executeScript({ target: { tabId: target.tabId }, func: target.adapter.finish, args: [target.operationId, target.status, t('overlayClose')] }), 3000);
        } catch { /* The final result remains available when the popup is reopened. */ }
      }
    }
  };

  return (message, sender, sendResponse) => {
    if (!message || sender?.id !== chromeApi.runtime.id) return false;
    if (message.type === 'capture-progress') {
      if (job?.active && sender.tab?.id === job.tabId && sender.frameId === 0
        && sender.url === job.sourceUrl && message.operationId === job.operationId
        && Number.isInteger(message.messageCount) && message.messageCount >= 0 && message.messageCount <= 10_000) {
        job.messageCount = message.messageCount;
        job.status = t(job.phase === 'stopping' ? 'jobStopping' : 'jobProgress', { count: job.messageCount });
      }
      sendResponse({ ok: true });
      return true;
    }
    if (sender.tab || sender.url !== chromeApi.runtime.getURL('popup.html')) return false;
    if (message.type === 'capture-status') sendResponse({ job: publicJob() });
    else if (message.type === 'start-capture') {
      if (!job?.active) {
        job = { operationId: crypto.randomUUID(), active: true, phase: 'checking', status: t('checkingTab'), warning: '', messageCount: 0, cancelled: false };
        void run(job, message.loadHistory === true);
      }
      sendResponse({ job: publicJob() });
    } else if (message.type === 'capture-control' && job?.active && message.operationId === job.operationId) {
      if (!['loading', 'stopping'].includes(job.phase) || !['stop', 'cancel'].includes(message.action)) { sendResponse({ job: publicJob() }); return true; }
      if (message.action === 'cancel') job.cancelled = true;
      else setStatus(job, 'stopping', t('jobPreparing'));
      void control(job, message.action);
      sendResponse({ job: publicJob() });
    } else return false;
    return true;
  };
}

if (globalThis.chrome?.runtime?.onMessage) {
  chrome.runtime.onMessage.addListener(createCaptureWorker(chrome));
  initAutomaticSaving(chrome);
}

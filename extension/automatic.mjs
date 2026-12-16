import { CAPTURE_ADAPTERS, captureAdapterForPage, resolveCaptureAdapter, captureMatchesIdentity } from './providers/index.mjs';
import { NATIVE_HOST, validReceipt, withTimeout, LOCKED_MESSAGE, isLocked } from './native.mjs';

// MP-ADR-019 D1: automatic saving is opted in per provider. Each provider owns one
// optional origin and one dynamic observer; enabling or revoking one never touches another.
const automaticAdapters = CAPTURE_ADAPTERS.filter(adapter => adapter.capabilities.automaticLoadedDom && adapter.automatic);
export const AUTO_ORIGINS = Object.freeze(automaticAdapters.flatMap(adapter => adapter.automatic.origins));
export const AUTO_PROVIDERS = Object.freeze(automaticAdapters.map(adapter => adapter.id));
export const AUTO_PROVIDER_ORIGINS = Object.freeze(Object.fromEntries(
  automaticAdapters.map(adapter => [adapter.id, Object.freeze([...adapter.automatic.origins])])));
const PROVIDER_NAMES = Object.freeze({ chatgpt: 'ChatGPT', claude: 'Claude', gemini: 'Gemini' });
const PROVIDERS_KEY = 'automaticSavingProviders';
const STATUS_KEY = 'automaticSavingStatusByProvider';
const LEGACY_KEY = 'automaticSavingEnabled';

export function initAutomaticSaving(chromeApi, { saveTimeoutMs = 15_000, attachmentTimeoutMs = 5000 } = {}) {
  const generation = new Map(AUTO_PROVIDERS.map(id => [id, 0]));
  const pending = new Map();
  const lastSaved = new Map();
  const local = chromeApi.storage.local;
  const adapterFor = id => automaticAdapters.find(adapter => adapter.id === id) ?? null;
  const permitted = adapter => chromeApi.permissions.contains({ origins: [...adapter.automatic.origins] });
  let migration = null;
  const readProviders = async () => {
    const stored = await local.get([PROVIDERS_KEY, LEGACY_KEY]);
    const value = stored[PROVIDERS_KEY];
    if (value && typeof value === 'object') {
      return Object.fromEntries(AUTO_PROVIDERS.map(id => [id, value[id] === true]));
    }
    // One-way upgrade from extension 1.3.x: the legacy switch meant ChatGPT only.
    // Claude and Gemini are never enabled or requested by an upgrade.
    migration ??= (async () => {
      const chatgpt = adapterFor('chatgpt');
      const legacy = stored[LEGACY_KEY] === true && chatgpt !== null && await permitted(chatgpt);
      const providers = Object.fromEntries(AUTO_PROVIDERS.map(id => [id, id === 'chatgpt' && legacy]));
      await local.set({ [PROVIDERS_KEY]: providers });
      return providers;
    })().finally(() => { migration = null; });
    return migration;
  };
  const writeProviders = async providers => {
    await local.set({ [PROVIDERS_KEY]: Object.fromEntries(AUTO_PROVIDERS.map(id => [id, providers[id] === true])) });
  };
  // Serialize every read-modify-write of PROVIDERS_KEY so two quick toggles of
  // different providers cannot overwrite each other's update.
  let providersChain = Promise.resolve();
  const updateProvider = (provider, value) => {
    providersChain = providersChain.catch(() => {}).then(async () => {
      const providers = await readProviders();
      providers[provider] = value;
      await writeProviders(providers);
    });
    return providersChain;
  };
  const enabledFor = async adapter => Boolean(adapter) && (await readProviders())[adapter.id] === true && await permitted(adapter);
  const isPage = sender => sender?.id === chromeApi.runtime.id && sender.frameId === 0
    && Number.isInteger(sender.tab?.id) && !sender.tab.incognito
    && captureAdapterForPage(sender.url)?.capabilities.automaticLoadedDom === true;
  const isPopup = sender => sender?.id === chromeApi.runtime.id && !sender.tab
    && sender.url === chromeApi.runtime.getURL('popup.html');
  let statusChain = Promise.resolve();
  const status = (provider, value) => {
    statusChain = statusChain.catch(() => {}).then(async () => {
      const stored = (await local.get(STATUS_KEY))[STATUS_KEY];
      const next = { ...(stored && typeof stored === 'object' ? stored : {}), [provider]: { ...value, at: new Date().toISOString() } };
      await local.set({ [STATUS_KEY]: next });
    });
    return statusChain;
  };
  const attach = async tab => {
    if (!Number.isInteger(tab?.id) || tab.incognito) return;
    try {
      const adapter = captureAdapterForPage(tab.url);
      if (!adapter?.capabilities.automaticLoadedDom || !adapter.automatic || !await enabledFor(adapter)) return;
      await withTimeout(chromeApi.scripting.executeScript({ target: { tabId: tab.id }, files: [adapter.automatic.observerFile] }), attachmentTimeoutMs);
    } catch { /* A closed/loading tab is attached on its next completed navigation. */ }
  };
  const synchronizeOne = async adapter => {
    const active = await enabledFor(adapter);
    const { scriptId, origins, observerFile } = adapter.automatic;
    const registered = await chromeApi.scripting.getRegisteredContentScripts({ ids: [scriptId] });
    const present = registered.some(script => script.id === scriptId);
    if (!active) {
      if (present) await chromeApi.scripting.unregisterContentScripts({ ids: [scriptId] });
      return false;
    }
    if (!present) await chromeApi.scripting.registerContentScripts([{
      id: scriptId, matches: [...origins], js: [observerFile],
      allFrames: false, runAt: 'document_idle', persistAcrossSessions: true,
    }]);
    const tabs = await chromeApi.tabs.query({ url: [...origins] });
    // A frozen/discarded tab must not delay the user's setting acknowledgement.
    void Promise.allSettled(tabs.map(attach));
    return true;
  };
  const synchronize = async () => {
    const results = {};
    for (const adapter of automaticAdapters) results[adapter.id] = await synchronizeOne(adapter);
    return results;
  };
  const setProviderEnabled = async (provider, requested) => {
    const adapter = adapterFor(provider);
    if (!adapter) return { provider, enabled: false, error: 'This provider does not support automatic saving.' };
    generation.set(provider, generation.get(provider) + 1);
    for (const [tabId, saved] of lastSaved) if (saved.provider === provider) lastSaved.delete(tabId);
    if (requested && !await permitted(adapter)) {
      await updateProvider(provider, false);
      const host = adapter.automatic.origins[0].replace(/^https:\/\//, '').replace(/\/\*$/, '');
      return { provider, enabled: false, error: `Allow access to ${host} to enable automatic saving for ${PROVIDER_NAMES[provider] ?? provider}.` };
    }
    await updateProvider(provider, requested);
    if (!requested) {
      const tabs = await chromeApi.tabs.query({ url: [...adapter.automatic.origins] });
      void Promise.allSettled(tabs.filter(tab => !tab.incognito).map(tab =>
        withTimeout(chromeApi.tabs.sendMessage(tab.id, { type: 'auto-saving-disabled', provider }), attachmentTimeoutMs)));
    }
    await synchronizeOne(adapter);
    if (!requested) await chromeApi.permissions.remove({ origins: [...adapter.automatic.origins] });
    return { provider, enabled: requested };
  };
  const saveWindow = async (sourceUrl, sender) => {
    const selected = resolveCaptureAdapter(sourceUrl);
    // A same-document navigation can retain the sender's document-start URL.
    // Trust the live tab URL checked here and after capture, never a requested URL alone.
    if (!selected || !selected.adapter.capabilities.automaticLoadedDom || !selected.adapter.automatic) return { ok: false };
    const { adapter, identity } = selected;
    const provider = adapter.id;
    const token = generation.get(provider);
    if (!await enabledFor(adapter)) return { ok: false, enabled: false };
    const tab = await chromeApi.tabs.get(sender.tab.id);
    if (!tab || tab.incognito || tab.url !== sourceUrl) return { ok: false };
    const frames = await withTimeout(chromeApi.scripting.executeScript({
      target: { tabId: tab.id }, func: adapter.capture,
      args: [{ automatic: true, loadHistory: false }],
    }), 5000);
    const result = frames.find(frame => frame.frameId === 0)?.result;
    if (!result?.ok) return { ok: false, error: result?.error, provider };
    const capture = result.capture;
    if (!captureMatchesIdentity(adapter, identity, capture, true)) return { ok: false };
    const current = await chromeApi.tabs.get(tab.id);
    if (token !== generation.get(provider) || !await enabledFor(adapter) || !current || current.incognito || current.url !== sourceUrl) return { ok: false };
    const bytes = new TextEncoder().encode(JSON.stringify({ ...capture, captured_at: '' }));
    const signature = [...new Uint8Array(await crypto.subtle.digest('SHA-256', bytes))]
      .map(byte => byte.toString(16).padStart(2, '0')).join('');
    if (lastSaved.get(tab.id)?.signature === signature) return { ok: true, unchanged: true };
    // Recheck opt-out immediately before submitting. An already submitted durable write cannot be recalled.
    if (token !== generation.get(provider) || !await enabledFor(adapter)) return { ok: false, enabled: false };
    let receipt;
    try {
      receipt = await withTimeout(chromeApi.runtime.sendNativeMessage(NATIVE_HOST, {
        protocol: 1, operation: 'save', capture,
      }), saveTimeoutMs);
    } catch (error) {
      throw Object.assign(new Error(String(error?.message ?? error)), { nativeSubmitted: true, provider });
    }
    if (receipt?.ok === false) throw Object.assign(new Error(String(receipt.error ?? 'Native host rejected the save.').slice(0, 300)), { provider });
    if (!validReceipt(receipt, 'partial', capture.messages.length)) throw Object.assign(new Error('No valid save receipt.'), { nativeSubmitted: true, provider });
    if (token === generation.get(provider)) lastSaved.set(tab.id, { provider, signature });
    await status(provider, { state: 'saved', message: `${receipt.unchanged ? 'Already saved' : 'Saved'} automatically: ${receipt.message_count} loaded messages; partial capture.`, messageCount: receipt.message_count });
    return { ok: true, unchanged: receipt.unchanged };
  };
  const queueWindow = (message, sender) => {
    const tabId = sender.tab.id;
    const existing = pending.get(tabId);
    if (existing) { existing.next = { message, sender }; return existing.promise; }
    const task = { next: { message, sender } };
    task.promise = (async () => {
      let result;
      while (task.next) {
        const next = task.next;
        task.next = null;
        const provider = captureAdapterForPage(next.sender.url)?.id ?? 'unknown';
        try {
          result = await saveWindow(next.message.sourceUrl, next.sender);
          if (result.error) await status(provider, { state: 'error', message: result.error });
        } catch (error) {
          const uncertain = error?.nativeSubmitted || error?.message === 'MIND_PLACE_TIMEOUT';
          const locked = !uncertain && isLocked(error?.message);
          const text = locked ? LOCKED_MESSAGE : uncertain ? 'Automatic native host acknowledgement is unavailable; it may have been saved. Check Mind Place and its capture setup before retrying.'
            : `Automatic save failed. Check Mind Place → Manual capture setup / native host registration. ${String(error?.message ?? '').slice(0, 300)}`;
          await status(error?.provider ?? provider, { state: locked ? 'locked' : 'error', message: text });
          result = { ok: false, error: text };
        }
      }
      return result;
    })().finally(() => pending.delete(tabId));
    pending.set(tabId, task);
    return task.promise;
  };
  const state = async () => {
    const providers = {};
    for (const adapter of automaticAdapters) providers[adapter.id] = await enabledFor(adapter);
    const stored = (await local.get(STATUS_KEY))[STATUS_KEY];
    return { providers, statusByProvider: stored && typeof stored === 'object' ? stored : {} };
  };
  const onMessage = (message, sender, respond) => {
    if (!message || !['auto-page-state', 'auto-saving-state', 'set-auto-saving', 'auto-capture'].includes(message.type)) return false;
    let operation;
    if (message.type === 'auto-page-state' && isPage(sender)) {
      const adapter = captureAdapterForPage(sender.url);
      operation = enabledFor(adapter).then(value => ({ enabled: value, provider: adapter.id }));
    } else if (message.type === 'auto-saving-state' && isPopup(sender)) operation = state();
    else if (message.type === 'set-auto-saving' && isPopup(sender)) {
      // A request without a provider is the 1.3.x shape and is scoped strictly to ChatGPT.
      const provider = message.provider === undefined ? 'chatgpt' : message.provider;
      operation = AUTO_PROVIDERS.includes(provider)
        ? setProviderEnabled(provider, message.enabled === true)
        : Promise.resolve({ provider, enabled: false, error: 'Unknown automatic saving provider.' });
    } else if (message.type === 'auto-capture' && isPage(sender)) operation = queueWindow(message, sender);
    else return false;
    operation.then(respond, error => respond({ ok: false, enabled: false, error: String(error?.message ?? error).slice(0, 300) }));
    return true;
  };
  chromeApi.runtime.onMessage.addListener(onMessage);
  const reconcile = () => { void synchronize().catch(() => {}); };
  chromeApi.runtime.onStartup.addListener(reconcile);
  chromeApi.runtime.onInstalled.addListener(reconcile);
  chromeApi.tabs.onUpdated.addListener((id, change, tab) => {
    if (change.status === 'complete' || change.url) void attach({ ...tab, id }).catch(() => {});
  });
  chromeApi.tabs.onRemoved.addListener(id => { lastSaved.delete(id); });
  // Revoking one origin in the browser disables only the provider that lost access.
  chromeApi.permissions.onRemoved.addListener(() => {
    void (async () => {
      const providers = await readProviders();
      for (const adapter of automaticAdapters) {
        if (providers[adapter.id] && !await permitted(adapter)) await setProviderEnabled(adapter.id, false);
      }
    })().catch(() => {});
  });
  const ready = synchronize().catch(() => false);
  return { onMessage, ready };
}

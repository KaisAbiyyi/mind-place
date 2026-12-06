export const UI2_SHELL_FEATURE_FLAG = "mind_place.ui2.shell.preview";
/** The only stored value that selects the classic interface. */
export const UI2_SHELL_CLASSIC_OPT_OUT = "disabled";

export interface Ui2FlagStorage {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem?(key: string): void;
}

function browserStorage(): Ui2FlagStorage | undefined {
  try {
    return globalThis.localStorage;
  } catch {
    return undefined;
  }
}

/**
 * MP-UI2-12 soft cutover: UI2 is the default shell. Only the exact value
 * "disabled" (written by "Open classic interface") opts out to the classic
 * reader during owner qualification. Missing, unreadable or unknown values
 * select UI2. The classic fallback is removed in the hard-cutover cleanup.
 */
export function isUi2ShellEnabled(storage: Ui2FlagStorage | undefined = browserStorage()): boolean {
  try {
    return storage?.getItem(UI2_SHELL_FEATURE_FLAG) !== UI2_SHELL_CLASSIC_OPT_OUT;
  } catch {
    return true;
  }
}

export function setUi2ShellEnabled(enabled: boolean, storage: Ui2FlagStorage | undefined = browserStorage()): boolean {
  if (!storage) return false;
  try {
    storage.setItem(UI2_SHELL_FEATURE_FLAG, enabled ? "enabled" : UI2_SHELL_CLASSIC_OPT_OUT);
    return true;
  } catch {
    return false;
  }
}

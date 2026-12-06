import { UI2_MAP_NAMES, type Ui2DensityMode, type Ui2MapName, type Ui2ThemeMode } from "../ui-kit/index.js";

/** Device-only appearance choices. Never sent anywhere; no secret lives here. */
export interface Ui2Preferences {
  theme: Ui2ThemeMode;
  density: Ui2DensityMode;
  reducedMotion: boolean;
  mapName: Ui2MapName;
}

export interface Ui2PreferenceStorage {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

export interface Ui2PreferencesController {
  get(): Ui2Preferences;
  set(patch: Partial<Ui2Preferences>): void;
  subscribe(listener: (preferences: Ui2Preferences) => void): () => void;
  /**
   * Applies the preferences to the page root (and keeps doing so on change).
   * Returns a function that puts the previous attributes back.
   */
  attach(root: HTMLElement): () => void;
}

export const UI2_PREFERENCES_STORAGE_KEY = "mind_place.ui2.preferences";
const MAX_STORED_CHARS = 512;

export const UI2_DEFAULT_PREFERENCES: Ui2Preferences = Object.freeze({
  theme: "system",
  density: "comfortable",
  reducedMotion: false,
  mapName: UI2_MAP_NAMES[0],
});

const THEMES: readonly Ui2ThemeMode[] = ["system", "light", "dark"];
const DENSITIES: readonly Ui2DensityMode[] = ["comfortable", "compact"];

/** Keeps only known values; anything else falls back to the default. */
export function sanitizeUi2Preferences(value: unknown): Ui2Preferences {
  const out: Ui2Preferences = { ...UI2_DEFAULT_PREFERENCES };
  if (typeof value !== "object" || value === null || Array.isArray(value)) return out;
  const raw = value as Record<string, unknown>;
  if (THEMES.includes(raw.theme as Ui2ThemeMode)) out.theme = raw.theme as Ui2ThemeMode;
  if (DENSITIES.includes(raw.density as Ui2DensityMode)) out.density = raw.density as Ui2DensityMode;
  if (typeof raw.reducedMotion === "boolean") out.reducedMotion = raw.reducedMotion;
  if ((UI2_MAP_NAMES as readonly string[]).includes(raw.mapName as string)) out.mapName = raw.mapName as Ui2MapName;
  return out;
}

function read(storage: Ui2PreferenceStorage | undefined): Ui2Preferences {
  try {
    const text = storage?.getItem(UI2_PREFERENCES_STORAGE_KEY);
    if (!text || text.length > MAX_STORED_CHARS) return { ...UI2_DEFAULT_PREFERENCES };
    return sanitizeUi2Preferences(JSON.parse(text));
  } catch {
    return { ...UI2_DEFAULT_PREFERENCES };
  }
}

const ATTRIBUTES = ["data-theme", "data-density", "data-reduced-motion"] as const;
const PREFERENCE_KEYS: readonly (keyof Ui2Preferences)[] = ["theme", "density", "reducedMotion", "mapName"];

function apply(root: HTMLElement, preferences: Ui2Preferences): void {
  if (preferences.theme === "system") root.removeAttribute("data-theme");
  else root.setAttribute("data-theme", preferences.theme);
  root.setAttribute("data-density", preferences.density);
  if (preferences.reducedMotion) root.setAttribute("data-reduced-motion", "true");
  else root.removeAttribute("data-reduced-motion");
}

export function createUi2Preferences(options: { storage?: Ui2PreferenceStorage } = {}): Ui2PreferencesController {
  let current = read(options.storage);
  const listeners = new Set<(preferences: Ui2Preferences) => void>();
  const roots = new Set<HTMLElement>();
  return {
    get: () => ({ ...current }),
    set(patch) {
      const next = sanitizeUi2Preferences({ ...current, ...patch });
      if (PREFERENCE_KEYS.every((key) => next[key] === current[key])) return;
      current = next;
      try {
        options.storage?.setItem(UI2_PREFERENCES_STORAGE_KEY, JSON.stringify(current));
      } catch {
        // Storage may be full or blocked; the choice still applies until Lock.
      }
      for (const root of roots) apply(root, current);
      for (const listener of [...listeners]) listener({ ...current });
    },
    subscribe(listener) {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    attach(root) {
      const previous = ATTRIBUTES.map((name) => [name, root.getAttribute(name)] as const);
      roots.add(root);
      apply(root, current);
      return () => {
        roots.delete(root);
        for (const [name, value] of previous) {
          if (value === null) root.removeAttribute(name);
          else root.setAttribute(name, value);
        }
      };
    },
  };
}


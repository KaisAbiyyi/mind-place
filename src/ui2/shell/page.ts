import type { Ui2I18nController } from "../i18n/index.js";
import type { Ui2Destination } from "../ui-kit/index.js";
import type { Ui2PreferencesController } from "./preferences.js";

/**
 * A destination page mounted inside the shell (MP-UI2-09 and later tasks).
 * The shell owns navigation, the top bar and the page heading; a page owns
 * everything below the heading. A page is created when the owner opens its
 * destination and destroyed when they leave it or the shell is destroyed
 * (Lock), so it must clear anything secret in `destroy()`.
 */
export interface Ui2PageHandle {
  readonly element: HTMLElement;
  destroy(): void;
}

export interface Ui2PageContext {
  readonly doc: Document;
  readonly i18n: Ui2I18nController;
  /** Device-only appearance choices the shell applies (Settings changes them). */
  readonly preferences?: Ui2PreferencesController;
  /** Locks Mind Place, exactly like the top-bar Lock button. */
  readonly lock?: () => void;
  /** Optional: go to another destination by its static path (never a record ID). */
  navigate?(path: string): void;
}

export type Ui2PageFactory = (context: Ui2PageContext) => Ui2PageHandle;
export type Ui2PageMap = Partial<Record<Ui2Destination, Ui2PageFactory>>;

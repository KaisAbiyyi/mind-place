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

/**
 * A page that opens one record (for example a chat) tells the shell its title
 * so the breadcrumb reads `Home > Archive > title`. The page then owns the
 * heading. `onBack` runs when the owner picks the destination crumb.
 */
export interface Ui2PageDetail {
  readonly title: string;
  onBack(): void;
}

/**
 * The record a destination should open first (a chat or a memory chosen in
 * Search or on Home). It is handed over in memory once and never put in the URL.
 */
export interface Ui2OpenRequest {
  readonly kind: "chat" | "memory" | "map";
  readonly id: string;
}

export type Ui2Navigate = (path: string, open?: Ui2OpenRequest) => void;

export interface Ui2PageContext {
  readonly doc: Document;
  readonly i18n: Ui2I18nController;
  /** Optional: only pages with a detail view use it. Passing null returns to the destination root. */
  setDetail?(detail: Ui2PageDetail | null): void;
  /** Optional: go to another destination by its static path; `open` names the record to show there. */
  navigate?: Ui2Navigate;
  /** Set when the page is created to show one record. A record that is gone leaves the page itself. */
  readonly open?: Ui2OpenRequest;
  /** Device-only appearance choices the shell applies (Settings changes them). */
  readonly preferences?: Ui2PreferencesController;
  /** Locks Mind Place, exactly like the top-bar Lock button. */
  readonly lock?: () => void;
}

export type Ui2PageFactory = (context: Ui2PageContext) => Ui2PageHandle;
export type Ui2PageMap = Partial<Record<Ui2Destination, Ui2PageFactory>>;

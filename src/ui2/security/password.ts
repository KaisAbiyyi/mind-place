import type { Ui2I18nController, Ui2TranslationKey } from "../i18n/index.js";

/** MP-SEC-13: new passwords need this many characters; old ones still unlock. */
export const NEW_SECRET_MIN = 12;
export const SECRET_MAX = 256;

export function isLongEnough(value: string): boolean {
  return [...value].length >= NEW_SECRET_MIN;
}

/** Plain length-based hint. It never claims a password is safe. */
export function strengthKey(value: string): Ui2TranslationKey | null {
  if (!value) return null;
  const length = [...value].length;
  if (length < NEW_SECRET_MIN) return "gate.strength.short";
  return length < 16 ? "gate.strength.ok" : "gate.strength.strong";
}

/** A live hint under a new-password field, announced politely. */
export function addStrengthHint(doc: Document, i18n: Ui2I18nController, wrap: HTMLElement, input: HTMLInputElement): () => void {
  const line = doc.createElement("p");
  line.className = "ui2-field-hint";
  line.dataset.ui2Strength = "";
  line.setAttribute("role", "status");
  const paint = () => {
    const key = strengthKey(input.value);
    line.textContent = key ? i18n.t(key) : "";
    line.hidden = !key;
  };
  input.addEventListener("input", paint);
  wrap.append(line);
  paint();
  return paint;
}

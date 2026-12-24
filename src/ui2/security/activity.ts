import type { Invoke } from "../../reader.js";

const EVENTS = ["pointerdown", "pointermove", "keydown", "wheel"] as const;
const REPORT_EVERY_MS = 30_000;

/**
 * Tell the desktop the person is here, so the idle lock waits. Nothing about
 * what was done is sent. Returns the function that stops watching.
 */
export function reportUserActivity(target: EventTarget, invoke: Invoke, now: () => number = Date.now): () => void {
  let last = Number.NEGATIVE_INFINITY;
  const note = () => {
    const at = now();
    if (at - last < REPORT_EVERY_MS) return;
    last = at;
    void invoke("note_user_activity").catch(() => {});
  };
  const options: AddEventListenerOptions = { capture: true, passive: true };
  for (const name of EVENTS) target.addEventListener(name, note, options);
  return () => {
    for (const name of EVENTS) target.removeEventListener(name, note, options);
  };
}

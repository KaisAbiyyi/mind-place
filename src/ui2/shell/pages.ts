import type { ClipboardWriter, Invoke } from "../../reader.js";
import { createArchivePage, type ArchiveUpdates } from "../chats/page.js";
import { createConnectionsPage } from "../connections/page.js";
import { createConstellationPage } from "../constellation/page.js";
import { createMemoryPage } from "../memory/page.js";
import { createSourcesPage } from "../sources/page.js";
import { createSettingsPage } from "../settings/page.js";
import { createHomePage } from "../home/page.js";
import type { Ui2PageMap } from "./page.js";

export interface Ui2PageServices {
  /** Epoch-fenced native call. A page never receives the unfenced invoke. */
  invoke: Invoke;
  clipboard?: ClipboardWriter;
  /** "A chat was just saved" signal from the desktop. */
  archiveUpdates?: ArchiveUpdates;
}

/** Pages the shell can mount. Destinations not listed keep the "not ready" placeholder. */
export function createUi2Pages(services: Ui2PageServices): Ui2PageMap {
  return {
    memory: (context) => createMemoryPage({ ...context, invoke: services.invoke }),
    home: (context) => createHomePage({ ...context, invoke: services.invoke }),
    archive: (context) =>
      createArchivePage({
        ...context,
        invoke: services.invoke,
        ...(services.clipboard ? { clipboard: services.clipboard } : {}),
        ...(services.archiveUpdates ? { archiveUpdates: services.archiveUpdates } : {}),
      }),
    constellation: ({ doc, i18n, open }) =>
      createConstellationPage({ doc, i18n, invoke: services.invoke, ...(open ? { open } : {}) }),
    sources: ({ doc, i18n }) => createSourcesPage({ doc, i18n, invoke: services.invoke }),
    connections: ({ doc, i18n }) =>
      createConnectionsPage({
        doc,
        i18n,
        invoke: services.invoke,
        ...(services.clipboard ? { clipboard: services.clipboard } : {}),
      }),
    settings: (context) => createSettingsPage({ ...context, invoke: services.invoke }),
  };
}

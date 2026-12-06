# MP-UI2-10 design gap ledger: Settings (with Health)

Guide version implemented: `docs/ui/evidence/mp-ui2/wireframe-v1.html` (sha256 prefix `2b4bbce50a079516`). It is not edited.

Screens touched:
- the Settings page (`src/ui2/settings/`);
- the Back up dialog;
- the shell, which now applies the saved appearance and uses the chosen map name in the sidebar, breadcrumb and page heading.

Status: written **before** the UI code. Every row below uses only the pattern catalog (`UI-PRINCIPLES.md` section 5) and the token set (section 7):
- no new colors, sizes, radii, spacings or control styles;
- the guide and `routes.ts` are not edited.

Replaces the classic `settings-workspace.ts` and `health-workspace.ts`. The classic files stay until the cutover phase deletes them.

## Data behind the page

All calls are existing desktop owner commands through the shell's epoch-fenced invoke. No backend change.

| Command | Used for |
| --- | --- |
| `get_security_status` | `vault_mode` (encrypted or legacy) for the Encryption, Backup and Recovery rows. `locked`, `epoch` and `retry_after_ms` are not shown. |
| `get_archive_index_stats` | Search status: whether search answers, and how many saved chats it covers. |
| `rebuild_archive_index` | Rebuild search. |
| `create_vault_online_backup(destination, generation)` | Back up: MP-9E online backup. Encrypted vault only, a new folder, never files from Sources. |
| `get_local_mcp_status`, `get_hosted_tunnel_status` | Diagnostics only, inside the collapsed Technical details. |

Preferences that never leave the device (theme, compact layout, reduced motion, map name) are kept by a small shell-owned controller in local storage (`mind_place.ui2.preferences`), next to the existing language key. The shell applies them on unlock and restores the previous page attributes on Lock.

**Nothing technical by default.** The following never appear in a default view:
- epoch numbers, index generations, revision or chunk counts;
- vault IDs, backup generations;
- error codes, native error text;
- the backup path.

Diagnostics are inside the collapsed **Technical details** at the bottom of the Maintenance card.

Card layout follows the guide: Preferences (Appearance, Language, Map name, Compact layout, Reduce motion); Privacy & lock (Lock, Encryption, Backup, Restore); Storage & maintenance (Search, Rebuild search, Recovery, then Technical details).

## What the guide does show (built as drawn)

- **Appearance:** Light / Dark / System.
- **Language:** English / Bahasa Indonesia (the guide's own names); it follows the top bar.
- **Name of the map page:** Constellation, Atlas, Mindscape, Synapse or Hive.
- **Compact layout:** a switch.
- **Lock Mind Place now:** a Lock button.
- **Encryption:** an On / Off tag with one sentence.
- **Backup:** "Back up", disabled with "Available after encryption is turned on" unless the vault is encrypted.
- **Search:** status tag + sentence.
- **Rebuild search:** "Your saved chats are not touched."
- **Recovery:** "Reset your secret with your offline recovery code."
- **Copy:** EN and ID strings are verbatim from the guide (`set.*`).

## Design gap ledger (capability NOT shown in the guide, or deliberately different)

| # | Capability | Person's job (one sentence) | Class | Destination | Pattern used | Needs owner review |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | **Card titles** | "Find the setting I want." | Configure | Settings | The guide draws three untitled cards. The catalog's Settings card has a title, so the existing keys are used: **Preferences**, **Privacy & lock** and **Storage & maintenance**. Matrix rows 2 and 35 call the last one Maintenance. | y |
| 2 | **Reduce motion** | "Stop animations that bother me." | Configure | Settings > Preferences | Settings row with a switch (existing key `settings.reducedMotion`). Sets `data-reduced-motion`, which the tokens already honour. | y |
| 3 | **Map name changes the whole app** | "Call the map page by the name I like." | Configure | Settings > Preferences; shell | The guide's select (the only control the guide draws for it), styled with the existing field class. The shell's sidebar label, breadcrumb and page heading for `/constellation` follow the choice; the route stays `/constellation`. The names are the guide's own list (`UI2_MAP_NAMES`) and are not translated, as in the guide. | **YES** |
| 4 | **Appearance is remembered** | "Keep my theme after I lock and unlock." | Configure | Shell | A shell-owned preferences controller. The previous page attributes are restored on Lock, so the classic lock gate is unaffected. | y |
| 5 | **Show technical details switch is not shown** | — | — | — | No UI2 surface reads a global technical mode yet. A switch that changes nothing would be a fake control. Technical details stay available, collapsed, where they exist. | **YES** |
| 6 | **Setup guide row is not shown** | — | — | — | The Home checklist is `MP-UI2-11` and not built yet. The row returns with it. | **YES** |
| 7 | **Back up dialog** (MP-9E) | "Save an encrypted copy of my archive somewhere safe." | Add | Settings > Backup | Dialog with steps 1 Choose · 2 Review · 3 Backing up. <ul><li>**Choose:** one field, "Folder to save the backup in". There is no native picker for backups yet (deviation 3). Mind Place creates a **new** folder inside it, named "Mind Place backup {date}".</li><li>**Review:** says what is copied, that files from Sources are not included, and to keep the recovery code. Nothing is written before Review.</li><li>**Backing up:** shown in the dialog without blocking the app.</li></ul> On success the dialog closes and a status line says "Backup saved as {name}." The path is never echoed. The backup's generation tag is set automatically from the clock, so it is never asked for. | **YES** |
| 8 | **Restore is shown disabled ("coming later")** | "Get my archive back from a backup." | Configure | Settings > Backup | Settings row "Restore from a backup", disabled `(coming later)`. No restore command is registered in the app (the core library has one; matrix row 91 says no fabricated restore UI). Nothing pretends to work. | **YES** |
| 9 | **Recovery row behaviour** | "Reset my secret with my recovery code." | Configure | Settings > Storage & maintenance (where the guide draws it) | "Start recovery" asks first (inline two-step: "Mind Place will lock. On the lock screen, choose Use recovery code."), then locks Mind Place. The lock screen's existing "Use recovery code" ceremony is reused, not redesigned (matrix row 33). Encrypted vaults only; otherwise disabled with "Available after encryption is turned on". | y |
| 10 | **No change-PIN control** | — | — | — | There is no backend command to change the PIN or password. Not shown. | **YES** |
| 11 | **Search status words** | "Know whether search works." | Status | Settings > Maintenance | A tag plus one sentence. <ul><li>**Ready** (ok): "Search covers {n} saved chats."</li><li>**Unknown**: "Could not check search right now."</li></ul> The guide's "Search is up to date / Last checked a few minutes ago" is not claimed, because the backend reports no freshness or check time. Unknown is never shown as healthy. | **YES** |
| 12 | **Rebuild confirmation** | "Rebuild search when results look wrong." | Danger, Progress | Settings > Maintenance | Inline two-step (`createUi2InlineConfirm`, matrix row 35 "single-use confirmation kept"). Its trigger is the default button, as the guide draws Rebuild and Start recovery; only the confirmation itself uses the danger style. While it runs, the row shows `Rebuilding…`; afterwards the status line says it finished. No percentage: the backend answers at the end. | y |
| 13 | **Diagnostics** | "Give support details when something is wrong." | Advanced | Settings > Maintenance (bottom) | Collapsed **Technical details** inside the Maintenance card: <ul><li>vault mode;</li><li>search generation;</li><li>indexed sources, revisions and chunks;</li><li>local AI access listener running or stopped;</li><li>remote access helper running, and whether the connection is verified.</li></ul> Values only; no tokens, paths or IDs. | y |
| 14 | Loading, failure | "Know what is happening." | Progress, Warning | Settings | Preferences show at once (they are local). Rows that need the backend show `Checking…` until answered; a failure turns the row into Unknown or disabled, never a guess. | y |
| 15 | Errors | "Know what went wrong in plain words." | Warning | Back up dialog, Maintenance | One-sentence banner with fixed text by code: <ul><li>full folder path needed;</li><li>needs encryption;</li><li>could not save (try another folder);</li><li>could not rebuild.</li></ul> Native text and codes are never shown. | y |

## Not carried over from the classic screens (and why)

- **Retrieval query tracer:** matrix row 30 places it in Global Search's Details aside (`MP-UI2-11`), technical mode only.
- **Security epoch, configured flag, generation inputs:** machine detail.
- **Data-sharing principles list and portability boundaries:** long explanatory prose. The relevant one-line facts live on the rows they apply to (Backup, Rebuild, Sources).
- **Settings tabs:** the guide shows one page of cards.

## Deviations from the guide (each needs owner approval)

1. The map name drives the shell labels (row 3).
2. Technical-mode switch and Setup guide row not shown (rows 5–6).
3. Back up asks for a folder path, with no native picker yet. The generation is automatic (row 7).
4. Restore shown disabled (row 8).
5. No change-PIN control (row 10).
6. Search status says Ready / Unknown, not "up to date" (row 11).

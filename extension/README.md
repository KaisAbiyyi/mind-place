# Mind Place capture extension

This Chromium Manifest V3 extension saves one explicitly selected ChatGPT, Claude or Gemini conversation to the local Mind Place archive. Opening the popup does not read the page. **Save this conversation** starts the capture; **Load older messages by scrolling** is on by default and can be unchecked for a quick DOM capture.

## Optional automatic saving, per provider (1.4.0, MP-ADR-019)

Automatic saving starts **OFF** for every provider. The popup has one switch each for ChatGPT, Claude and Gemini. Turning one on requests only that provider's optional origin (`https://chatgpt.com/*`, `https://claude.ai/*` or `https://gemini.google.com/*`) inside the click and registers only that provider's observer (`auto-observer.js`, `auto-observer-claude.js`, `auto-observer-gemini.js`). Turning it off, or revoking that origin in the browser, unregisters only that observer, stops only that provider's tabs and removes only that origin. Upgrading from 1.3.x migrates a previous ON switch to ChatGPT only (and only if ChatGPT access is still granted); Claude and Gemini are never enabled or requested by an upgrade.

Each observer attaches existing and newly opened regular tabs of its provider, observes loaded conversation changes and new conversation URLs, then captures only rendered messages. It **never scrolls**, changes scroll styling/position, or loads older messages. Quiet changes wait 1.2 seconds; ongoing streaming is checkpointed at most once per five-second window. Unchanged content deduplicates and idle pages hold no native process open.

Observation stays in the isolated top frame, scoped to the visible conversation surface. Navigation waits for retained old message identities to disappear; fallback positional keys are not treated as stable. Explicit mismatching DOM conversation ownership is rejected. Automatic saving pauses during manual history loading. Disabling or revoking access removes dynamic script registration, stops current observers and prevents unsubmitted saves. Already submitted native writes cannot be recalled. There is no timed native retry/reconnect loop.

Automatic captures use `automatic-dom`/partial provenance and store that loaded window as a new immutable revision. A smaller latest window does not delete previous larger/manual revisions; choose them in the reader's saved-capture selector. Windows are not merged into an invented transcript. Previously evidenced original dates remain in archive-list sorting when an automatic window lacks newer original metadata. A selected revision has its own dates. The popup exposes the last durable outcome or error.

The extension accepts only saved conversation routes: `https://chatgpt.com/c/<UUID>`, `https://chatgpt.com/g/<project>/c/<UUID>`, `https://claude.ai/chat/<UUID>`, `https://claude.ai/project/<UUID>/chat/<UUID>`, and `https://gemini.google.com/app/<id>` (optionally `/u/<n>/`). It refuses private windows and proven temporary/private chats. Scrolling waits up to five seconds for the conversation's real scroll area to mount and receive layout, loads the newest/bottom window, then makes one upward sweep in overlapping viewport steps. It accumulates virtualized message windows, waits for visible history loaders and changing content, and restores the original scroll offset when possible. Production pacing uses 40 ms checks, 80 ms quiet intervals and a 750 ms oldest-boundary interval. A moved initial bottom uses that longer interval so ChatGPT's initial scroll restoration can settle; an existing bottom keeps the short wait. Loading indicators, changing content and lagging rendered windows extend waits within the three-minute budget. Since 1.4.2 those waits have their own limits: about three seconds for one scroll step (one second for steps right after a limited one), and twenty seconds at the top without a new message. A loading mark that was already shown when the job started, has no rendered size, or is fully transparent does not count. When a limit ends a wait, the capture carries a warning that older messages may be missing. It always records partial completeness: reaching a stable scroll boundary does not prove all history, branches, or remote attachments are present. Remote media remain references; no remote media or provider API is fetched. Small safe inline raster image data may be copied into the capture.

Native message timestamps are preserved separately from capture time. Current ChatGPT places a turn's original user time in a separator outside the message units; this is retained as user `authored_at`, without inventing an assistant send time. Optional provider creation/update values require an exact conversation identity on the active DOM ancestor. The reader sorts by original activity metadata; unavailable dates remain explicit. Old snapshots without these dates stay immutable and can be supplemented by a new manual capture.

The popup and the conversation page show progress with **Stop & save** and **Cancel**. Stop saves the history collected so far. Cancel sends nothing to the archive. Closing the popup does not cancel manual scrolling; an event-driven worker owns the explicit job with a temporary native connection. Manual jobs do not retry automatically. Loading ends at stable boundaries, Stop, Cancel, navigation/privacy changes, size failure, or the three-minute budget; a time-limited result keeps an explicit warning. Once the native save is submitted, its durable receipt determines the result.

## Load for development

1. Open `chrome://extensions`, `edge://extensions` or `brave://extensions` and enable Developer mode.
2. Choose **Load unpacked** and select this `extension/` directory.
3. Open Mind Place → Settings → Archive & Capture and select **Register Chrome**, **Register Edge**, or **Register Brave** to match the browser. Each registration uses an independent per-user native messaging host entry while preserving the same exact extension identity and local archive.
4. Open a regular ChatGPT conversation, click the Mind Place extension button, and choose **Save this conversation**.

After updating the unpacked extension, choose **Reload** in the browser's extension manager. The extension ID and native host name are unchanged. Chromium 105+ is required for the native port's worker lifetime behavior.

The manifest public key is held in `public-key.txt` and fixes the extension ID to `dninfeidggaaioioficnigfpfjkdicjh`. The native host must register that matching identity and return the Rust contract's durable `SaveReceipt`. A missing host is reported in the popup with the Mind Place setup location.

## Capture boundary

Required permissions are `activeTab`, `scripting`, `nativeMessaging`, and `storage`. Only the three optional provider origins above are declared, each requested on its own; no unconditional content script or mandatory host access is shipped. Navigation/change observation is enabled only by the automatic toggle and granted origin access. Neither mode calls provider APIs, uses browser debugging, or reloads tabs. Exact URL/privacy identity is validated before native submission to `com.mindplace.capture`. Only a valid durable save receipt counts as success. A timed-out or lost acknowledgement may have committed; check the archive before retrying.

Limits remain 4 MiB per message, 10,000 collected messages, 31 MiB capture JSON, 120 attachment references, and 16 MiB inline image data across the collection. Attachment-reference omissions are explicit warnings; message text is retained. Missing stable message/turn identity produces a warning about repeated turns and ordering. Historical raw revisions remain immutable; this extension does not erase or replace older snapshots.

## Provider adapters

Manual and opt-in automatic saving dispatch through `providers/index.mjs`.
ChatGPT, Claude and Gemini are registered providers; `capture.mjs` re-exports ChatGPT's
serialized capture helpers for compatibility. Since 1.4.0 (MP-R1-WP09.5) Claude and Gemini
have the same bounded manual history job, attachment rules and opt-in loaded-only automatic
saving as ChatGPT. Each capture function is self-contained because `executeScript` serializes
only the function body. Without provider message IDs, Claude and Gemini identities are content
fingerprints (Gemini prefers its rendered turn container ID), never DOM positions, so older
history prepended during scrolling cannot shift existing identities.

Text format (MP-ADR-019 D6, pending owner decision): Claude and Gemini store the owner's words
verbatim as `plain`; assistant answers are escaped `markdown`. Prose characters such as `<`,
`*`, `_`, `[` are escaped so literal HTML or Markdown in an answer stays literal in the reader;
code blocks are fenced verbatim with their language (Mermaid, HTML and SVG keep their source);
rendered diagrams without source, iframes/embeds and Claude artifacts / Gemini Canvas entries
become `[Diagram]`, `[Embedded content]` and `[Artifact: name]` placeholders, with honest
attachment metadata for artifacts. The native archive independently validates identity and
saves immutable partial revisions. See
[`phase-7a-capture-adapters.md`](../docs/implementation-plan/phase-7a-capture-adapters.md)
for the versioned interface, normalized evidence contract and qualification limits.

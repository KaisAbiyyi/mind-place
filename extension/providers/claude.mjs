// MP-7B + MP-R1-WP09.5 (MP-ADR-019): self-contained Claude DOM reader.
// No provider API, no remote media fetch. Manual history scrolling runs only as an
// explicit bounded Save job; automatic saving is loaded-only and never scrolls.
import { controlCapture, finishCapture } from './chatgpt.mjs';

export function parseClaudeConversationUrl(value) {
  try {
    const url = new URL(value);
    if (url.origin !== 'https://claude.ai' || url.username || url.password || url.search || url.hash) return null;
    const uuid = '[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}';
    const a = url.pathname.match(new RegExp('^/chat/(' + uuid + ')$', 'i'));
    const b = url.pathname.match(new RegExp('^/project/(' + uuid + ')/chat/(' + uuid + ')$', 'i'));
    const id = a?.[1] ?? b?.[2];
    return id ? { conversationId: id.toLowerCase(), sourceUrl: url.href } : null;
  } catch { return null; }
}

// Serialized by chrome.scripting.executeScript; keep ALL helpers inside this function.
export function captureClaudeConversation(options = {}) {
  const fail = error => ({ ok: false, error });
  if (options.automatic && options.loadHistory) return fail('Automatic saving is loaded-only and cannot scroll.');
  if (options.automatic && globalThis.__mindPlaceManualScroll) return fail('Automatic saving is paused during manual history loading.');
  if (!options.loadHistory && globalThis.__mindPlaceManualScroll) return fail('A manual capture is already loading in this tab.');
  if (globalThis.self !== globalThis.top) return fail('Only top-frame capture is allowed.');
  const MAX_MESSAGES = 10_000;
  const MAX_MESSAGE_TEXT_BYTES = 4 * 1024 * 1024;
  const MAX_ATTACHMENTS_PER_MESSAGE = 16;
  const MAX_TOTAL_ATTACHMENTS = 120;
  const MAX_INLINE_IMAGE_BYTES = 8 * 1024 * 1024;
  const MAX_INLINE_MEDIA_BYTES = 16 * 1024 * 1024;
  const MAX_CAPTURE_JSON_BYTES = 31 * 1024 * 1024;
  const MAX_SOURCE_URL_BYTES = 1024;
  const startingUrl = globalThis.location?.href;
  if (!startingUrl || !globalThis.document) return fail('No readable page.');
  let conversationId;
  try {
    const url = new URL(startingUrl);
    const uuid = '[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}';
    const direct = url.pathname.match(new RegExp('^/chat/(' + uuid + ')$', 'i'));
    const project = url.pathname.match(new RegExp('^/project/(' + uuid + ')/chat/(' + uuid + ')$', 'i'));
    conversationId = (direct?.[1] ?? project?.[2])?.toLowerCase();
    if (url.origin !== 'https://claude.ai' || url.username || url.password || url.search || url.hash || !conversationId)
      return fail('Open a saved Claude conversation at claude.ai.');
  } catch { return fail('Invalid Claude conversation URL.'); }
  const visible = element => {
    for (let el = element; el?.nodeType === 1; el = el.parentElement) {
      const style = globalThis.getComputedStyle?.(el);
      if (el.hidden || el.hasAttribute('inert') || el.getAttribute('aria-hidden') === 'true'
        || style?.display === 'none' || style?.visibility === 'hidden' || style?.visibility === 'collapse') return false;
    }
    return true;
  };
  const privateMode = () => [...document.querySelectorAll('[aria-pressed="true"],[aria-checked="true"],[data-state="active"],[role="status"],[role="alert"]')]
    .some(el => {
      if (!visible(el)) return false;
      const hint = [el.getAttribute('aria-label'), el.getAttribute('title'), el.getAttribute('data-testid'), (el.textContent ?? '').trim().slice(0, 100)].join(' ');
      return /\b(?:temporary chat|private chat|incognito)\b/i.test(hint)
        && !/\b(?:off|disabled|not active|turn on|enable)\b/i.test(hint);
    });
  if (privateMode()) return fail('Private or temporary Claude conversation is excluded.');

  const warnings = [options.automatic
    ? 'This automatic capture contains only loaded Claude messages currently rendered in the page; no scrolling was performed and older turns, branches and media may be missing.'
    : 'Only currently rendered Claude messages were captured. Unseen history, branches and media may be missing.'];
  const addWarning = message => { if (!warnings.includes(message)) warnings.push(message); };
  const encoder = new TextEncoder();
  const byteLength = value => encoder.encode(value).length;
  const fingerprint = value => {
    let hash = 2166136261;
    for (let index = 0; index < value.length; index += 1) hash = Math.imul(hash ^ value.charCodeAt(index), 16777619);
    return (hash >>> 0).toString(16).padStart(8, '0');
  };
  const originalTime = value => {
    if (typeof value !== 'string' || value.length > 80
      || !/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d{1,9})?(?:Z|[+-]\d{2}:\d{2})$/i.test(value)) return undefined;
    const time = Date.parse(value);
    return Number.isFinite(time) ? new Date(time).toISOString() : undefined;
  };
  const safeToken = (el, attr) => {
    const value = el.getAttribute(attr);
    return value && /^[a-zA-Z0-9_-]{1,80}$/.test(value) ? value : null;
  };

  // ---- Text rendering (MP-ADR-019 D6 proposal) --------------------------------
  // The owner's words are stored verbatim as plain text. Assistant answers become
  // escaped Markdown: prose characters are escaped so literal HTML/Markdown in an
  // answer stays literal; code is fenced verbatim (Mermaid/HTML/SVG keep their source);
  // diagrams, embeds and artifacts that are not readable become explicit placeholders.
  const relativeClock = /^(?:just now|(?:a|an|\d+)\s+(?:seconds?|minutes?|hours?|days?|weeks?|months?|years?)\s+ago)$/i;
  const skipped = (node, root) => {
    const tag = node.tagName.toLowerCase();
    if (['span', 'small'].includes(tag) && node !== root && relativeClock.test(node.textContent?.trim() ?? '')) return true;
    if (['script', 'style', 'noscript', 'button', 'input', 'textarea', 'select', 'time', 'template'].includes(tag)) return true;
    if (node.hasAttribute('inert') || node.matches('.sr-only,[data-mind-place-capture]')) return true;
    if (node.matches('[data-testid*="timestamp" i],[data-testid*="relative-time" i],[data-testid*="message-time" i],[data-state="tooltip"],[role="tooltip"]')) return true;
    if (node.matches('[data-testid*="thinking" i],[data-testid*="reasoning" i],[data-testid="TurnStatus" i],[contenteditable="true"]')) return true;
    const style = globalThis.getComputedStyle?.(node);
    return node.hidden || style?.display === 'none' || style?.visibility === 'hidden';
  };
  const plainText = root => {
    const walk = node => {
      if (node.nodeType === 3) return node.nodeValue ?? '';
      if (node.nodeType !== 1) return '';
      if (node.tagName.toLowerCase() === 'svg' || node.getAttribute('aria-hidden') === 'true' || skipped(node, root)) return '';
      if (node.matches(chipSelector)) return chipPlaceholder(node) + (chipPlaceholder(node) ? '\n' : '');
      const tag = node.tagName.toLowerCase();
      if (tag === 'br') return '\n';
      const children = [...node.childNodes].map(walk).join('');
      return ['p', 'div', 'pre', 'li', 'blockquote', 'h1', 'h2', 'h3', 'h4', 'h5', 'h6', 'tr'].includes(tag) ? children + '\n' : children;
    };
    return walk(root).replace(/\u00a0/g, ' ').replace(/[ \t]+\n/g, '\n').replace(/\n{3,}/g, '\n\n').trim();
  };
  const safeLink = href => {
    try {
      const url = new URL(href, startingUrl);
      if (url.protocol !== 'https:' && url.protocol !== 'http:') return null;
      return url.href.replace(/\(/g, '%28').replace(/\)/g, '%29').replace(/\s/g, '%20');
    } catch { return null; }
  };
  const escapeInline = value => value
    .replace(/[\\`*_[\]<>~|]/g, '\\$&')
    .replace(/&(?=#?[a-z0-9]+;)/gi, '\\&');
  // Collapsed prose cannot contain newlines, so only the start of a text run can
  // look like a block marker. Escaping it is visually harmless anywhere in a line.
  const escapeText = value => escapeInline(value.replace(/\s+/g, ' '))
    .replace(/^(\s*)(#{1,6}(?=\s|$)|[+-](?=\s)|=+\s*$|-+\s*$|(\d{1,9})([.)])(?=\s))/,
      (whole, indent, marker, digits, dot) => digits ? `${indent}${digits}\\${dot}` : `${indent}\\${marker}`);
  const fenceFor = source => '`'.repeat(Math.max(3, ...[...source.matchAll(/`+/g)].map(match => match[0].length + 1)));
  const codeLanguage = element => {
    const code = element.matches('code') ? element : element.querySelector('code');
    for (const candidate of [code, element]) {
      if (!candidate) continue;
      const fromClass = [...candidate.classList].map(name => name.match(/^(?:language|lang)-([\w+#.-]{1,40})$/i)?.[1]).find(Boolean);
      if (fromClass) return fromClass.toLowerCase();
      const fromData = candidate.getAttribute('data-language') ?? candidate.getAttribute('data-lang');
      if (fromData && /^[\w+#.-]{1,40}$/.test(fromData)) return fromData.toLowerCase();
    }
    return '';
  };
  const markdownText = root => {
    // Finished blocks are opaque tokens so later whitespace normalization never edits
    // code. Lists and quotes restore their inner tokens before indenting/prefixing.
    const blocks = [];
    const lists = new Set();
    const block = text => { blocks.push(text); return `\n\n\u0000B${blocks.length - 1}\u0000\n\n`; };
    const restore = text => {
      let value = text;
      for (let depth = 0; depth < 64 && /\u0000B\d+\u0000/.test(value); depth += 1) {
        value = value.replace(/\u0000B(\d+)\u0000/g, (_, index) => blocks[Number(index)]);
      }
      return value;
    };
    const tidy = text => text.replace(/\u00a0/g, ' ').replace(/[ \t]+\n/g, '\n').replace(/\n{3,}/g, '\n\n').trim();
    const listItems = (list, ordered, ctx) => {
      let number = Number.parseInt(list.getAttribute('start') ?? '1', 10);
      if (!Number.isFinite(number) || number < 0 || number > 999_999_999) number = 1;
      const items = [];
      for (const item of list.children) {
        if (item.tagName.toLowerCase() !== 'li' || skipped(item, root)) continue;
        const marker = ordered ? `${number}. ` : '- ';
        number += 1;
        const body = restore(tidy([...item.childNodes].map(child => walk(child, ctx)).join(''))
          .replace(/\n{2,}(\u0000B(\d+)\u0000)/g, (whole, token, index) => (lists.has(Number(index)) ? `\n${token}` : whole)));
        const lines = body.split('\n');
        items.push(marker + lines.map((line, index) => index === 0 || !line ? line : ' '.repeat(marker.length) + line).join('\n'));
      }
      if (!items.length) return '';
      const token = block(items.join('\n'));
      lists.add(blocks.length - 1);
      return token;
    };
    const table = (element, ctx) => {
      const rows = [...element.querySelectorAll('tr')].filter(row => row.closest('table') === element && !skipped(row, root));
      const cells = rows.map(row => [...row.children].filter(cell => /^(td|th)$/i.test(cell.tagName))
        .map(cell => [...cell.childNodes].map(child => walk(child, { ...ctx, table: true })).join('')
          .replace(/\s*\n\s*/g, ' ').trim()));
      const width = Math.max(0, ...cells.map(row => row.length));
      if (!width) return '';
      const line = row => `| ${Array.from({ length: width }, (_, index) => row[index] ?? '').join(' | ')} |`;
      return `\n\n${[line(cells[0]), line(Array(width).fill('---')), ...cells.slice(1).map(line)].join('\n')}\n\n`;
    };
    const walk = (node, ctx) => {
      if (node.nodeType === 3) return escapeText(node.nodeValue ?? '');
      if (node.nodeType !== 1) return '';
      const element = node;
      const tag = element.tagName.toLowerCase();
      if (element.matches(chipSelector)) return chipPlaceholder(element) ? block(chipPlaceholder(element)) : '';
      const annotation = element.matches('.katex, .katex-display') ? element.querySelector('annotation[encoding="application/x-tex"]') : null;
      if (annotation) {
        const latex = (annotation.textContent ?? '').trim();
        if (latex) return element.matches('.katex-display') ? block(`$$\n${latex}\n$$`) : `$${latex}$`;
      }
      if (tag === 'button' && !element.hidden && !element.hasAttribute('inert') && !element.closest(excluded)) {
        const pictures = [...element.querySelectorAll('img')].filter(image => visible(image) && !decorative(image))
          .map(image => walk(image, ctx)).join('');
        return pictures && !ctx.table ? `\n${pictures}\n` : pictures;
      }
      if (skipped(element, root)) return '';
      if (element.matches('.mermaid,[class*="mermaid" i],[data-mermaid],[id^="mermaid" i]') && !element.querySelector('pre,code')) {
        return block('[Diagram]');
      }
      if (tag === 'svg' || tag === 'canvas') return '';
      if (element.getAttribute('aria-hidden') === 'true') return '';
      if (tag === 'iframe' || tag === 'object' || tag === 'embed') return block('[Embedded content]');
      if (tag === 'video') return '[Video]';
      if (tag === 'audio') return '[Audio]';
      if (tag === 'img') {
        if (decorative(element)) return '';
        const alt = (element.getAttribute('alt') ?? '').replace(/[[\]\n]/g, ' ').trim().slice(0, 200);
        return alt ? `[Image: ${escapeInline(alt)}]` : '[Image]';
      }
      if (tag === 'br') return ctx.table ? ' ' : '\\\n';
      if (tag === 'hr') return block('---');
      if (tag === 'pre' && ctx.table) {
        const source = (element.textContent ?? '').replace(/\s+/g, ' ').trim();
        // A pipe would split the GFM cell; keep the text, escaped, instead of a code span.
        if (source.includes('|')) return escapeInline(source);
        const ticks = '`'.repeat(Math.max(0, ...[...source.matchAll(/`+/g)].map(match => match[0].length)) + 1);
        return source ? `${ticks} ${source} ${ticks}` : '';
      }
      if (tag === 'pre') {
        const source = (element.querySelector('code')?.textContent ?? element.textContent ?? '').replace(/\s+$/, '');
        const fence = fenceFor(source);
        return block(`${fence}${codeLanguage(element)}\n${source}\n${fence}`);
      }
      if (tag === 'code') {
        const source = (element.textContent ?? '').replace(/\s+/g, ' ');
        if (!source.trim()) return '';
        if (ctx.table && source.includes('|')) return escapeInline(source);
        const ticks = '`'.repeat(Math.max(0, ...[...source.matchAll(/`+/g)].map(match => match[0].length)) + 1);
        const pad = /^`|`$/.test(source) ? ' ' : '';
        return `${ticks}${pad}${source}${pad}${ticks}`;
      }
      if (tag === 'ul' || tag === 'ol') return listItems(element, tag === 'ol', ctx);
      if (tag === 'table') return table(element, ctx);
      // A code block's header (language label, copy chrome) sits beside its <pre>.
      // Keep only the code when the rest of the wrapper is a short label.
      const pres = element.querySelectorAll('pre');
      if (pres.length === 1 && !['blockquote', 'li', 'td', 'th', 'p'].includes(tag)) {
        const outside = (element.textContent ?? '').replace(pres[0].textContent ?? '', '').trim();
        const prose = [...element.querySelectorAll('p,h1,h2,h3,h4,h5,h6,li,table,blockquote,a,img')].some(item => !pres[0].contains(item));
        if (!outside || outside.toLowerCase() === codeLanguage(pres[0])
          || (!prose && /^[\w+#.-]{1,30}$/.test(outside))) {
          return walk(pres[0], ctx);
        }
      }
      const children = [...element.childNodes].map(child => walk(child, ctx)).join('');
      if (/^h[1-6]$/.test(tag)) return children.trim() ? `\n\n${'#'.repeat(Number(tag[1]))} ${children.trim()}\n\n` : '';
      if (tag === 'p') return children.trim() ? `\n\n${children.trim()}\n\n` : '';
      if (tag === 'blockquote') {
        const inner = restore(tidy(children));
        return inner ? block(inner.split('\n').map(line => line ? `> ${line}` : '>').join('\n')) : '';
      }
      if (tag === 'a') {
        const href = safeLink(element.getAttribute('href') ?? '');
        const label = children.replace(/\s+/g, ' ').trim();
        return href ? `[${label || escapeInline(href)}](${href})` : children;
      }
      if (tag === 'strong' || tag === 'b') return children.trim() ? `**${children.trim()}**` : '';
      if (tag === 'em' || tag === 'i') return children.trim() ? `*${children.trim()}*` : '';
      if (tag === 'del' || tag === 's' || tag === 'strike') return children.trim() ? `~~${children.trim()}~~` : '';
      if (['div', 'section', 'article', 'details', 'summary', 'figure', 'figcaption', 'header', 'footer', 'dl', 'dt', 'dd'].includes(tag)) {
        return ctx.table ? ` ${children} ` : `\n${children}\n`;
      }
      return children;
    };
    return restore(tidy(walk(root, {}).replace(/\n[ \t]+(?=\S)/g, '\n')));
  };

  // ---- Attachments (MP-ADR-019 D4): references and safe inline raster only ----
  const inferMimeType = (value, kind) => {
    const match = String(value ?? '').toLowerCase().split(/[?#]/)[0].match(/\.([a-z0-9]{1,8})$/)?.[1];
    const byExtension = {
      png: 'image/png', jpg: 'image/jpeg', jpeg: 'image/jpeg', gif: 'image/gif', webp: 'image/webp', avif: 'image/avif',
      svg: 'image/svg+xml', mp4: 'video/mp4', webm: 'video/webm', mp3: 'audio/mpeg', wav: 'audio/wav', m4a: 'audio/mp4',
      pdf: 'application/pdf', csv: 'text/csv', txt: 'text/plain', md: 'text/markdown', html: 'text/html', json: 'application/json',
      py: 'text/x-python', js: 'text/javascript', ts: 'text/plain', zip: 'application/zip',
      docx: 'application/vnd.openxmlformats-officedocument.wordprocessingml.document',
      xlsx: 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet',
      pptx: 'application/vnd.openxmlformats-officedocument.presentationml.presentation',
    };
    return byExtension[match] ?? (kind === 'video' || kind === 'audio' ? `${kind}/unknown` : kind === 'image' ? 'image/unknown' : 'application/octet-stream');
  };
  const cleanName = value => String(value ?? '').replace(/\s+/g, ' ').trim().slice(0, 255);
  const makeAttachment = (element, index, inlineBytes, nameOverride) => {
    const tag = element.tagName.toLowerCase();
    const kind = tag === 'img' ? 'image' : tag === 'a' ? 'file' : tag;
    const rawSource = tag === 'img' ? element.getAttribute('src')
      : tag === 'a' ? element.getAttribute('href')
        : element.getAttribute('src') ?? element.querySelector('source')?.getAttribute('src') ?? element.getAttribute('poster');
    const name = cleanName(nameOverride || element.getAttribute('download') || element.getAttribute('alt') || element.getAttribute('aria-label')
      || element.getAttribute('title') || (tag === 'a' ? element.textContent : '')) || `${kind}-${index + 1}`;
    const attachment = { id: `attachment-${index + 1}`, name, mime_type: inferMimeType(nameOverride || rawSource || name, kind) };
    if (!rawSource) {
      attachment.unavailable_reason = 'The rendered media element has no readable source reference.';
      return { attachment, inlineBytes };
    }
    if (rawSource.startsWith('data:')) {
      const declared = rawSource.match(/^data:([a-z0-9!#$&^_.+-]+\/[a-z0-9!#$&^_.+-]+)(?:;|,)/i)?.[1];
      if (declared) attachment.mime_type = declared.toLowerCase().slice(0, 128);
      if (rawSource.length > Math.ceil(MAX_INLINE_IMAGE_BYTES * 4 / 3) + 128) {
        attachment.unavailable_reason = 'The inline image exceeds the capture size limit.';
        return { attachment, inlineBytes };
      }
      const data = rawSource.match(/^data:(image\/(?:png|jpeg|gif|webp));base64,([\s\S]*)$/i);
      if (!data) {
        attachment.unavailable_reason = 'This inline media type is not supported for safe local capture.';
        return { attachment, inlineBytes };
      }
      const encoded = data[2];
      const validBase64 = encoded.length > 0 && encoded.length % 4 === 0 && /^[a-z0-9+/]*={0,2}$/i.test(encoded) /* linear: a grouped pattern overflows V8's stack above ~3 MiB */;
      const estimate = Math.max(0, Math.floor(encoded.length * 3 / 4) - (encoded.endsWith('==') ? 2 : encoded.endsWith('=') ? 1 : 0));
      if (!validBase64) attachment.unavailable_reason = 'The inline image data is malformed.';
      else if (estimate > MAX_INLINE_IMAGE_BYTES || inlineBytes + estimate > MAX_INLINE_MEDIA_BYTES) attachment.unavailable_reason = 'The inline image exceeds the capture size limit.';
      else {
        attachment.mime_type = data[1].toLowerCase();
        attachment.data_url = rawSource;
        inlineBytes += estimate;
      }
      return { attachment, inlineBytes };
    }
    if (rawSource.length > 4096) {
      attachment.unavailable_reason = 'The media source reference exceeds the capture size limit.';
      return { attachment, inlineBytes };
    }
    try {
      const url = new URL(rawSource, startingUrl);
      if (url.protocol === 'https:' || url.protocol === 'http:') {
        if (byteLength(url.href) > MAX_SOURCE_URL_BYTES) attachment.unavailable_reason = 'The media source reference exceeds the capture size limit.';
        else {
          attachment.source_url = url.href;
          if (tag === 'img') attachment.source_domain = url.hostname.slice(0, 253);
        }
      } else attachment.unavailable_reason = 'Media is available only through a transient browser reference.';
    } catch { attachment.unavailable_reason = 'The media source is not a valid web URL.'; }
    return { attachment, inlineBytes };
  };
  // Only genuine UI chrome is dropped. A button around a picture is usually a
  // lightbox, so a button alone never discards a content image (WP09.6).
  const chromeSelector = 'header,nav,aside,[aria-hidden="true"],[role="presentation"],[class*="avatar" i],.action-button,.feedback-buttons,.mat-icon-button,message-actions,'
    + '[data-testid^="action" i],[data-testid*="-action" i],[data-test-id^="action" i],[data-test-id*="-action" i]';
  const tinyImage = image => {
    if (['width', 'height'].some(attribute => { const size = Number(image.getAttribute(attribute)); return size > 0 && size <= 24; })) return true;
    const box = image.getBoundingClientRect?.();
    return Boolean(box && box.width > 0 && box.height > 0 && box.width <= 24 && box.height <= 24);
  };
  const decorative = image => Boolean(image.closest(chromeSelector)) || tinyImage(image)
    || (Boolean(image.closest('button,[role="button"]'))
      && /^\s*(?:avatar|icon|logo|profile(?: (?:picture|photo|image))?)\s*$/i.test(image.getAttribute('alt') ?? ''));
  // A caption belongs to an image only when its nearest captioned block holds that one image.
  const captionFor = (image, owner) => {
    for (let block = image.parentElement; block && block !== owner; block = block.parentElement) {
      if (block.querySelectorAll('img').length > 1) return '';
      const caption = [...block.querySelectorAll('figcaption,[class*="caption" i],[data-testid*="caption" i]')]
        .find(item => visible(item) && !item.querySelector('img'));
      if (caption) return (caption.textContent ?? '').replace(/\s+/g, ' ').trim().slice(0, 500);
    }
    return '';
  };
  const decorativeInChip = (image, chip) => image.getAttribute('role') === 'presentation' || image.getAttribute('aria-hidden') === 'true'
    || ['width', 'height'].some(attribute => { const size = Number(image.getAttribute(attribute)); return size > 0 && size <= 24; })
    || (() => { const ancestor = image.parentElement?.closest('[aria-hidden="true"],[role="presentation"]'); return Boolean(ancestor) && ancestor !== chip && chip.contains(ancestor); })();
  const chipSelector = '[data-testid*="file-thumbnail" i],[data-testid*="attachment" i]:not(a),[data-testid*="artifact" i],[data-testid*="file-card" i]';
  // File and artifact chips are read in place (some are buttons). Their content is
  // never fetched; a readable link or thumbnail inside is used as the reference.
  const chipInfo = chip => {
    const artifact = /artifact/i.test(chip.getAttribute('data-testid') ?? '');
    const label = cleanName(chip.getAttribute('aria-label') || chip.getAttribute('title')
      || chip.querySelector('[data-testid*="title" i],[class*="title" i],[class*="name" i]')?.textContent
      || chip.textContent).replace(/^(?:open|view|preview)\s+/i, '').slice(0, 120) || (artifact ? 'Claude artifact' : 'Uploaded file');
    const link = [...chip.querySelectorAll('a[href]')].find(anchor => /^https?:\/\//i.test(anchor.getAttribute('href') ?? ''));
    // A small file-type icon inside a card is not the attachment (IR P2-3). The chip
    // itself may be a button, so only icon traits inside the chip are tested here.
    const image = [...chip.querySelectorAll('img[src]')].find(img => !decorativeInChip(img, chip));
    return { artifact, label, media: link ?? image ?? null };
  };
  const chipPlaceholder = chip => {
    const info = chipInfo(chip);
    return info.artifact ? `[Artifact: ${info.label.replace(/[[\]]/g, '')}]` : '';
  };
  // TurnStatus is Claude's thinking and tool-activity row inside an answer.
  const excluded = '[data-testid*="thinking" i],[data-testid*="reasoning" i],[data-testid="TurnStatus" i],[contenteditable="true"],[data-mind-place-capture]';

  // ---- Message discovery and identity ----------------------------------------
  const selector = '[data-testid="user-message"],[data-testid="assistant-message"],[data-message-author-role="user"],[data-message-author-role="assistant"]';
  const messageCandidates = () => {
    // The app frame has its own <main>, ahead of the chat's and without a transcript.
    const mains = [...document.querySelectorAll('main')].filter(visible);
    const surface = mains.find(main => [...main.querySelectorAll(selector)].some(visible)) ?? mains[0] ?? document;
    const candidates = [];
    for (const element of surface.querySelectorAll(selector)) {
      if (!visible(element) || element.closest('[contenteditable="true"],[data-mind-place-capture]') || element.parentElement?.closest(selector)) continue;
      const role = element.matches('[data-testid="user-message"],[data-message-author-role="user"]') ? 'user' : 'assistant';
      candidates.push({ element, role });
    }
    return candidates;
  };
  let renderedCandidates = [];
  const readSnapshot = () => {
    if (globalThis.location.href !== startingUrl) return fail('The Claude conversation changed while it was being read; nothing was saved.');
    if (privateMode()) return fail('Private or temporary Claude conversation is excluded.');
    const candidates = messageCandidates();
    if (options.automatic && candidates.some(({ element }) => {
      const owner = element.closest('[data-conversation-id],[data-chat-id]');
      const ownerId = owner?.getAttribute('data-conversation-id') ?? owner?.getAttribute('data-chat-id');
      return ownerId && ownerId.toLowerCase() !== conversationId;
    })) return fail('Loaded messages belong to a different conversation; automatic saving is waiting for navigation to finish.');
    renderedCandidates = candidates;
    if (candidates.length > MAX_MESSAGES) return fail('Claude capture exceeds 10,000 messages.');
    const messages = [];
    const ids = new Set();
    let totalAttachments = 0;
    let inlineBytes = 0;
    let fallback = false;
    let hasBranch = false;
    for (const { element, role } of candidates) {
      const chips = [...element.querySelectorAll(chipSelector)]
        .filter(chip => !chip.parentElement?.closest(chipSelector) && !chip.closest(excluded) && visible(chip))
        .map(chipInfo);
      const mediaElements = [...new Set(element.querySelectorAll('img,video,audio,a[download],a[data-testid*="attachment" i],a[data-testid*="file" i]'))]
        .filter(media => !media.closest(chipSelector) && !media.closest(excluded) && visible(media)
          && (media.tagName.toLowerCase() !== 'img' || !decorative(media)));
      const sources = [...chips.map(chip => ({ chip })), ...mediaElements.map(media => ({ media }))];
      if (sources.length > MAX_ATTACHMENTS_PER_MESSAGE) addWarning('Some media references were omitted because a message exceeded the attachment count limit.');
      const attachments = [];
      for (const source of sources.slice(0, MAX_ATTACHMENTS_PER_MESSAGE)) {
        if (totalAttachments >= MAX_TOTAL_ATTACHMENTS) {
          addWarning(`Media references after the first ${MAX_TOTAL_ATTACHMENTS} were omitted by the capture size limit.`);
          break;
        }
        if (source.chip && !source.chip.media) {
          attachments.push({
            id: `attachment-${attachments.length + 1}`, name: source.chip.label,
            mime_type: source.chip.artifact ? 'application/octet-stream' : inferMimeType(source.chip.label, 'file'),
            unavailable_reason: source.chip.artifact
              ? 'Claude artifact content is not exposed as a safe readable file URL in the conversation page.'
              : 'Claude attachment content is not exposed as a safe readable file URL in the conversation page.',
          });
        } else {
          const result = makeAttachment(source.chip?.media ?? source.media, attachments.length, inlineBytes, source.chip?.label);
          inlineBytes = result.inlineBytes;
          const image = source.chip?.media ?? source.media;
          if (image.tagName.toLowerCase() === 'img') {
            const alt = cleanName(image.getAttribute('alt')).slice(0, 500);
            const caption = captionFor(image, element);
            if (alt) result.attachment.alt = alt;
            if (caption) result.attachment.caption = caption;
          }
          attachments.push(result.attachment);
        }
        totalAttachments += 1;
      }
      const text = role === 'user' ? plainText(element) : markdownText(element);
      if (byteLength(text) > MAX_MESSAGE_TEXT_BYTES) return fail('Claude message exceeds 4 MiB.');
      if (!text && !attachments.length) continue;
      const sourceId = safeToken(element, 'data-message-id');
      const branchId = safeToken(element, 'data-branch-id');
      const regen = safeToken(element, 'data-regeneration-index');
      if (branchId || regen) hasBranch = true;
      // Provider IDs are preferred. Without them the identity is a content fingerprint,
      // never a DOM position: prepending older history cannot shift existing identities.
      let id;
      if (sourceId) {
        id = 'claude:' + role + ':' + sourceId + (branchId ? ':branch-' + branchId : '') + (regen ? ':regen-' + regen : '');
        if (ids.has(id)) return fail('Ambiguous Claude message IDs.');
      } else {
        fallback = true;
        const base = 'claude:' + role + ':fp-' + fingerprint(text + '\u0000' + attachments.map(item => item.name).join('\u0000'));
        id = base;
        for (let suffix = 2; ids.has(id); suffix += 1) id = `${base}-${suffix}`;
      }
      if (id.length > 256) return fail('Ambiguous Claude message IDs.');
      ids.add(id);
      const message = { id, role, text, format: role === 'user' ? 'plain' : 'markdown', attachments };
      const model = safeToken(element, 'data-model');
      if (model && role === 'assistant') message.model = model;
      const stamped = element.querySelector('time[datetime],[data-timestamp],[data-created-at]') ?? element;
      const authoredAt = originalTime(stamped.getAttribute('datetime') ?? stamped.getAttribute('data-timestamp') ?? stamped.getAttribute('data-created-at'));
      if (authoredAt) message.authored_at = authoredAt;
      messages.push(message);
    }
    if (globalThis.location.href !== startingUrl || privateMode()) return fail('Claude identity or privacy mode changed during capture.');
    if (!messages.length) return fail('No recognizable Claude messages were found in this page (Claude page structure may have changed); nothing was saved.');
    if (fallback) addWarning('Some Claude turns lack provider message IDs; their identities are content fingerprints, so repeated identical turns or their order cannot be verified.');
    if (hasBranch) addWarning('Observed branch/regeneration tokens are encoded in message IDs; unseen versions are not inferred.');
    if (messages.some(message => message.attachments.some(attachment => attachment.source_url))) addWarning('Remote media are stored as references only; Mind Place does not download them during capture.');
    if (messages.some(message => message.attachments.some(attachment => attachment.unavailable_reason))) addWarning('Some media could not be copied and are recorded with an unavailable reason.');
    const title = (document.title ?? '').replace(/\s*[-|–]\s*Claude\s*$/i, '').trim().slice(0, 1024) || 'Claude conversation ' + conversationId;
    const capture = { schema_version: 1, provider: 'claude', conversation_id: conversationId, source_url: startingUrl,
      title, captured_at: new Date().toISOString(), capture_method: options.automatic ? 'automatic-dom' : 'manual-dom',
      completeness: 'partial', warnings, messages };
    if (byteLength(JSON.stringify(capture)) > MAX_CAPTURE_JSON_BYTES) return fail('Claude capture exceeds 31 MiB.');
    return { ok: true, capture };
  };

  if (!options.loadHistory) return readSnapshot();

  // ---- Bounded manual history job (MP-ADR-019 D3) ------------------------------
  // Everything needed by this async job stays in the serialized isolated-world function.
  return (async () => {
    const stateKey = '__mindPlaceManualScroll';
    if (globalThis[stateKey]) return fail('Another manual capture is already loading in this tab.');
    const operationId = String(options.operationId ?? 'manual');
    const state = { operationId, stop: false, cancelled: false };
    globalThis[stateKey] = state;
    const started = performance.now();
    const duration = Math.max(40, Math.min(240_000, Number(options.maxDurationMs) || 180_000));
    const pollMs = Math.max(10, Math.min(1000, Number(options.pollIntervalMs) || 40));
    const settleMs = Math.max(40, Math.min(10_000, Number(options.settleMs) || 80));
    const boundarySettleMs = options.settleMs ? settleMs : 750;
    // At the top a provider may still be fetching older messages without any
    // loading mark, so the first arrival there waits longer before it ends.
    const topPatienceMs = options.settleMs ? settleMs * 3 : 2000;
    // Hard limits. A loading mark that never goes away, or a page that never stops
    // changing, may slow the job down but must not hold it until the time budget ends.
    const topLimitMs = topPatienceMs * 10;
    const stepLimitMs = 3000;
    const repeatedStepLimitMs = 1000;
    const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
    const timeUp = () => performance.now() - started >= duration;
    let panel, progress, scroller, latestCapture;
    let originalTop = 0, bottomMoved = false, originalBehavior = '', originalPriority = '', totalBytes = 0;
    const messages = new Map();
    const order = [];
    let phase = 'bottom';
    let reason = 'The newest window and oldest scroll boundary stayed stable; unloaded history, branches, and original remote media are still not proven complete.';
    const labels = options.labels ?? {};
    const publishProgress = text => {
      if (progress?.textContent === text) return;
      if (progress) progress.textContent = text;
      try {
        globalThis.chrome?.runtime?.sendMessage({ type: 'capture-progress', operationId, messageCount: messages.size, text })?.catch?.(() => {});
      } catch { /* Closing a popup does not cancel the page job. */ }
    };
    const checkPage = () => {
      if (location.href !== startingUrl) throw new Error('The Claude conversation changed during loading; nothing was saved.');
      if (privateMode()) throw new Error('Private or temporary Claude conversation is excluded; nothing was saved.');
      if (state.cancelled) throw new Error('Capture cancelled. Nothing was saved.');
    };
    const collect = () => {
      checkPage();
      const result = readSnapshot();
      if (!result.ok) {
        if (/No recognizable Claude messages/.test(result.error)) return '';
        throw new Error(result.error);
      }
      latestCapture = result.capture;
      const incoming = result.capture.messages;
      if (phase === 'bottom') {
        publishProgress(labels.newest ?? 'Loading newest messages… Stop & save keeps the rendered window.');
        return incoming.map(message => `${message.id}:${message.text.length}`).join('|');
      }
      let previous;
      for (let index = 0; index < incoming.length; index += 1) {
        const message = incoming[index];
        const prior = messages.get(message.id);
        if (!prior) {
          const next = incoming.slice(index + 1).find(item => messages.has(item.id));
          const insertion = previous ? order.indexOf(previous) + 1 : next ? order.indexOf(next.id) : phase === 'up' ? 0 : order.length;
          order.splice(insertion, 0, message.id);
        }
        const retained = prior && prior.text.length > message.text.length ? prior : message;
        totalBytes += byteLength(JSON.stringify(retained)) - (prior ? byteLength(JSON.stringify(prior)) : 0);
        messages.set(message.id, retained);
        previous = message.id;
      }
      if (messages.size > MAX_MESSAGES) throw new Error('More than 10,000 collected messages exceed the manual capture limit; nothing was saved.');
      if (totalBytes > MAX_CAPTURE_JSON_BYTES - 16_384) throw new Error('The collected history exceeds the 31 MiB capture limit; nothing was saved.');
      publishProgress(phase === 'up' && labels.older ? labels.older.replace('{count}', messages.size)
        : `Loading ${phase === 'up' ? 'older' : 'newest'} messages… ${messages.size} collected. Stop & save keeps the collected history.`);
      return incoming.map(message => `${message.id}:${message.text.length}`).join('|');
    };
    const position = () => `${Math.round(scroller.scrollTop)}:${scroller.scrollHeight}:${scroller.clientHeight}`;
    // jsdom and other layout-free documents report no boxes at all; size proves nothing there.
    const hasLayout = () => document.documentElement.getClientRects().length > 0;
    const loadingMarks = () => [...document.querySelectorAll('main[aria-busy="true"],main [aria-busy="true"],main [role="progressbar"]')].filter(element => {
      for (let ancestor = element; ancestor; ancestor = ancestor.parentElement) {
        const style = getComputedStyle(ancestor);
        if (ancestor.hidden || ancestor.getAttribute('aria-hidden') === 'true' || style.display === 'none' || style.visibility === 'hidden'
          || (style.opacity !== '' && Number(style.opacity) === 0)) return false;
      }
      if (!hasLayout()) return true;
      const box = element.getBoundingClientRect();
      return box.width > 0 && box.height > 0;
    });
    // Marks already shown when the job starts say nothing about history this job asks for.
    // One that goes away proves it is live, so it counts again if it comes back.
    const staleMarks = new Set(loadingMarks());
    const historyLoading = () => {
      const marks = loadingMarks();
      for (const mark of staleMarks) if (!marks.includes(mark)) staleMarks.delete(mark);
      return marks.some(mark => !staleMarks.has(mark));
    };
    const warnLimit = () => {
      // Replaces the default reason, which says that both ends of the history stayed stable.
      reason = 'The page was still loading or changing when a waiting limit was reached; some older messages, or messages still loading, may be missing.';
      addWarning(reason);
    };
    const moveTo = top => {
      if (typeof scroller.scrollTo === 'function') scroller.scrollTo({ top, behavior: 'instant' });
      else scroller.scrollTop = top;
    };
    const resolveScroller = () => {
      const first = messageCandidates()[0]?.element;
      if (!first) return null;
      for (let ancestor = first.parentElement; ancestor; ancestor = ancestor.parentElement) {
        if (/(auto|scroll|overlay)/.test(getComputedStyle(ancestor).overflowY) && ancestor.clientHeight > 0) return ancestor;
      }
      const page = document.scrollingElement ?? document.documentElement;
      return page.clientHeight > 0 ? page : null;
    };
    const windowPending = () => {
      const first = renderedCandidates[0]?.element.getBoundingClientRect();
      const last = renderedCandidates.at(-1)?.element.getBoundingClientRect();
      if (!first?.height || !last?.height) return false;
      const documentScroll = scroller === document.scrollingElement || scroller === document.documentElement || scroller === document.body;
      const top = documentScroll ? 0 : scroller.getBoundingClientRect().top;
      const height = scroller.clientHeight || globalThis.innerHeight;
      return phase === 'up' ? first.top > top + Math.max(120, height * 0.25) : bottomMoved && last.bottom < top + height * 0.75;
    };
    // Spinners and skeletons are weak signs: they may belong to something else on the
    // page, so they extend the wait at the top only, and never past a fixed limit.
    const looksLoading = () => [...scroller.querySelectorAll('.animate-spin,.animate-pulse,[class*="spinner" i],[class*="skeleton" i],[data-testid*="loading" i]')]
      .some(element => !element.closest('[data-mind-place-capture]') && element.getClientRects().length > 0 && getComputedStyle(element).visibility !== 'hidden');
    // Ends early as soon as older messages arrive; otherwise it waits out the patience.
    // Returns true when the hard limit ended the wait. That limit keeps running across
    // visits to the top until a new message is collected, so a height that keeps
    // changing there cannot restart it.
    let topFrom = 0, topCount = -1;
    const settleAtTop = async reached => {
      const from = performance.now();
      if (topCount !== messages.size) { topCount = messages.size; topFrom = from; }
      while (!state.stop && !timeUp()) {
        checkPage();
        const now = performance.now();
        const loading = historyLoading() || looksLoading();
        if (now - from >= topPatienceMs && !loading) break;
        if (now - topFrom >= topLimitMs) { warnLimit(); return true; }
        await sleep(Math.min(pollMs, Math.max(1, duration - (performance.now() - started))));
        collect();
        if (scroller.scrollTop > 1 || `${scroller.scrollHeight}:${messages.size}` !== reached) {
          await settle(boundarySettleMs);
          return false;
        }
      }
      checkPage();
      return false;
    };
    // Waits for one scroll step to go quiet, and returns true when its limit ended the wait
    // instead. Steps right after a limited one wait less: on a page that never settles, a
    // long chat would otherwise spend the whole time budget here.
    let limitedSteps = 0;
    const settle = async quietMs => {
      // Quiet time runs between the moments the page was read, not when reading ended: a
      // slow read must not finish the wait while a page update is still queued behind it.
      let readAt = performance.now();
      let stableSince = readAt;
      let signature = `${position()}|${collect()}`;
      const settleFrom = performance.now();
      const renderDeadline = settleFrom + 1500;
      const limit = Math.max(quietMs * 2, limitedSteps ? repeatedStepLimitMs : stepLimitMs);
      let limited = false;
      while (!state.stop && !timeUp()) {
        const unsettled = historyLoading() || readAt - stableSince < quietMs;
        limited = unsettled && performance.now() - settleFrom >= limit;
        if ((!unsettled || limited) && !(windowPending() && performance.now() < renderDeadline)) break;
        await sleep(Math.min(pollMs, Math.max(1, duration - (performance.now() - started))));
        readAt = performance.now();
        const nextSignature = `${position()}|${collect()}`;
        if (nextSignature !== signature) { signature = nextSignature; stableSince = readAt; }
      }
      checkPage();
      if (windowPending()) addWarning('A rendered message window lagged behind scrolling; some virtualized history may be missing.');
      limitedSteps = limited ? limitedSteps + 1 : 0;
      return limited;
    };
    try {
      panel = document.createElement('aside');
      panel.setAttribute('data-mind-place-capture', operationId);
      panel.setAttribute('aria-label', 'Mind Place manual capture');
      const dark = Boolean(globalThis.matchMedia?.('(prefers-color-scheme: dark)').matches);
      const tone = dark ? { surface: '#111113', fg: '#f4f4f5', line: '#27272a', strong: '#3f3f46', accent: '#f4f4f5', onAccent: '#09090b' }
        : { surface: '#ffffff', fg: '#18181b', line: '#e4e4e7', strong: '#d4d4d8', accent: '#18181b', onAccent: '#fafafa' };
      panel.style.cssText = `box-sizing:border-box;position:fixed;z-index:2147483647;right:16px;bottom:16px;max-width:min(360px,calc(100vw - 32px));padding:16px;border:1px solid ${tone.line};border-radius:10px;background:${tone.surface};color:${tone.fg};font:14px/1.45 Inter,system-ui,sans-serif;box-shadow:0 12px 40px rgba(9,9,11,0.14);`;
      const heading = document.createElement('strong');
      heading.textContent = labels.title ?? 'Mind Place · manual capture';
      progress = document.createElement('p');
      progress.setAttribute('role', 'status');
      progress.setAttribute('aria-live', 'polite');
      const stop = document.createElement('button');
      stop.setAttribute('data-mind-place-stop', '');
      stop.textContent = labels.stop ?? 'Stop & save';
      stop.addEventListener('click', () => { state.stop = true; stop.disabled = true; });
      const cancel = document.createElement('button');
      cancel.setAttribute('data-mind-place-cancel', '');
      cancel.textContent = labels.cancel ?? 'Cancel';
      cancel.addEventListener('click', () => { state.cancelled = true; cancel.disabled = true; });
      for (const button of [stop, cancel]) button.style.cssText = `margin:4px 8px 0 0;padding:8px 12px;border:1px solid ${tone.strong};border-radius:7px;background:${tone.surface};color:${tone.fg};font:inherit;cursor:pointer;`;
      stop.style.background = tone.accent;
      stop.style.borderColor = tone.accent;
      stop.style.color = tone.onAccent;
      panel.append(heading, progress, stop, cancel);
      document.body.append(panel);

      const readyDeadline = Math.min(started + duration, performance.now() + 5000);
      while (!scroller && !state.stop && performance.now() < readyDeadline) {
        checkPage();
        scroller = resolveScroller();
        if (!scroller) {
          publishProgress(labels.waiting ?? 'Waiting for the conversation and its scroll area to finish loading…');
          await sleep(pollMs);
        }
      }
      checkPage();
      if (!scroller) {
        if (state.stop) {
          const rendered = readSnapshot();
          if (!rendered.ok) throw new Error(rendered.error);
          addWarning('Loading was stopped before the scroll area was ready; only currently rendered messages are included.');
          publishProgress(labels.saving?.replace('{count}', rendered.capture.messages.length) ?? `Collected ${rendered.capture.messages.length} rendered messages. Saving locally…`);
          stop.disabled = true;
          cancel.disabled = true;
          return rendered;
        }
        if (!messageCandidates().length) {
          throw new Error('No recognizable Claude messages were found in this page (Claude page structure may have changed); nothing was saved.');
        }
        throw new Error('The conversation scroll area is still loading; nothing was saved. Wait for the conversation to appear, then try again.');
      }
      originalTop = scroller.scrollTop;
      originalBehavior = scroller.style.getPropertyValue('scroll-behavior');
      originalPriority = scroller.style.getPropertyPriority('scroll-behavior');
      scroller.style.setProperty('scroll-behavior', 'auto', 'important');
      collect();
      for (let step = 0; step < 2000 && !state.stop && !timeUp(); step += 1) {
        const bottom = Math.max(0, scroller.scrollHeight - scroller.clientHeight);
        const moved = Math.abs(scroller.scrollTop - bottom) > 1;
        bottomMoved = moved;
        moveTo(bottom);
        if (await settle(moved && !options.settleMs ? Math.max(boundarySettleMs, settleMs) : settleMs)) warnLimit();
        if (scroller.scrollTop >= scroller.scrollHeight - scroller.clientHeight - 1) break;
        // The bottom keeps moving away without ever settling; the warning above covers it.
        if (limitedSteps >= 3) break;
      }
      phase = 'up';
      collect();
      // Older history prepends at the top and can push scrollTop down after it
      // hydrates; keep sweeping until the top stays stable across the boundary wait.
      for (let step = 0; step < 2000 && !state.stop && !timeUp(); step += 1) {
        checkPage();
        const target = Math.max(0, scroller.scrollTop - Math.max(1, scroller.clientHeight * 0.9));
        moveTo(target);
        const limited = await settle(target <= 1 ? boundarySettleMs : settleMs);
        // At the top, the longer wait below decides whether anything may be missing.
        if (limited && scroller.scrollTop > 1) warnLimit();
        if (scroller.scrollTop <= 1 && !state.stop && !timeUp()) {
          const reached = `${scroller.scrollHeight}:${messages.size}`;
          if (await settleAtTop(reached)) break;
          if (scroller.scrollTop <= 1 && `${scroller.scrollHeight}:${messages.size}` === reached) break;
        }
        if (step === 1999) reason = 'The scroll step limit was reached; additional history may be missing.';
      }
      checkPage();
      collect();
      if (!latestCapture || messages.size === 0) throw new Error('No readable conversation messages appeared; nothing was saved.');
      if (state.stop) reason = 'Loading was stopped by the user; only the history collected before Stop & save is included.';
      else if (timeUp()) reason = 'The loading time budget was reached; this snapshot includes only the history collected within that time.';
      warnings[0] = 'Manual scrolling collected Claude messages across rendered page windows; unloaded turns, other branches, and remote media may still be missing.';
      addWarning(reason);
      latestCapture.messages = order.map(id => messages.get(id));
      latestCapture.warnings = warnings;
      latestCapture.captured_at = new Date().toISOString();
      let mediaBytes = 0;
      let referenceCount = 0;
      for (const message of latestCapture.messages) {
        const remaining = Math.max(0, MAX_TOTAL_ATTACHMENTS - referenceCount);
        if (message.attachments.length > remaining) {
          message.attachments = message.attachments.slice(0, remaining);
          addWarning(`Media references after the first ${MAX_TOTAL_ATTACHMENTS} collected attachments were omitted by the capture limit.`);
        }
        referenceCount += message.attachments.length;
        for (const attachment of message.attachments) {
          if (!attachment.data_url) continue;
          const encoded = attachment.data_url.split(',')[1];
          const size = Math.floor(encoded.length * 3 / 4) - (encoded.endsWith('==') ? 2 : encoded.endsWith('=') ? 1 : 0);
          if (mediaBytes + size <= MAX_INLINE_MEDIA_BYTES) mediaBytes += size;
          else { delete attachment.data_url; attachment.unavailable_reason = 'The collected inline media exceeds the 16 MiB capture limit.'; addWarning('Some inline media exceeded the total collected media limit and remain unavailable references.'); }
        }
      }
      if (byteLength(JSON.stringify(latestCapture)) > MAX_CAPTURE_JSON_BYTES) throw new Error('The collected history exceeds the 31 MiB capture limit; nothing was saved.');
      publishProgress(labels.saving?.replace('{count}', messages.size) ?? `Collected ${messages.size} messages. Saving locally…`);
      stop.disabled = true;
      cancel.disabled = true;
      return { ok: true, capture: latestCapture };
    } catch (error) {
      panel?.remove();
      return fail(error?.message ?? 'Loading failed; nothing was saved.');
    } finally {
      if (scroller && location.href === startingUrl) {
        moveTo(originalTop);
        if (originalBehavior) scroller.style.setProperty('scroll-behavior', originalBehavior, originalPriority);
        else scroller.style.removeProperty('scroll-behavior');
      }
      if (globalThis[stateKey] === state) delete globalThis[stateKey];
    }
  })();
}

/** @type {import('./contract.mjs').CaptureAdapter} */
export const claudeAdapter = Object.freeze({
  contractVersion: 1, id: 'claude', pageOrigins: Object.freeze(['https://claude.ai']),
  parseConversationUrl: parseClaudeConversationUrl,
  capabilities: Object.freeze({ manualDom: true, manualHistory: true, automaticLoadedDom: true }),
  capture: captureClaudeConversation, control: controlCapture, finish: finishCapture,
  automatic: Object.freeze({
    scriptId: 'mind-place-loaded-auto-save-claude',
    origins: Object.freeze(['https://claude.ai/*']),
    observerFile: 'auto-observer-claude.js',
  }),
});

// MP-7C + MP-R1-WP09.5 (MP-ADR-019): self-contained Gemini DOM reader.
// No provider API, no remote media fetch. Manual history scrolling runs only as an
// explicit bounded Save job; automatic saving is loaded-only and never scrolls.
import { controlCapture, finishCapture } from './chatgpt.mjs';

export function parseGeminiConversationUrl(value) {
  try {
    const url = new URL(value);
    if (url.origin !== 'https://gemini.google.com' || url.username || url.password) return null;
    const match = url.pathname.match(/^\/(?:u\/[0-9]{1,3}\/)?app\/([A-Za-z0-9_-]{8,128})$/);
    if (!match) return null;
    if ([...url.searchParams].some(([key, value]) =>
      /temporary|incognito|private/i.test(key) && !/^(false|0|no)$/i.test(value))) return null;
    return { conversationId: match[1], sourceUrl: url.href };
  } catch { return null; }
}

// Must remain self-contained: Chrome serializes this function into the tab's isolated world.
export function captureGeminiConversation(options = {}) {
  const fail = error => ({ ok: false, error });
  if (options.automatic && options.loadHistory) return fail('Automatic saving is loaded-only and cannot scroll.');
  if (options.automatic && globalThis.__mindPlaceManualScroll) return fail('Automatic saving is paused during manual history loading.');
  if (!options.loadHistory && globalThis.__mindPlaceManualScroll) return fail('A manual capture is already in progress.');
  if (globalThis.self !== globalThis.top) return fail('Only top-frame capture is allowed.');
  if (!globalThis.document || !globalThis.location) return fail('No readable Gemini conversation is active.');
  const MAX_MESSAGES = 10_000;
  const MAX_MESSAGE_TEXT_BYTES = 4 * 1024 * 1024;
  const MAX_ATTACHMENTS_PER_MESSAGE = 16;
  const MAX_TOTAL_ATTACHMENTS = 120;
  const MAX_INLINE_IMAGE_BYTES = 8 * 1024 * 1024;
  const MAX_INLINE_MEDIA_BYTES = 16 * 1024 * 1024;
  const MAX_CAPTURE_JSON_BYTES = 31 * 1024 * 1024;
  const MAX_SOURCE_URL_BYTES = 1024;
  const startingUrl = location.href;
  let conversationId;
  try {
    const url = new URL(startingUrl);
    if (url.origin !== 'https://gemini.google.com' || url.username || url.password) return fail('Open a saved Gemini conversation.');
    const match = url.pathname.match(/^\/(?:u\/[0-9]{1,3}\/)?app\/([A-Za-z0-9_-]{8,128})$/);
    if (!match) return fail('Open a saved Gemini conversation, not a new chat or shared link.');
    if ([...url.searchParams].some(([key, value]) =>
      /temporary|incognito|private/i.test(key) && !/^(false|0|no)$/i.test(value))) {
      return fail('Temporary or private conversations are excluded.');
    }
    conversationId = match[1];
  } catch { return fail('Invalid Gemini conversation URL.'); }
  const visible = node => {
    for (let item = node; item?.nodeType === 1; item = item.parentElement) {
      if (item.hidden || item.hasAttribute('inert') || item.getAttribute('aria-hidden') === 'true') return false;
      const style = globalThis.getComputedStyle?.(item);
      if (style?.display === 'none' || style?.visibility === 'hidden' || style?.visibility === 'collapse') return false;
    }
    return true;
  };
  // Only a positively active, visible private-session marker blocks capture.
  const privateMode = () => [...document.querySelectorAll(
    '[aria-pressed="true"],[aria-checked="true"],[aria-current="true"],[data-state="active"],[role="status"],[role="alert"]',
  )].some(element => {
    if (!visible(element)) return false;
    const hint = [element.getAttribute('aria-label'), element.getAttribute('title'),
      element.getAttribute('data-testid'), (element.textContent ?? '').trim().slice(0, 120)].join(' ');
    return /\b(?:temporary\s+(?:chat|conversation)|private\s+(?:chat|conversation)|incognito)\b/i.test(hint)
      && !/\b(?:off|disabled|not active|turn on|enable)\b/i.test(hint);
  });
  if (privateMode()) return fail('Private or temporary Gemini conversations are excluded.');

  const warnings = [options.automatic
    ? 'This automatic capture contains only loaded Gemini turns currently rendered in the page; no scrolling was performed and older turns, response variants and media may be missing.'
    : 'Only currently rendered Gemini turns were captured; history, other response variants and unloaded content may be missing.',
  'Gemini tool results and hidden reasoning are not downloaded or inferred from the page.'];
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
    // Screen-reader-only speaker labels ("You said", "Gemini said") are not authored text.
    if (node.hasAttribute('inert') || node.matches('.sr-only,.cdk-visually-hidden,.visually-hidden,[class*="visually-hidden" i],.screen-reader-only,[data-mind-place-capture]')) return true;
    // The whole turn is read, so its toolbars, avatar, icons and footer are excluded here.
    if (node.matches('message-actions,model-thoughts,bard-avatar,tts-control,mat-icon,.avatar-gutter,.response-container-footer,.action-button,.feedback-buttons,.mat-icon-button,hallucination-disclaimer,[class*="disclaimer" i],[data-test-id*="disclaimer" i],[data-test-id^="action" i],[data-test-id*="-action" i]')) return true;
    if (node.matches('[data-testid*="timestamp" i],[data-testid*="relative-time" i],[data-testid*="message-time" i],[data-state="tooltip"],[role="tooltip"]')) return true;
    if (['nav', 'aside'].includes(tag) || node.matches('.thoughts,.model-thoughts,[data-test-id*="thought" i],[aria-label*="thinking" i],[contenteditable="true"]')) return true;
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
      return ['p', 'div', 'pre', 'li', 'blockquote', 'h1', 'h2', 'h3', 'h4', 'h5', 'h6', 'tr', 'figure', 'figcaption'].includes(tag) || tag.includes('-') ? children + '\n' : children;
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
      // Custom elements (response blocks, image cards) are block containers.
      if (['div', 'section', 'article', 'details', 'summary', 'figure', 'figcaption', 'header', 'footer', 'dl', 'dt', 'dd'].includes(tag) || tag.includes('-')) {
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
      const caption = [...block.querySelectorAll('figcaption,[class*="caption" i],[data-test-id*="caption" i]')]
        .find(item => visible(item) && !item.querySelector('img'));
      if (caption) return (caption.textContent ?? '').replace(/\s+/g, ' ').trim().slice(0, 500);
    }
    return '';
  };
  const decorativeInChip = (image, chip) => image.getAttribute('role') === 'presentation' || image.getAttribute('aria-hidden') === 'true'
    || ['width', 'height'].some(attribute => { const size = Number(image.getAttribute(attribute)); return size > 0 && size <= 24; })
    || (() => { const ancestor = image.parentElement?.closest('[aria-hidden="true"],[role="presentation"]'); return Boolean(ancestor) && ancestor !== chip && chip.contains(ancestor); })();
  const chipSelector = '[data-test-id*="uploaded-file" i]:not(a):not(img),[data-test-id*="file-chip" i]:not(a):not(img),[data-test-id*="attachment" i]:not(a):not(img),.file-preview,.attachment-container,immersive-entry-chip,[data-test-id*="immersive" i]:not(a)';
  // Uploaded-file chips and Canvas entries are read in place. Their content is never
  // fetched; a readable link or preview image inside is used as the reference.
  const chipInfo = chip => {
    const marker = `${chip.tagName} ${chip.getAttribute('data-test-id') ?? ''}`;
    const artifact = /immersive|canvas|artifact/i.test(marker);
    const label = cleanName(chip.getAttribute('aria-label') || chip.getAttribute('title')
      || chip.querySelector('[data-test-id*="name" i],[data-test-id*="title" i],[class*="title" i],[class*="name" i]')?.textContent
      || chip.textContent).replace(/^(?:open|view|preview)\s+/i, '').slice(0, 120) || (artifact ? 'Gemini Canvas' : 'Uploaded file');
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
  const excluded = 'nav,aside,.thoughts,.model-thoughts,model-thoughts,message-actions,bard-avatar,.avatar-gutter,.response-container-footer,[data-test-id*="thought" i],[aria-label*="thinking" i],[contenteditable="true"],[data-mind-place-capture]';

  // ---- Message discovery and identity ----------------------------------------
  const surface = () => [...document.querySelectorAll('main,[role="main"],infinite-scroller,.conversation-container')]
    .find(element => visible(element) && element.querySelector('user-query,model-response'));
  const messageCandidates = () => {
    const root = surface();
    if (!root) return [];
    const candidates = [];
    for (const element of root.querySelectorAll('user-query,model-response')) {
      if (!visible(element) || element.closest('nav,aside,[data-mind-place-capture]')) continue;
      if (element.parentElement?.closest('user-query,model-response')) continue;
      candidates.push({ element, role: element.tagName.toLowerCase() === 'user-query' ? 'user' : 'assistant' });
    }
    return candidates;
  };
  let renderedCandidates = [];
  const readSnapshot = () => {
    if (location.href !== startingUrl) return fail('The Gemini conversation navigated during capture.');
    if (privateMode()) return fail('Private or temporary Gemini conversations are excluded.');
    const root = surface();
    if (!root) return fail('No Gemini conversation turns were found in the visible conversation surface.');
    const identityOwner = root.closest('[data-conversation-id]')?.getAttribute('data-conversation-id')
      ?? root.getAttribute('data-conversation-id');
    if (identityOwner && identityOwner !== conversationId) {
      return fail(options.automatic
        ? 'Loaded messages belong to a different conversation; automatic saving is waiting for navigation to finish.'
        : 'The rendered conversation identity does not match the URL.');
    }
    const candidates = messageCandidates();
    renderedCandidates = candidates;
    if (candidates.length > MAX_MESSAGES) return fail('The visible Gemini conversation exceeds the 10,000-message limit.');
    const messages = [];
    const ids = new Set();
    let totalAttachments = 0;
    let inlineBytes = 0;
    let fallback = false;
    let turnDerived = false;
    for (const { element, role } of candidates) {
      const chips = [...element.querySelectorAll(chipSelector)]
        .filter(chip => !chip.parentElement?.closest(chipSelector) && !chip.closest(excluded) && visible(chip))
        .map(chipInfo);
      const mediaElements = [...new Set(element.querySelectorAll('img,video,audio,a[download],a[data-test-id*="attachment" i],a[data-test-id*="file" i]'))]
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
              ? 'Gemini Canvas content is not exposed as a safe readable file URL in the conversation page.'
              : 'Gemini attachment content is not exposed as a safe readable file URL in the conversation page.',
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
      // The whole turn is walked: a reply can have several answer blocks and image cards.
      const text = role === 'user' ? plainText(element) : markdownText(element);
      if (byteLength(text) > MAX_MESSAGE_TEXT_BYTES) return fail('A Gemini turn exceeds the 4 MiB message limit.');
      if (!text && !attachments.length) continue;
      const rawId = element.getAttribute('data-message-id') ?? element.getAttribute('data-response-id') ?? element.getAttribute('data-id');
      const stable = rawId && /^[A-Za-z0-9_-]{1,128}$/.test(rawId) ? rawId : null;
      const turnId = element.closest('.conversation-container[id]')?.getAttribute('id');
      const turn = !stable && turnId && /^[A-Za-z0-9_-]{1,128}$/.test(turnId) ? turnId : null;
      // Provider and turn IDs are preferred. Otherwise a content fingerprint is used,
      // never a DOM position: prepending older history cannot shift existing identities.
      let id;
      if (stable || turn) {
        id = stable ? 'gemini-' + role + '-' + stable : 'gemini-' + role + '-turn-' + turn;
        if (turn) turnDerived = true;
        if (ids.has(id)) return fail('Duplicate Gemini message identifiers; nothing was saved.');
      } else {
        fallback = true;
        const base = 'gemini-' + role + '-fp-' + fingerprint(text + '\u0000' + attachments.map(item => item.name).join('\u0000'));
        id = base;
        for (let suffix = 2; ids.has(id); suffix += 1) id = `${base}-${suffix}`;
      }
      ids.add(id);
      const message = { id, role, text, format: role === 'user' ? 'plain' : 'markdown', attachments };
      const stamped = element.querySelector('time[datetime],[data-timestamp],[data-created-at]') ?? element;
      const authoredAt = originalTime(stamped.getAttribute('datetime') ?? stamped.getAttribute('data-timestamp') ?? stamped.getAttribute('data-created-at'));
      if (authoredAt) message.authored_at = authoredAt;
      const model = role === 'assistant' ? element.getAttribute('data-model') : null;
      if (model && byteLength(model) <= 256) message.model = model;
      messages.push(message);
    }
    if (!messages.length) return fail('No readable Gemini turns were found (Gemini page structure may have changed); nothing was saved.');
    if (turnDerived) addWarning('Some Gemini identities are derived from rendered turn containers; provider message IDs are not verified.');
    if (fallback) addWarning('Some Gemini turns had no stable DOM ID; their identities are content fingerprints, so repeated identical turns or their order cannot be verified.');
    if (messages.some(message => message.attachments.some(attachment => attachment.source_url))) addWarning('Remote media are stored as references only; Mind Place does not download them during capture.');
    if (messages.some(message => message.attachments.some(attachment => attachment.unavailable_reason))) addWarning('Some media could not be copied and are recorded with an unavailable reason.');
    let title = (document.title ?? '').replace(/\s*[-–|]\s*(?:Google\s+)?Gemini\s*$/i, '').trim();
    if (!title || /^(?:Google\s+)?Gemini$/i.test(title)) title = messages.find(m => m.role === 'user')?.text.slice(0, 120) ?? 'Gemini conversation';
    title = title.slice(0, 500).trim() || 'Gemini conversation';
    const capture = { schema_version: 1, provider: 'gemini', conversation_id: conversationId, source_url: startingUrl,
      title, captured_at: new Date().toISOString(), capture_method: options.automatic ? 'automatic-dom' : 'manual-dom',
      completeness: 'partial', warnings, messages };
    if (byteLength(JSON.stringify(capture)) > MAX_CAPTURE_JSON_BYTES) return fail('Gemini capture exceeds the 31 MiB limit.');
    if (privateMode()) return fail('The Gemini conversation entered private mode during capture.');
    if (location.href !== startingUrl) return fail('The Gemini conversation navigated during capture.');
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
      if (location.href !== startingUrl) throw new Error('The Gemini conversation changed during loading; nothing was saved.');
      if (privateMode()) throw new Error('Private or temporary Gemini conversations are excluded; nothing was saved.');
      if (state.cancelled) throw new Error('Capture cancelled. Nothing was saved.');
    };
    const collect = () => {
      checkPage();
      const result = readSnapshot();
      if (!result.ok) {
        if (/No readable Gemini turns|No Gemini conversation turns/.test(result.error)) return '';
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
    const loadingMarks = () => [...document.querySelectorAll('main[aria-busy="true"],main [aria-busy="true"],main [role="progressbar"],infinite-scroller [role="progressbar"],infinite-scroller mat-progress-spinner,infinite-scroller [aria-busy="true"]')].filter(element => {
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
      const page = document.scrollingElement ?? document.documentElement;
      const canScroll = element => element.clientHeight > 0 && element.scrollHeight > element.clientHeight + 1;
      // An infinite-scroller can have a height without being the element that scrolls.
      for (let ancestor = first.parentElement; ancestor && ancestor !== document.body; ancestor = ancestor.parentElement) {
        if (/(auto|scroll|overlay)/.test(getComputedStyle(ancestor).overflowY) && canScroll(ancestor)) return ancestor;
      }
      if (canScroll(page)) return page;
      // Nothing overflows: a short chat that fits on the screen.
      const native = first.closest('infinite-scroller');
      if (native && native.clientHeight > 0) return native;
      for (let ancestor = first.parentElement; ancestor; ancestor = ancestor.parentElement) {
        if (/(auto|scroll|overlay)/.test(getComputedStyle(ancestor).overflowY) && ancestor.clientHeight > 0) return ancestor;
      }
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
          throw new Error('No recognizable Gemini messages were found in this page (Gemini page structure may have changed); nothing was saved.');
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
      warnings[0] = 'Manual scrolling collected Gemini turns across rendered page windows; unloaded turns, other response variants, and remote media may still be missing.';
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
export const geminiAdapter = Object.freeze({
  contractVersion: 1,
  id: 'gemini',
  pageOrigins: Object.freeze(['https://gemini.google.com']),
  parseConversationUrl: parseGeminiConversationUrl,
  capabilities: Object.freeze({ manualDom: true, manualHistory: true, automaticLoadedDom: true }),
  capture: captureGeminiConversation,
  control: controlCapture,
  finish: finishCapture,
  automatic: Object.freeze({
    scriptId: 'mind-place-loaded-auto-save-gemini',
    origins: Object.freeze(['https://gemini.google.com/*']),
    observerFile: 'auto-observer-gemini.js',
  }),
});

import fs from 'node:fs';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { verifyUiRules } from './verify-ui-rules.mjs';
import { guideDrift } from './mcp-local-read-setup.mjs';
import { kitDrift } from './curation-kit.mjs';
import { duplicateExampleNames } from './cargo-example-names.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const readJson = (relativePath) => JSON.parse(fs.readFileSync(path.join(root, relativePath), 'utf8'));

const product = readJson('package.json');
const tauri = readJson('src-tauri/tauri.conf.json');
const extension = readJson('extension/manifest.json');
const cargo = fs.readFileSync(path.join(root, 'Cargo.toml'), 'utf8');
const cargoVersion = cargo.match(/^version\s*=\s*"([^"]+)"/m)?.[1];
const cargoLicense = cargo.match(/^license\s*=\s*"([^"]+)"/m)?.[1];

if (!cargoVersion) throw new Error('Cannot read workspace version from Cargo.toml');
if (product.version !== cargoVersion || product.version !== tauri.version) {
  throw new Error(`Version mismatch: package=${product.version}, cargo=${cargoVersion}, tauri=${tauri.version}`);
}
if (product.license !== 'MIT' || cargoLicense !== product.license || readJson('package-lock.json').packages[''].license !== 'MIT') {
  throw new Error(`License mismatch: package=${product.license}, cargo=${cargoLicense}, npm-lock=${readJson('package-lock.json').packages[''].license}`);
}
const licenseText = fs.readFileSync(path.join(root, 'LICENSE'), 'utf8');
if (!licenseText.startsWith('MIT License\n\nCopyright (c) 2026 Kais Abiyyi\n') ||
    !licenseText.includes('Permission is hereby granted, free of charge') ||
    !licenseText.includes('THE SOFTWARE IS PROVIDED "AS IS"')) {
  throw new Error('Canonical MIT LICENSE or first-party copyright notice missing');
}
const activeDeclarations = ['README.md', 'CONTRIBUTING.md', 'package.json', 'package-lock.json', 'Cargo.toml'];
for (const file of activeDeclarations) {
  if (/AGPL-3\.0-or-later|GNU Affero General Public License v3/i.test(fs.readFileSync(path.join(root, file), 'utf8'))) {
    throw new Error(`Stale first-party AGPL declaration in ${file}`);
  }
}

if (extension.manifest_version !== 3) throw new Error('Capture extension must use Manifest V3');
if (JSON.stringify(extension.permissions) !== JSON.stringify(['activeTab', 'scripting', 'nativeMessaging', 'storage'])) {
  throw new Error('Unexpected capture extension permissions');
}
// MP-ADR-019 D1: exactly the three official provider origins, each optional and per provider.
if (JSON.stringify(extension.optional_host_permissions) !== JSON.stringify(['https://chatgpt.com/*', 'https://claude.ai/*', 'https://gemini.google.com/*'])) {
  throw new Error('Only optional ChatGPT, Claude and Gemini origin access may be declared');
}
if (extension.content_scripts?.length || extension.host_permissions?.length) {
  throw new Error('Capture extension cannot contain unconditional page scripts or host permissions');
}

// MP-R1-WP01 G6: webview capabilities must remain strictly ["core:default"]
// with no inline capability definitions in Tauri config files.
const tauriWin = readJson('src-tauri/tauri.windows.conf.json');
for (const [label, cfg] of [['src-tauri/tauri.conf.json', tauri], ['src-tauri/tauri.windows.conf.json', tauriWin]]) {
  if (cfg?.app?.security?.capabilities !== undefined) {
    throw new Error(`Inline app.security.capabilities is forbidden in ${label}`);
  }
}
const capabilitiesDir = path.join(root, 'src-tauri/capabilities');
if (!fs.existsSync(capabilitiesDir)) throw new Error('Missing src-tauri/capabilities directory');
function collectCapabilityFiles(dir, prefix = '') {
  const files = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const rel = prefix ? `${prefix}/${entry.name}` : entry.name;
    const full = path.join(dir, entry.name);
    const lstat = fs.lstatSync(full);
    if (lstat.isSymbolicLink()) {
      throw new Error(`Capability entry must not be a symlink: ${rel}`);
    }
    if (lstat.isDirectory()) {
      files.push(...collectCapabilityFiles(full, rel));
    } else if (lstat.isFile()) {
      files.push(rel);
    } else {
      throw new Error(`Capability entry must be a regular file or directory: ${rel}`);
    }
  }
  return files;
}
const capFiles = collectCapabilityFiles(capabilitiesDir).sort();
if (JSON.stringify(capFiles) !== JSON.stringify(['default.json'])) {
  throw new Error(`src-tauri/capabilities must contain only default.json; found: ${capFiles.join(', ') || '(none)'}`);
}
const cap = JSON.parse(fs.readFileSync(path.join(capabilitiesDir, 'default.json'), 'utf8'));
if (!Array.isArray(cap.permissions) || JSON.stringify(cap.permissions) !== JSON.stringify(['core:default'])) {
  throw new Error('Capability allowlist violation in src-tauri/capabilities/default.json: expected ["core:default"]');
}

// Examples of all workspace crates share target/<profile>/examples/: a name
// used by two crates makes `cargo run --example` run the wrong binary.
const duplicateExamples = duplicateExampleNames(root);
if (duplicateExamples.length) {
  throw new Error(`Duplicate cargo example names across workspace crates: ${duplicateExamples
    .map(({ name, crates }) => `${name} (${crates.join(', ')})`)
    .join('; ')}`);
}

const tracked = spawnSync('git', ['ls-files'], { cwd: root, encoding: 'utf8', windowsHide: true });
if (tracked.status !== 0) throw new Error(tracked.stderr || 'git ls-files failed');
const trackedFiles = tracked.stdout.split(/\r?\n/).filter(Boolean);
const forbidden = trackedFiles.filter((file) =>
  file === '.gitmodules' ||
  file === 'cos' ||
  file.startsWith('cos/') ||
  file.startsWith('outputs/') ||
  file.startsWith('release/') ||
  file.startsWith('target/') ||
  file.startsWith('node_modules/') ||
  file === 'THIRD-PARTY-NOTICES.txt'
);
if (forbidden.length) throw new Error(`Repository contains generated or legacy tracked paths: ${forbidden.join(', ')}`);

// MP-R1-WP02: the local read setup guides must match the single setup source.
const staleGuides = guideDrift(root);
if (staleGuides.length) throw new Error(`Setup guides out of date (${staleGuides.join(', ')}); run: node scripts/mcp-local-read-setup.mjs guides`);

// MP-R1-WP06: the reference curation agent kit must match its single prompt source.
const staleKit = kitDrift(root);
if (staleKit.length) throw new Error(`Curation agent kit out of date (${staleKit.join(', ')}); run: node scripts/curation-kit.mjs kit render`);

const uiRules = verifyUiRules({ rootDir: root });
if (!uiRules.ok) {
  const summary = uiRules.violations
    .slice(0, 10)
    .map((v) => `${v.code} ${v.file}:${v.line} (${v.detail})`)
    .join('; ');
  throw new Error(`UI2 design rules check failed (${uiRules.violations.length} violation(s)): ${summary}`);
}

console.log(`Repository contract OK — Mind Place ${product.version}, extension ${extension.version}, UI2 checked (${uiRules.checkedFiles} files)`);

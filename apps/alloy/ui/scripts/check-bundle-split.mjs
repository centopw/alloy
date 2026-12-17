#!/usr/bin/env node
// Verifies that secondary UI views, all 14 settings sections, and non-default locale catalogs
// are emitted as separate lazy chunks and are NOT modulepreloaded in build/index.html or
// statically imported by the entry/root route chunks.
import fs from 'node:fs';
import { resolve } from 'node:path';

const uiRoot = resolve(import.meta.dirname, '..');
const buildDir = resolve(uiRoot, 'build');
const indexHtmlPath = resolve(buildDir, 'index.html');
const manifestPath = resolve(uiRoot, '.svelte-kit/output/client/.vite/manifest.json');

if (!fs.existsSync(indexHtmlPath)) {
  console.error('Missing build/index.html — run `pnpm build` first.');
  process.exit(1);
}
if (!fs.existsSync(manifestPath)) {
  console.error('Missing .svelte-kit/output/client/.vite/manifest.json — run `pnpm build` first.');
  process.exit(1);
}

const indexHtml = fs.readFileSync(indexHtmlPath, 'utf8');
const manifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));

// Extract every JS modulepreload href from build/index.html (normalized without leading slash).
const preloaded = new Set(
  [...indexHtml.matchAll(/<link\s+href="\/([^"]+\.js)"\s+rel="modulepreload">/g)].map((m) => m[1]),
);

// Build transitive static import closure from all entry chunks + root route (nodes/0 and nodes/2).
const byFile = new Map(Object.values(manifest).map((entry) => [entry.file, entry]));
const byKey = new Map(Object.entries(manifest));

function collectStaticClosure(startKeys) {
  const visitedFiles = new Set();
  const queue = [...startKeys];
  while (queue.length > 0) {
    const key = queue.shift();
    const entry = byKey.get(key);
    if (!entry || visitedFiles.has(entry.file)) continue;
    visitedFiles.add(entry.file);
    for (const imp of entry.imports ?? []) {
      queue.push(imp);
    }
  }
  return visitedFiles;
}

const initialKeys = [
  ...Object.keys(manifest).filter(
    (k) =>
      k.includes('client-optimized/app.js') ||
      k.includes('client-optimized/nodes/0.js') ||
      k.includes('client-optimized/nodes/2.js') ||
      k.includes('entry/start'),
  ),
];
const initialFiles = collectStaticClosure(initialKeys);
for (const file of preloaded) initialFiles.add(file);

const REQUIRED_LAZY_MODULES = [
  // Secondary views
  'src/lib/components/onboarding/Onboarding.svelte',
  'src/lib/components/settings/SettingsDialog.svelte',
  'src/lib/components/shell/RoomInfoPanel.svelte',
  'src/lib/components/stickers/StickerPanel.svelte',
  'lottie-web/build/player/lottie_light_canvas',
  'src/lib/components/shell/CommandPalette.svelte',
  'src/lib/components/timeline/ForwardDialog.svelte',
  'src/lib/components/timeline/DeleteConfirm.svelte',
  'src/lib/components/updates/ChangelogDialog.svelte',
  'src/lib/components/settings/controls/ChatBackground.svelte',
  // All 14 settings sections
  'src/lib/components/settings/sections/Account.svelte',
  'src/lib/components/settings/sections/Networks.svelte',
  'src/lib/components/settings/sections/Appearance.svelte',
  'src/lib/components/settings/sections/Notifications.svelte',
  'src/lib/components/settings/sections/Preferences.svelte',
  'src/lib/components/settings/sections/Keyboard.svelte',
  'src/lib/components/settings/sections/SidebarPrefs.svelte',
  'src/lib/components/settings/sections/SecurityPrivacy.svelte',
  'src/lib/components/settings/sections/StorageArchive.svelte',
  'src/lib/components/settings/sections/HelpAbout.svelte',
  'src/lib/components/settings/sections/Tags.svelte',
  'src/lib/components/settings/sections/Permissions.svelte',
  'src/lib/components/settings/sections/Debug.svelte',
  'src/lib/components/settings/sync/DevicesSyncLive.svelte',
  // Non-default locale catalog
  'src/lib/i18n/vi.ftl?raw',
];

const byName = new Map(Object.values(manifest).map((entry) => [entry.name, entry]));

function findManifestEntry(mod) {
  if (manifest[mod]) return manifest[mod];
  // Shared lazy chunks (imported dynamically by the shell and statically by another lazy chunk,
  // such as ChatBackground shared with Appearance) are keyed by chunk id with their component name.
  const baseName = mod.split('/').pop()?.replace(/\.(svelte|ts|js)(\?.*)?$/, '');
  return baseName ? byName.get(baseName) : undefined;
}

const errors = [];

for (const mod of REQUIRED_LAZY_MODULES) {
  const entry = findManifestEntry(mod);
  if (!entry) {
    errors.push(`Expected lazy chunk manifest entry for "${mod}", but none was emitted.`);
    continue;
  }
  const chunkPath = resolve(buildDir, entry.file);
  if (!fs.existsSync(chunkPath)) {
    errors.push(`Lazy chunk "${entry.file}" for "${mod}" is missing from build/.`);
  }
  if (preloaded.has(entry.file)) {
    errors.push(`Lazy chunk "${entry.file}" (${mod}) must NOT be modulepreloaded in build/index.html.`);
  }
  if (initialFiles.has(entry.file)) {
    errors.push(`Lazy chunk "${entry.file}" (${mod}) is statically reachable from initial startup chunks.`);
  }
}

// Dev-only Hud should either be tree-shaken out of production or emitted only as a lazy chunk.
const hudEntry = manifest['src/lib/components/dev/Hud.svelte'];
if (hudEntry && (preloaded.has(hudEntry.file) || initialFiles.has(hudEntry.file))) {
  errors.push(`Dev Hud chunk "${hudEntry.file}" must NOT be in initial startup or modulepreload chunks.`);
}

// Sanity check: Vietnamese-only copy must not leak into any initial startup or modulepreloaded chunk.
const VI_SENTINEL = 'Chưa đọc';
for (const file of initialFiles) {
  const fullPath = resolve(buildDir, file);
  if (!fs.existsSync(fullPath)) continue;
  const content = fs.readFileSync(fullPath, 'utf8');
  if (content.includes(VI_SENTINEL)) {
    errors.push(`Vietnamese locale string "${VI_SENTINEL}" leaked into initial chunk "${file}".`);
  }
}

if (errors.length > 0) {
  console.error('Bundle split verification failed:\n' + errors.map((e) => `  - ${e}`).join('\n'));
  process.exit(1);
}

let initialBytes = 0;
for (const file of initialFiles) {
  const fullPath = resolve(buildDir, file);
  if (fs.existsSync(fullPath)) initialBytes += fs.statSync(fullPath).size;
}

const node2Entry = Object.entries(manifest).find(([k]) => k.includes('client-optimized/nodes/2.js'))?.[1];
const node2Bytes = node2Entry ? fs.statSync(resolve(buildDir, node2Entry.file)).size : 0;

console.log(
  `ok: ${REQUIRED_LAZY_MODULES.length} lazy modules verified absent from modulepreload and initial route` +
    ` (nodes/2: ${(node2Bytes / 1024).toFixed(2)} KiB, total initial JS: ${(initialBytes / 1024).toFixed(2)} KiB)`,
);

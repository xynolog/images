#!/usr/bin/env tsx
/**
 * Cleanup script: remove resource event streams whose effective storageUri
 * points at a file that does not exist on disk.
 *
 * This happens when:
 *   - a file is deleted from the working tree without a compensating event
 *   - the Generation Worker crashes mid-write, leaving a yield:created behind
 *   - a repo revert loses files but not events
 *
 * For each resource:
 *   - replay the event stream to compute the effective storageUri of its
 *     display (yield:created, then any later yield:moved that moves it: one
 *     that moves another of the resource's files is passed over)
 *   - track whether the resource ended up archived
 *   - if non-archived AND storageUri file is missing → delete the whole stream
 *
 * Archived resources are preserved: they're opaque to rebuild, so they don't
 * crash the Smelter, and keeping them preserves history.
 *
 * Where the streams are filed is read from Protocol's tables in the checkout
 * named first: `layout.json` (the streams' directory, the system stream, the
 * event files' names) and `shard-cases.json` (how many levels a shard is).
 *
 * Usage:
 *   npx tsx archivist/tools/cleanup-missing-storage-events.ts <Protocol checkout> /path/to/kb
 *   npx tsx archivist/tools/cleanup-missing-storage-events.ts <Protocol checkout> /path/to/kb --confirm
 */

import { promises as fs } from 'fs';
import { join, dirname } from 'path';

interface ParsedEvent {
  type: string;
  payload?: Record<string, unknown>;
}

/** What this tool reads of `archivist/layout.json`. */
interface Layout {
  eventStream: { path: string };
  systemStream: { path: string };
  eventFile: { name: string; digits: number };
}

/** What this tool reads of `archivist/shard-cases.json`. */
interface ShardCases {
  cases: { shard: string }[];
}

/** Where the Archivist files its streams, under the knowledge base's root. */
interface Streams {
  /** The directory every stream is filed under. */
  dir: string;
  /** The system stream's directory, within `dir`. */
  system: string;
  /** How many directories a shard is. */
  shardLevels: number;
  /** An event file's name. */
  eventFile: RegExp;
}

function escaped(text: string): string {
  return text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

/** The streams' layout, as the Protocol checkout at `protocol` states it. */
async function streams(protocol: string): Promise<Streams> {
  const tables = join(protocol, 'specs', 'src', 'archivist');
  const layout = JSON.parse(await fs.readFile(join(tables, 'layout.json'), 'utf-8')) as Layout;
  const shards = JSON.parse(await fs.readFile(join(tables, 'shard-cases.json'), 'utf-8')) as ShardCases;

  const [dir, filed, ...more] = layout.eventStream.path.split('/{shard}/');
  if (filed !== '{resourceId}' || more.length > 0) {
    throw new Error(`layout.json's eventStream.path is not <directory>/{shard}/{resourceId}: ${layout.eventStream.path}`);
  }
  const system = layout.systemStream.path.slice(dir.length + 1);
  if (!layout.systemStream.path.startsWith(`${dir}/`) || system.includes('/')) {
    throw new Error(`layout.json's systemStream.path is not a directory of ${dir}: ${layout.systemStream.path}`);
  }
  const levels = new Set(shards.cases.map(c => c.shard.split('/').length));
  if (levels.size !== 1) {
    throw new Error(`shard-cases.json's shards are not all of one depth: ${[...levels].join(', ')}`);
  }
  const [before, after, ...others] = layout.eventFile.name.split('{number}');
  if (after === undefined || others.length > 0) {
    throw new Error(`layout.json's eventFile.name does not hold {number} once: ${layout.eventFile.name}`);
  }
  return {
    dir,
    system,
    shardLevels: [...levels][0],
    eventFile: new RegExp(`^${escaped(before)}\\d{${layout.eventFile.digits}}${escaped(after)}$`),
  };
}

async function directories(path: string): Promise<string[]> {
  const out: string[] = [];
  for (const name of await fs.readdir(path)) {
    const st = await fs.stat(join(path, name)).catch(() => null);
    if (st?.isDirectory()) out.push(name);
  }
  return out;
}

async function listResourceDirs(eventsRoot: string, layout: Streams): Promise<string[]> {
  // Each resource's stream is filed under its shard's directories; the system
  // stream, where the Archivist files the knowledge base's own events, is
  // skipped. This walks the disk, so it reads a DIRECTORY NAME.
  let level: string[];
  try {
    level = (await directories(eventsRoot)).filter(name => name !== layout.system).map(name => join(eventsRoot, name));
  } catch {
    return [];
  }
  for (let depth = 1; depth <= layout.shardLevels; depth++) {
    const next: string[] = [];
    for (const dir of level) next.push(...(await directories(dir)).map(name => join(dir, name)));
    level = next;
  }
  return level;
}

async function readEvents(resourceDir: string, layout: Streams): Promise<ParsedEvent[]> {
  const events: ParsedEvent[] = [];
  // An event file's number has a fixed count of digits, so names sort as numbers do.
  const files = (await fs.readdir(resourceDir))
    .filter(f => layout.eventFile.test(f))
    .sort();
  for (const f of files) {
    const content = await fs.readFile(join(resourceDir, f), 'utf-8');
    for (const line of content.split('\n')) {
      if (!line.trim()) continue;
      try {
        events.push(JSON.parse(line));
      } catch {
        // malformed — ignore
      }
    }
  }
  return events;
}

/**
 * Strip the "file://" prefix and resolve against the KB root.
 * Returns null if the URI is not a file:// URI.
 */
function resolveStorageUri(kbRoot: string, storageUri: string): string | null {
  if (!storageUri.startsWith('file://')) return null;
  const rel = storageUri.slice('file://'.length);
  return join(kbRoot, rel);
}

interface ResourceSummary {
  resourceId: string;
  resourceDir: string;
  storageUri: string;
  resolvedPath: string;
  name: string;
}

async function main() {
  const [protocol, kbRoot] = process.argv.slice(2);
  const confirm = process.argv.includes('--confirm');

  if (!protocol || !kbRoot || kbRoot === '--confirm') {
    console.error('Usage: npx tsx archivist/tools/cleanup-missing-storage-events.ts <Protocol checkout> /path/to/kb [--confirm]');
    process.exit(1);
  }

  const layout = await streams(protocol);
  const eventsRoot = join(kbRoot, layout.dir);
  try {
    await fs.access(eventsRoot);
  } catch {
    console.error(`No ${layout.dir} directory at ${eventsRoot}`);
    process.exit(1);
  }

  const resourceDirs = await listResourceDirs(eventsRoot, layout);
  console.log(`Scanning ${resourceDirs.length} resource event streams under ${eventsRoot}`);

  const toDelete: ResourceSummary[] = [];
  let scanned = 0;
  let noStorageUri = 0;
  let archived = 0;
  let present = 0;

  for (const resourceDir of resourceDirs) {
    scanned++;
    const resourceId = resourceDir.split('/').pop()!;
    const events = await readEvents(resourceDir, layout);

    let storageUri: string | null = null;
    let isArchived = false;
    let name = '';

    for (const ev of events) {
      const p = (ev.payload ?? {}) as Record<string, unknown>;
      switch (ev.type) {
        case 'yield:created':
        case 'yield:cloned':
          if (typeof p.storageUri === 'string') storageUri = p.storageUri;
          if (typeof p.name === 'string') name = p.name;
          break;
        case 'yield:moved':
          if (
            typeof p.fromUri === 'string' && typeof p.toUri === 'string' && storageUri !== null &&
            resolveStorageUri(kbRoot, p.fromUri) === resolveStorageUri(kbRoot, storageUri)
          ) storageUri = p.toUri;
          break;
        case 'mark:archived':
          isArchived = true;
          break;
        case 'mark:unarchived':
          isArchived = false;
          break;
      }
    }

    if (!storageUri) { noStorageUri++; continue; }
    if (isArchived) { archived++; continue; }

    const resolved = resolveStorageUri(kbRoot, storageUri);
    if (!resolved) { noStorageUri++; continue; }

    try {
      await fs.access(resolved);
      present++;
    } catch {
      toDelete.push({ resourceId, resourceDir, storageUri, resolvedPath: resolved, name });
    }
  }

  console.log('');
  console.log(`Scanned:         ${scanned}`);
  console.log(`  present:       ${present}`);
  console.log(`  archived:      ${archived}  (preserved)`);
  console.log(`  no storageUri: ${noStorageUri}  (preserved)`);
  console.log(`  MISSING:       ${toDelete.length}`);
  console.log('');

  if (toDelete.length === 0) {
    console.log('Nothing to clean up.');
    return;
  }

  console.log('Resources whose effective storageUri points at a missing file:');
  console.log('');
  for (const r of toDelete) {
    console.log(`  ${r.resourceId}  "${r.name}"`);
    console.log(`    storageUri:  ${r.storageUri}`);
    console.log(`    resolved:    ${r.resolvedPath}`);
    console.log(`    event dir:   ${r.resourceDir}`);
    console.log('');
  }

  if (!confirm) {
    console.log('DRY RUN — no files were deleted.');
    console.log('Re-run with --confirm to delete the above event directories.');
    return;
  }

  console.log('Deleting event directories...');
  for (const r of toDelete) {
    await fs.rm(r.resourceDir, { recursive: true, force: true });
    console.log(`  rm -rf ${r.resourceDir}`);
    // Also clean up empty parent shard dirs so the tree stays tidy
    for (let p = dirname(r.resourceDir); p.startsWith(eventsRoot) && p !== eventsRoot; p = dirname(p)) {
      try {
        const entries = await fs.readdir(p);
        if (entries.length === 0) await fs.rmdir(p);
        else break;
      } catch { break; }
    }
  }
  console.log('');
  console.log(`Done. ${toDelete.length} resource event streams removed.`);
  console.log('Next gateway start will rebuild views from the surviving events.');
}

main().catch(err => {
  console.error(err);
  process.exit(1);
});

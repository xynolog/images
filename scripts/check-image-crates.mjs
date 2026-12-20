#!/usr/bin/env node
/**
 * The crates each Rust service image's binaries link, the service's and the
 * supervisor's beside it (audit-supervision.sh): every one under a license the
 * published images' policy permits, and every one — no more — credited in
 * that service image's NOTICE.
 *
 * An image carries no Cargo.lock and no source, so this is where the crates'
 * licenses are held, before the image exists. What a binary links is cargo's
 * own answer for the build the image's Dockerfile compiles it in, on each
 * platform the images are built for: scripts/list-image-crates.sh lists it,
 * and says why it is asked so. Each crate's license, and whether it compiles
 * native code in, is `cargo metadata`'s. Cargo's legacy `A/B` license form
 * means `A OR B`.
 *
 * A crate that compiles native code into the binary (`links` in its manifest)
 * is one whose license field may not cover all it ships, and metadata cannot
 * say. NATIVE records what each such crate compiles in, read from its source;
 * a linked crate with `links` that NATIVE does not describe fails the check, and
 * so does an entry for a crate that is not linked.
 *
 * Usage (CI's crates job runs it):
 *   scripts/list-image-crates.sh <dir>                         # list, with cargo
 *   node scripts/check-image-crates.mjs <dir>                  # check
 *   node scripts/check-image-crates.mjs --write <dir>          # rewrite the NOTICEs' crate lists
 */
import { readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { loadPolicy } from '../.github/scripts/license-policy.mjs';

const ROOT = fileURLToPath(new URL('..', import.meta.url));
/** The supervisor's package, which every Rust image ships beside its service's binary. */
const SUPERVISOR = 'xynolog-supervisor';
/** Each image that ships a Rust binary: the binary's package, and the image's NOTICE. */
const IMAGES = [
  { service: 'gateway', binary: 'xynolog-gateway', notice: 'gateway/NOTICE' },
  { service: 'dispatcher', binary: 'xynolog-dispatcher', notice: 'dispatcher/NOTICE' },
  { service: 'archivist', binary: 'xynolog-archivist', notice: 'archivist/NOTICE' },
  { service: 'smelter', binary: 'xynolog-smelter', notice: 'smelter/NOTICE' },
  { service: 'weaver', binary: 'xynolog-weaver', notice: 'weaver/NOTICE' },
  { service: 'librarian', binary: 'xynolog-librarian', notice: 'librarian/NOTICE' },
  { service: 'worker', binary: 'xynolog-worker', notice: 'worker/NOTICE' },
];
const NATIVE_HEADING = '  Native code those crates compile into the binaries:';

/**
 * Each crate that links native code: `null` when the crate's own license
 * covers that code, or the library it compiles in under a license of its own,
 * which the NOTICE credits beside the crates.
 */
const NATIVE = {
  // BoringSSL-derived C and assembly, under the crate's own Apache-2.0 AND ISC.
  ring: null,
  // The jemalloc allocator, whose COPYING the crate's source carries.
  'tikv-jemalloc-sys': { name: 'jemalloc', license: 'BSD-2-Clause' },
};

const args = process.argv.slice(2);
const write = args.includes('--write');
const [directory, ...rest] = args.filter((a) => a !== '--write');
if (!directory || rest.length > 0) {
  console.error('Usage: node scripts/check-image-crates.mjs [--write] <directory scripts/list-image-crates.sh wrote>');
  process.exit(2);
}

const metadata = JSON.parse(readFileSync(join(directory, 'metadata.json'), 'utf8'));
const packages = new Map(metadata.packages.map((p) => [`${p.name} v${p.version}`, p]));
const CRATES_IO = 'registry+https://github.com/rust-lang/crates.io-index';

/** Each image's listings, one a platform, by its service: linked-<service>-<target>.txt. */
const listingsOf = new Map();
for (const name of readdirSync(directory)) {
  const service = /^linked-([a-z]+)-.*\.txt$/.exec(name)?.[1];
  if (service) listingsOf.set(service, [...(listingsOf.get(service) ?? []), name]);
}

/**
 * What `binaries` link in the builds of `service`'s image, over every
 * platform: each crate from crates.io by name, with its license, and those
 * that compile native code.
 */
function linkedBy(service, binaries) {
  const linked = new Map();
  const native = new Set();
  const listings = listingsOf.get(service);
  if (!listings) throw new Error(`${directory} holds no linked-${service}-<target>.txt`);
  for (const listing of listings) {
    const built = new Set();
    let root = '';
    for (const line of readFileSync(join(directory, listing), 'utf8').split('\n')) {
      if (line === '') continue;
      // The crate's depth in its tree, `name vX.Y.Z`, and a workspace crate's path.
      const named = /^(\d+) ((\S+) v\S+)( \(.*\))?$/.exec(line);
      const pkg = named && packages.get(named[2]);
      if (!pkg) throw new Error(`${listing}: metadata.json has no package for "${line}"`);
      if (named[1] === '0') {
        root = named[3];
        built.add(root);
      }
      // Built beside this image's binaries, and in no image of this service.
      if (!binaries.includes(root)) continue;
      // A crate by path is Xynolog's own, which the NOTICE credits as a whole:
      // the workspace's, or the SDK's, which the bundle stages and the
      // workspace patches in. Every other crate comes from crates.io.
      if (pkg.source === null) continue;
      if (pkg.source !== CRATES_IO) throw new Error(`${listing}: ${pkg.name} v${pkg.version} comes from ${pkg.source}, not crates.io`);
      linked.set(pkg.name, pkg.license ?? null);
      if (pkg.links) native.add(pkg.name);
    }
    for (const binary of binaries) {
      if (!built.has(binary)) throw new Error(`${listing}: ${service}/Dockerfile builds no ${binary}`);
    }
  }
  return { linked, native };
}

const policy = loadPolicy(join(ROOT, '.github/licenses/allowlist.txt'), join(ROOT, '.github/licenses/exceptions.txt'));
const spdx = (license) => license.replace(/\s*\/\s*/g, ' OR ');
const problems = [];
const rewritten = [];
const nativeAnywhere = new Set();
for (const service of listingsOf.keys()) {
  if (!IMAGES.some((image) => image.service === service)) problems.push(`${service}/Dockerfile builds a Rust binary, and IMAGES does not list it`);
}
for (const { service, binary, notice: noticePath } of IMAGES) {
  const binaries = `${binary} and ${SUPERVISOR}`;
  const { linked, native } = linkedBy(service, [binary, SUPERVISOR]);
  if (linked.size === 0) {
    problems.push(`the listings name no crate ${binaries} link. Silence is not agreement.`);
    continue;
  }
  for (const name of native) nativeAnywhere.add(name);
  for (const [name, license] of linked) {
    const judged = license ?? policy.exceptionFor(name);
    if (!judged) problems.push(`${name} declares no license`);
    else if (!policy.allows(spdx(judged), name)) problems.push(`${name} is ${judged}, which .github/licenses/allowlist.txt does not permit`);
  }
  for (const name of [...native].sort()) {
    if (!(name in NATIVE)) problems.push(`${name} compiles native code into ${binaries}, and NATIVE does not say what: read its source, then describe it`);
  }

  const crateLines = [...linked].sort(([a], [b]) => a.localeCompare(b)).map(([name, license]) => `    ${name} - ${spdx(license ?? policy.exceptionFor(name))}`);
  const nativeLines = Object.entries(NATIVE)
    .filter(([crate, library]) => library && native.has(crate))
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([crate, library]) => `    ${library.name} - ${library.license} (compiled in by ${crate})`);

  let notice = readFileSync(join(ROOT, noticePath), 'utf8');
  const before = notice;
  /** The NOTICE's list under `heading` is exactly `lines`, in order — or, with --write, becomes it. */
  const census = (heading, lines, what) => {
    const start = notice.indexOf(`${heading}\n`);
    const end = start < 0 ? -1 : notice.indexOf('\n\n', start);
    if (start < 0 || end < 0) {
      if (lines.length > 0) problems.push(`${noticePath} has no "${heading.trim()}" section, ended by a blank line`);
      return;
    }
    const credited = notice.slice(start + heading.length + 1, end).split('\n');
    const want = lines.join('\n');
    if (credited.join('\n') === want) return;
    if (write) {
      notice = notice.slice(0, start + heading.length + 1) + want + notice.slice(end);
      rewritten.push(`${noticePath}: ${lines.length} ${what}`);
      return;
    }
    const have = new Set(credited);
    const missing = lines.filter((l) => !have.has(l)).map((l) => `${noticePath} does not credit: ${l.trim()}`);
    const extra = credited.filter((l) => !lines.includes(l)).map((l) => `${noticePath} credits, and neither ${binaries} links: ${l.trim()}`);
    problems.push(...missing, ...extra, ...(missing.length + extra.length === 0 ? [`${noticePath}'s ${what} list is out of order`] : []));
  };
  census(`  Rust crates compiled into the ${service} binary and the supervisor (from crates.io):`, crateLines, 'crates');
  census(NATIVE_HEADING, nativeLines, 'native libraries');
  if (notice !== before) writeFileSync(join(ROOT, noticePath), notice);
}
for (const [crate, library] of Object.entries(NATIVE)) {
  if (!nativeAnywhere.has(crate)) problems.push(`NATIVE describes ${crate}, which no image's binaries link`);
  else if (library && !policy.allows(library.license, library.name)) problems.push(`${crate} compiles in ${library.name}, ${library.license}, which .github/licenses/allowlist.txt does not permit`);
}
for (const line of rewritten) console.log(`✓ rewrote ${line}`);

if (problems.length > 0) {
  console.error('✗ image crates:');
  for (const p of problems) console.error(`    ${p}`);
  console.error('  A crate outside the policy is dropped, or its licence reviewed and added to .github/licenses/allowlist.txt;');
  console.error('  the NOTICE lists are rewritten with --write.');
  process.exit(1);
}
console.log(`✓ image crates — ${IMAGES.map((i) => i.binary).join(' and ')}, each beside ${SUPERVISOR}: each crate linked permitted by the licence policy and credited in its image's NOTICE`);

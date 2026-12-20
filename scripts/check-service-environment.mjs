#!/usr/bin/env node
/**
 * lint:service-environment — each Rust service reads exactly the environment
 * protocol/specs/src/service-environment/variables.json lists for it.
 *
 * For each service in SERVICES:
 *
 * 1. Reads, both directions. Every environment read in the service's source —
 *    its crate's, and every workspace or SDK crate's it links — is a row
 *    listing the service with `readBy: service`, and every such row is read —
 *    by literal name (`env::var`, `env::var_os`), or by the SDK's constant of
 *    it (`service_environment::NAME`, whose value its generated file states).
 *    A computed name is allowed only where DYNAMIC says why; `env::vars()` and
 *    `EnvFilter::from_default_env` never are.
 * 2. Provision. An `image` row is set by the service's Dockerfile, or by the
 *    supervisor in each life's environment (`.env(NAME, …)` in
 *    packages/rust/supervisor, by the SDK's constant of the name), which every
 *    Rust image runs its service under (audit-supervision.sh). A `launcher`
 *    row is the launcher's to pass, and the launcher is not in this
 *    repository.
 * 3. Exercise. The service's conformance suite names every row that lists it.
 *
 * The table covers every Xynolog service; a row names services from the
 * Protocol's vocabulary of them, and only the Rust services' rows are held here.
 *
 * The SDK's crates are read from the directory scripts/prepare-rust-sdk-artifacts.py
 * stages them in, the one the Rust images build against:
 *
 *   node scripts/check-service-environment.mjs <staged SDK crates directory>
 */
import { readFileSync, readdirSync, statSync } from 'node:fs';
import { isAbsolute, join, posix, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { withoutComments } from '../.github/scripts/checks/source-text.mjs';

const ROOT = fileURLToPath(new URL('..', import.meta.url));
const TABLE = 'protocol/specs/src/service-environment/variables.json';
const TABLE_SCHEMA = 'protocol/specs/src/service-environment/ServiceEnvironmentVariables.json';
/** The schema a row's service is one of, and where in it: the Protocol's vocabulary of services. */
const VOCABULARY = { file: 'protocol/specs/src/service-telemetry/ServiceTelemetryTelemetry.json', pointer: '/properties/spans/items/properties/services/items' };
/** The supervisor's source: what it sets in each life's environment, the image provides. */
const SUPERVISOR = 'packages/rust/supervisor/src';

/** Each service the table covers: its crate, its image, and its suite. */
const SERVICES = [
  { name: 'gateway', crate: 'gateway', dockerfile: 'gateway/Dockerfile', cases: 'protocol/conformance/ocaml/gateway' },
  { name: 'dispatcher', crate: 'dispatcher', dockerfile: 'dispatcher/Dockerfile', cases: 'protocol/conformance/ocaml/dispatcher' },
  { name: 'archivist', crate: 'archivist', dockerfile: 'archivist/Dockerfile', cases: 'protocol/conformance/ocaml/archivist' },
  { name: 'smelter', crate: 'smelter', dockerfile: 'smelter/Dockerfile', cases: 'protocol/conformance/ocaml/smelter' },
  { name: 'weaver', crate: 'weaver', dockerfile: 'weaver/Dockerfile', cases: 'protocol/conformance/ocaml/weaver' },
  { name: 'librarian', crate: 'librarian', dockerfile: 'librarian/Dockerfile', cases: 'protocol/conformance/ocaml/librarian' },
  { name: 'worker', crate: 'worker', dockerfile: 'worker/Dockerfile', cases: 'protocol/conformance/ocaml/worker_service' },
];

const READERS = new Set(['service', 'opentelemetry']);
const PROVIDERS = new Set(['launcher', 'image', 'operator']);

/** Files that read by a computed name, and why each is bounded. */
const DYNAMIC = {
  'packages/rust/core/src/config.rs': 'from_environment reads the variables a document names (the gateway\'s signal.userEnv and signal.passwordEnv, the dispatcher\'s queue.userEnv and queue.passwordEnv, the Smelter\'s vectors.tokenEnv and embedding.apiKeyEnv, the Weaver\'s graph.passwordEnv)',
  'librarian/src/main.rs': 'secret reads the variables the Librarian\'s document names (graph.passwordEnv, vectors.tokenEnv, embedding.apiKeyEnv, matcher.apiKeyEnv, gatherer.apiKeyEnv), refusing in the words of its own messages table',
  'worker/src/main.rs': 'started reads the variable each engine of the document names for its provider\'s key (knowledgeBases[].engines[].apiKeyEnv)',
};

const failures = [];
const fail = (message) => failures.push(message);
const read = (path) => readFileSync(isAbsolute(path) ? path : join(ROOT, path), 'utf8');

if (process.argv.length !== 3) {
  console.error('Usage: node scripts/check-service-environment.mjs <staged SDK crates directory>');
  process.exit(2);
}
const STAGED = join(resolve(process.argv[2]), 'crates');

const schemaAt = (schema, pointer) => pointer.split('/').slice(1).reduce((at, key) => at?.[key], schema);
const vocabularyRef = schemaAt(JSON.parse(read(TABLE_SCHEMA)), '/properties/variables/items/properties/services/items/$ref');
if (vocabularyRef !== `https://xynolog.org/protocol/${posix.basename(VOCABULARY.file)}#${VOCABULARY.pointer}`) {
  fail(`${TABLE_SCHEMA} takes a row's services from ${vocabularyRef}, and VOCABULARY names ${VOCABULARY.file}#${VOCABULARY.pointer}`);
}
const serviceNames = new Set(schemaAt(JSON.parse(read(VOCABULARY.file)), VOCABULARY.pointer)?.enum ?? []);
if (serviceNames.size === 0) fail(`${VOCABULARY.file}#${VOCABULARY.pointer} names no service`);
for (const service of SERVICES) if (!serviceNames.has(service.name)) fail(`SERVICES names ${service.name}, which ${VOCABULARY.file} does not`);

// ── the table ───────────────────────────────────────────────────────────────
const table = JSON.parse(read(TABLE));
const rows = Array.isArray(table.variables) ? table.variables : [];
if (rows.length === 0) fail(`${TABLE} lists no variables`);
const seen = new Set();
for (const row of rows) {
  const where = `${TABLE}: ${row?.name ?? JSON.stringify(row)}`;
  if (typeof row?.name !== 'string' || !/^[A-Z_][A-Z0-9_]*$/.test(row.name)) fail(`${where}: name is not an environment variable name`);
  if (seen.has(row.name)) fail(`${where}: listed twice`);
  seen.add(row.name);
  if (!Array.isArray(row.services) || row.services.length === 0) fail(`${where}: services names none`);
  else for (const s of row.services) if (!serviceNames.has(s)) fail(`${where}: services names ${s}, which is not one of ${[...serviceNames].join(', ')}`);
  if (!READERS.has(row.readBy)) fail(`${where}: readBy is not one of ${[...READERS].join(', ')}`);
  if (!PROVIDERS.has(row.providedBy)) fail(`${where}: providedBy is not one of ${[...PROVIDERS].join(', ')}`);
  if (typeof row.required !== 'boolean') fail(`${where}: required is not true or false`);
  if (typeof row.effect !== 'string' || row.effect.trim() === '') fail(`${where}: no effect`);
}
const rowsOf = (service) => rows.filter((r) => Array.isArray(r.services) && r.services.includes(service));

// ── 1. reads, both directions ───────────────────────────────────────────────
function sourceFiles(dir) {
  const out = [];
  for (const entry of readdirSync(isAbsolute(dir) ? dir : join(ROOT, dir))) {
    const path = join(dir, entry);
    if (statSync(isAbsolute(path) ? path : join(ROOT, path)).isDirectory()) out.push(...sourceFiles(path));
    else if (entry.endsWith('.rs')) out.push(path);
  }
  return out;
}

const NAMED = /\benv::var(?:_os)?\(\s*"([A-Z_][A-Z0-9_]*)"\s*\)/g;
const BY_CONSTANT = /\benv::var(?:_os)?\(\s*(?:crate|xynolog)::service_environment::([A-Z_][A-Z0-9_]*)\s*\)/g;
const COMPUTED = /\benv::var(?:_os)?\(\s*(?!"|(?:crate|xynolog)::service_environment::[A-Z_][A-Z0-9_]*\s*\))/g;
const WHOLE = /\benv::vars(?:_os)?\s*\(/g;
const IMPLICIT = /\bfrom_default_env\b/g;

/**
 * The workspace's crates by package name: their directories, from the
 * repository's root (packages/rust/Cargo.toml names each from its own). A
 * published crate's entry names its version beside its path, and a crate
 * whose dependents each choose its features turns its defaults off there.
 */
const WORKSPACE = new Map(
  [...read('packages/rust/Cargo.toml').matchAll(/^([a-z][a-z0-9-]*) = \{ path = "([^"]+)"(?:, version = "[^"]+")?(?:, default-features = false)? \}$/gm)].map(([, name, path]) => [name, posix.normalize(posix.join('packages/rust', path))]),
);
// An entry written any other way would be a crate whose source is never read,
// and a variable read there would look like one nothing reads.
const BY_PATH = read('packages/rust/Cargo.toml').split('\n').filter((line) => line.includes('path = "')).length;
if (WORKSPACE.size !== BY_PATH) fail(`packages/rust/Cargo.toml names ${BY_PATH} crates by path, and ${WORKSPACE.size} of them were read: an entry is written in a shape this lint does not know`);

/**
 * The SDK's crates by package name: their staged directories. Packaging
 * rewrites a crate's manifest, which then names each dependency in a table of
 * its own (`[dependencies.<name>]`, `[target.<cfg>.dependencies.<name>]`).
 */
const SDK = new Map(
  readdirSync(STAGED).map((entry) => {
    const dir = join(STAGED, entry);
    const name = read(join(dir, 'Cargo.toml')).match(/^\[package\]$[^[]*?^name = "([^"]+)"$/m)?.[1];
    if (!name) fail(`${dir}/Cargo.toml names no package`);
    return [name, dir];
  }),
);
if (SDK.size === 0) fail(`${STAGED} holds no SDK crate`);
const SDK_DIRS = new Set(SDK.values());

/** The SDK's constant of each variable's name, by the constant: what its generated file says it holds. */
const SDK_CONSTANTS_FILE = SDK.has('xynolog') ? join(SDK.get('xynolog'), 'src/generated/service_environment.rs') : undefined;
if (!SDK_CONSTANTS_FILE) fail(`${STAGED} holds no xynolog crate`);
const SDK_CONSTANTS = new Map(
  SDK_CONSTANTS_FILE ? [...read(SDK_CONSTANTS_FILE).matchAll(/^pub const ([A-Z_][A-Z0-9_]*): &str = "([A-Z_][A-Z0-9_]*)";$/gm)].map(([, constant, name]) => [constant, name]) : [],
);
if (SDK_CONSTANTS_FILE && SDK_CONSTANTS.size === 0) fail(`${SDK_CONSTANTS_FILE} states no variable's name`);
for (const name of SDK.keys()) if (WORKSPACE.has(name)) fail(`${name} is both a workspace crate and a staged SDK crate`);
const CRATES = new Map([...WORKSPACE, ...SDK]);

/** The crates a manifest depends on to build its library and binaries, not its tests or build script. */
function dependencyNames(dir) {
  const manifest = read(join(dir, 'Cargo.toml'));
  if (SDK_DIRS.has(dir)) {
    return [...manifest.matchAll(/^\[(?:target\.[^\]]+\.)?dependencies\.([a-z][a-z0-9_-]*)\]$/gm)].map((m) => m[1]);
  }
  const dependencies = manifest.split(/^\[build-dependencies\]$/m)[0];
  return [...dependencies.matchAll(/^([a-z][a-z0-9-]*)(?:\.workspace = true| = \{ workspace = true)/gm)].map((m) => m[1]);
}

/**
 * The source a service's binary is built from: its crate's, and each workspace
 * or SDK crate's it reaches through its manifests' dependencies — never a
 * build script's (`src/` only).
 */
function crateSources(crate) {
  const crates = new Set([crate]);
  const pending = [crate];
  while (pending.length > 0) {
    for (const name of dependencyNames(pending.pop())) {
      const path = CRATES.get(name);
      if (path && !crates.has(path)) {
        crates.add(path);
        pending.push(path);
      }
    }
  }
  return [...crates].map((c) => `${c}/src`);
}

for (const file of Object.keys(DYNAMIC)) {
  if (!COMPUTED.test(withoutComments(read(file)))) fail(`DYNAMIC names ${file}, which reads no variable by a computed name: remove it`);
  COMPUTED.lastIndex = 0;
}

// What the supervisor sets in each life's environment: each `.env(` names an
// SDK constant, imported from xynolog::service_environment or named by its
// path, as the reads above are. A name set any other way is one this check
// cannot read, and it fails.
const SDK_PATH = 'xynolog::service_environment::';
const supervisorSets = new Set();
for (const file of sourceFiles(SUPERVISOR)) {
  const text = withoutComments(read(file));
  const imported = new Set(
    [...text.matchAll(/^use xynolog::service_environment::(?:\{([^}]*)\}|([A-Z_][A-Z0-9_]*));$/gm)].flatMap(([, list, one]) => (one ? [one] : list.split(',').map((s) => s.trim()).filter(Boolean))),
  );
  for (const [, argument] of text.matchAll(/\.env\(\s*([^,)]*?)\s*,/g)) {
    const constant = argument.startsWith(SDK_PATH) ? argument.slice(SDK_PATH.length) : imported.has(argument) ? argument : undefined;
    const name = constant === undefined ? undefined : SDK_CONSTANTS.get(constant);
    if (name === undefined) fail(`${file} sets ${argument} in a life's environment, which is no constant ${SDK_CONSTANTS_FILE} states`);
    else supervisorSets.add(name);
  }
  if (/\.envs\(/.test(text)) fail(`${file} sets a life's environment by .envs(); the supervisor sets each variable by the SDK's constant of its name`);
}
if (supervisorSets.size === 0) fail(`${SUPERVISOR} sets no variable in a life's environment: the check has lost what it reads`);

for (const service of SERVICES) {
  const sources = crateSources(service.crate);
  const reads = new Map(); // name → files
  for (const file of sources.flatMap(sourceFiles)) {
    const text = withoutComments(read(file));
    for (const m of text.matchAll(NAMED)) reads.set(m[1], [...(reads.get(m[1]) ?? []), file]);
    for (const [, constant] of text.matchAll(BY_CONSTANT)) {
      const name = SDK_CONSTANTS.get(constant);
      if (name === undefined) fail(`${file} reads service_environment::${constant}, which ${SDK_CONSTANTS_FILE} does not state`);
      else reads.set(name, [...(reads.get(name) ?? []), file]);
    }
    if (COMPUTED.test(text) && !(file in DYNAMIC)) fail(`${file} reads the environment by a computed name; the ${service.name} reads only the variables ${TABLE} lists for it`);
    COMPUTED.lastIndex = 0;
    if (WHOLE.test(text)) fail(`${file} takes the whole environment; the ${service.name} reads only the variables ${TABLE} lists for it`);
    WHOLE.lastIndex = 0;
    if (IMPLICIT.test(text)) fail(`${file} lets a library read the environment for it (from_default_env); the ${service.name} reads only the variables ${TABLE} lists for it`);
    IMPLICIT.lastIndex = 0;
  }
  const listed = rowsOf(service.name);
  const readByService = new Set(listed.filter((r) => r.readBy === 'service').map((r) => r.name));
  for (const [name, files] of reads) {
    if (!readByService.has(name)) fail(`${[...new Set(files)].join(', ')} read ${name}, which ${TABLE} does not list as read by the ${service.name}`);
  }
  for (const name of readByService) {
    if (!reads.has(name)) fail(`${TABLE} lists ${name} as read by the ${service.name}, and nothing in ${sources.join(', ')} reads it`);
  }

  // ── 2. provision ──────────────────────────────────────────────────────────
  const imageSet = new Set(supervisorSets);
  let inEnv = false;
  for (const l of read(service.dockerfile).split('\n')) {
    if (/^ENV\s/.test(l)) inEnv = true;
    if (inEnv) for (const m of l.matchAll(/(?:^ENV\s+|\s)([A-Z_][A-Z0-9_]*)=/g)) imageSet.add(m[1]);
    if (!l.trimEnd().endsWith('\\')) inEnv = false;
  }
  for (const row of listed) {
    if (row.providedBy === 'image' && !imageSet.has(row.name)) fail(`${TABLE} says the image provides ${row.name}, and neither ${service.dockerfile} nor ${SUPERVISOR} sets it`);
  }

  // ── 3. exercise ───────────────────────────────────────────────────────────
  const casesText = readdirSync(join(ROOT, service.cases)).filter((f) => f.endsWith('.ml')).map((f) => read(join(service.cases, f))).join('\n');
  for (const row of listed) {
    if (!new RegExp(`\\b${row.name}\\b`).test(casesText)) fail(`no case in ${service.cases} names ${row.name}`);
  }
}

if (failures.length > 0) {
  console.error(`❌ lint:service-environment — ${failures.length} problem(s):`);
  for (const f of failures) console.error(`   ${f}`);
  process.exit(1);
}
console.log(`✅ lint:service-environment — ${rows.length} variables over ${SERVICES.map((s) => `the ${s.name} (${rowsOf(s.name).length})`).join(' and ')}: every read listed, every listed read (${SDK.size} SDK crates staged), set by the image where the table says, and exercised by each suite (${relative(ROOT, join(ROOT, TABLE))})`);

#!/usr/bin/env node
/**
 * lint:rust-images — the Rust service images share their toolchain, the
 * workspace's recipe and the supervisor, and each builder builds what its
 * images copy.
 *
 * A Rust service's image is the <service>/Dockerfile with a stage FROM the
 * Rust builders' toolchain, `FROM ${RUST_BUILDER_IMAGE}`
 * (packages/rust/builder.Dockerfile). Its stages are read by name
 * (`FROM … AS <name>`), and its last stage is the runtime stage, which is where
 * the image states its facts (its port, health route, user, environment and
 * command). A stage's text is its FROM line, the comments directly above it,
 * and every line up to the next stage's.
 *
 * 1. `chef` (the stage FROM that toolchain, which every other one is built on),
 *    `planner` (the workspace's source, and cargo-chef's recipe of it) and
 *    `supervisor` (the supervisor's binary, which boot.sh runs the service
 *    under) are the same text in every one. An image built after, or beside,
 *    another reuses them instead of preparing the workspace again, and every
 *    image carries the same supervisor. The stage builds (`-p`) and keeps
 *    (`cp target/release/`) exactly the one binary each image copies out of it
 *    (`COPY --from=supervisor /<binary>`); audit-supervision.sh holds where.
 * 2. Each has a `builder`, and the images whose builders build the same
 *    binaries (`-p`) share one builder, the same text, so they share one
 *    compile. A builder of an image's own builds what that image alone needs,
 *    linked as it needs it.
 * 3. A builder builds (`-p`) and keeps (`cp target/release/`) exactly the
 *    binaries its images copy out of it (`COPY --from=builder /<binary>`).
 * 4. `planner` copies every member of the workspace: its manifest and its
 *    `src`. Cargo loads every member to build any one, so a member it leaves
 *    out fails every image's build.
 */
import { existsSync, readFileSync, readdirSync } from 'node:fs';
import { join, posix } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = fileURLToPath(new URL('..', import.meta.url));
/** The workspace's root, which names its members. */
const WORKSPACE = 'packages/rust';
/** The stage that is FROM the Rust builders' toolchain. */
const TOOLCHAIN = /^FROM \$\{RUST_BUILDER_IMAGE\} /;
/** The stages every Rust image shares, word for word. */
const SHARED = ['chef', 'planner', 'supervisor'];
const failures = [];
const fail = (message) => failures.push(message);

/** A Dockerfile's stages, in order: each one's name (none for an unnamed stage), FROM line and text. */
function stagesOf(lines) {
  const froms = lines.flatMap((line, at) => (/^FROM /.test(line) ? [at] : []));
  const starts = froms.map((at) => {
    let start = at;
    while (start > 0 && lines[start - 1].startsWith('#')) start--;
    return start;
  });
  return froms.map((at, k) => ({
    name: / AS ([a-z][a-z0-9-]*)$/.exec(lines[at])?.[1],
    from: lines[at],
    text: lines.slice(starts[k], k + 1 < froms.length ? starts[k + 1] : lines.length).join('\n').trimEnd(),
  }));
}

/** The binaries a stage builds (`-p`), and those it keeps (`cp target/release/`). */
const binariesOf = (stage) => ({
  built: [...new Set([...stage.matchAll(/-p ([a-z][a-z0-9-]*)/g)].map((m) => m[1]))].sort(),
  kept: new Set([...stage.matchAll(/target\/release\/([a-z][a-z0-9-]*)/g)].map((m) => m[1])),
});

/** Each Rust service's Dockerfile: its stages by name, and the binaries its runtime stage copies from its builder and from its supervisor stage. */
const images = readdirSync(ROOT)
  .map((app) => `${app}/Dockerfile`)
  .filter((path) => existsSync(join(ROOT, path)))
  .map((path) => ({ path, lines: readFileSync(join(ROOT, path), 'utf8').split('\n') }))
  .filter(({ lines }) => lines.some((l) => TOOLCHAIN.test(l)))
  .map(({ path, lines }) => {
    const stages = stagesOf(lines);
    const runtime = stages[stages.length - 1];
    const named = new Map(stages.filter((s) => s !== runtime && s.name).map((s) => [s.name, s]));
    if ([...SHARED, 'builder'].includes(runtime.name)) fail(`${path}: its last stage is ${runtime.name}, and not a runtime stage`);
    for (const name of [...SHARED, 'builder']) if (!named.has(name)) fail(`${path} has no ${name} stage`);
    const rust = stages.find((s) => TOOLCHAIN.test(s.from));
    if (rust.name !== 'chef') fail(`${path}: the stage FROM the Rust builders' toolchain is ${rust.name ?? 'unnamed'}, not chef`);
    const copiedFrom = (stage) => [...runtime.text.matchAll(new RegExp(`^COPY --from=${stage} \\/([a-z][a-z0-9-]*) `, 'gm'))].map((m) => m[1]);
    const copied = copiedFrom('builder');
    const builder = named.get('builder')?.text ?? '';
    const { built, kept } = binariesOf(builder);
    return { path, named, copied, builder, built, kept, supervised: copiedFrom('supervisor') };
  });

if (images.length === 0) fail("no <service>/Dockerfile has a stage FROM the Rust builders' toolchain");

// 1. The shared stages.
const [first, ...rest] = images;
for (const name of SHARED) {
  for (const image of rest) {
    if (first.named.get(name)?.text !== image.named.get(name)?.text) fail(`${image.path}'s ${name} stage differs from ${first.path}'s; every Rust image shares it`);
  }
}

// 1, the supervisor: the one binary its stage builds and keeps is the one each image copies out of it.
if (first) {
  const { built, kept } = binariesOf(first.named.get('supervisor')?.text ?? '');
  if (built.length !== 1 || kept.size !== 1 || built[0] !== [...kept][0]) fail(`the supervisor stage builds ${built.join(' and ') || 'nothing'} and keeps ${[...kept].join(' and ') || 'nothing'}: it builds and keeps one binary, the supervisor`);
  for (const image of images) {
    if (image.supervised.length !== 1 || !built.includes(image.supervised[0])) fail(`${image.path} copies ${image.supervised.join(' and ') || 'nothing'} from the supervisor stage, which builds ${built.join(' and ') || 'nothing'}: every Rust image copies the one binary it builds`);
  }
}

// 2 and 3. The images whose builders build the same binaries, and what each builder builds.
const byBinaries = new Map();
for (const image of images) byBinaries.set(image.built.join(' '), [...(byBinaries.get(image.built.join(' ')) ?? []), image]);
for (const [binaries, sharing] of byBinaries) {
  const [one, ...others] = sharing;
  for (const image of others) {
    if (image.builder !== one.builder) fail(`${image.path}'s builder differs from ${one.path}'s, and both build ${binaries || 'nothing'}: images whose builders build the same binaries share one builder`);
  }
  const paths = sharing.map((i) => i.path).join(' and ');
  const copy = sharing.length === 1 ? 'copies' : 'copy';
  const wanted = new Set(sharing.flatMap((i) => i.copied));
  for (const binary of wanted) {
    if (!one.built.includes(binary)) fail(`${paths} ${copy} ${binary} from the builder, and its builder does not build it (-p ${binary})`);
    if (!one.kept.has(binary)) fail(`${paths} ${copy} ${binary} from the builder, and its builder does not keep it (cp target/release/${binary})`);
  }
  for (const binary of new Set([...one.built, ...one.kept])) {
    if (!wanted.has(binary)) fail(`the builder of ${paths} builds ${binary}, and none of them copies it`);
  }
}

// 4. The planner copies every member.
if (first) {
  const planner = first.named.get('planner')?.text ?? '';
  const workspace = readFileSync(join(ROOT, WORKSPACE, 'Cargo.toml'), 'utf8');
  // A member is named from the workspace's root; the planner copies it from the repository's.
  const members = [...(workspace.match(/^members = \[([^\]]*)\]/m)?.[1] ?? '').matchAll(/"([^"]+)"/g)].map((m) => posix.normalize(posix.join(WORKSPACE, m[1])));
  if (members.length === 0) fail(`${WORKSPACE}/Cargo.toml names no workspace members: the check has lost what it reads`);
  const copies = (source) => new RegExp(`^COPY (?:\\S+ )*${source.replaceAll('/', '\\/')} `, 'm').test(planner);
  for (const member of members) {
    if (!copies(`${member}/Cargo.toml`)) fail(`the planner stage does not copy ${member}/Cargo.toml, a member of the workspace`);
    if (!copies(`${member}/src`)) fail(`the planner stage does not copy ${member}/src, a member of the workspace`);
  }
}

if (failures.length > 0) {
  console.error(`❌ lint:rust-images — ${failures.length} problem(s):`);
  for (const f of failures) console.error(`   ${f}`);
  process.exit(1);
}
const builders = [...byBinaries.values()].map((sharing) => `${sharing.map((i) => i.path).join(' and ')} ${sharing.length === 1 ? 'builds' : 'build'} ${[...new Set(sharing.flatMap((i) => i.copied))].join(' and ')}`);
console.log(`✅ lint:rust-images — ${images.map((i) => i.path).join(' and ')} share ${SHARED.join(', ')}; ${builders.join('; ')}`);

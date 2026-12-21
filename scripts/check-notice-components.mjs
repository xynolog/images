#!/usr/bin/env node
/**
 * Every service image's NOTICE credits exactly the third-party components its
 * runtime stage ships — no fewer, no more.
 *
 * A NOTICE's component list restates, by hand, what the Dockerfile puts in the
 * image, and nothing kept the two in step. Both directions had drifted:
 * `tini` was installed by all eight service images and credited by none, and
 * the gateway's NOTICE kept crediting Git after the image stopped installing
 * it. Attribution that omits a shipped component is a licence obligation
 * unmet; attribution of one that is absent misdescribes the image.
 *
 * What an image ships is read from its Dockerfile's LAST stage — earlier
 * stages build and are discarded — and from the last stage of the Dockerfile
 * that one is FROM, where it is FROM an image of our own, built once
 * (scripts/image_arguments.py says which, from ci-images.json):
 *
 *   - the upstream image under them: `node:<tag>-alpine` ships Node.js and
 *     Alpine Linux;
 *   - every package named by `apk add`;
 *   - every binary copied out of another image, `COPY --from=<stage>` where the
 *     stage is an upstream image and nothing else;
 *   - what a stage of the Dockerfile fetches, by a `fetch.sh` it runs, and the
 *     last stage copies from it (`COPY --from=<stage>`), named for that stage:
 *     the Smelter's `pdfium` stage fetches PDFium (smelter/pdfium/fetch.sh).
 *     A `--from` naming any other build stage is not a component.
 *
 * What a NOTICE credits is its two-space-indented `<name> - <licence>` lines.
 * Names match on their first word, case-insensitively, with a `.js` suffix
 * dropped: `Node.js` is `node`, `Typst (typesetting compiler, …)` is `typst`.
 */
import { execFileSync } from 'child_process';
import { existsSync, readdirSync, readFileSync } from 'fs';
import { join, dirname } from 'path';
import { fileURLToPath } from 'url';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');
const IMAGES = ROOT;

const key = (name) => name.trim().toLowerCase().split(/[\s(]/)[0].replace(/\.js$/, '');

/** A Dockerfile's stages, each its text after FROM, in one line for each command. */
const stagesOf = (path) => readFileSync(join(ROOT, path), 'utf-8').replace(/\\\r?\n/g, ' ').split(/^FROM\s+/m).slice(1);

/** The names an upstream image is credited under: its own, and Alpine's where it is built on Alpine. */
function creditedAs(image) {
  const [repo, tag = ''] = image.split(':');
  const name = key(repo.split('/').pop());
  return tag.includes('alpine') ? [name, 'alpine'] : [name];
}

function shipped(service) {
  const { installs, base, stages: upstream } = JSON.parse(
    execFileSync('python3', ['-B', join(ROOT, 'scripts/image_arguments.py'), 'recipe', service], { encoding: 'utf-8', stdio: ['ignore', 'pipe', 'inherit'] }),
  );
  const out = new Set(creditedAs(base));
  for (const dockerfile of installs) {
    const stages = stagesOf(dockerfile);
    const last = stages[stages.length - 1];
    const fetching = new Set(stages.flatMap((stage) => {
      const name = /^\S+\s+AS\s+([a-z][a-z0-9-]*)\s*$/m.exec(stage)?.[1];
      return name && /^RUN\b.*\bfetch\.sh\b/m.test(stage) ? [name] : [];
    }));

    for (const [, args] of last.matchAll(/\bapk\s+add\b([^&;\n]*)/g)) {
      const tokens = args.trim().split(/\s+/).filter(Boolean);
      for (let i = 0; i < tokens.length; i++) {
        if (tokens[i] === '--virtual' || tokens[i] === '-t') { i++; continue; }
        if (!tokens[i].startsWith('-')) out.add(key(tokens[i].split('=')[0]));
      }
    }

    for (const [, ref] of last.matchAll(/\bCOPY\s+--from=(\S+)/g)) {
      if (fetching.has(ref)) out.add(key(ref));
      if (ref in upstream) for (const name of creditedAs(upstream[ref])) out.add(name);
      if (ref.includes('/') || ref.includes(':')) for (const name of creditedAs(ref)) out.add(name);
    }
  }
  return out;
}

function credited(notice) {
  const out = new Set();
  for (const [, name] of notice.matchAll(/^ {2}(\S[^\n]*?) - [^\n]*License/gm)) out.add(key(name));
  return out;
}

const problems = [];
let checked = 0;
for (const image of readdirSync(IMAGES).sort()) {
  const dockerfile = join(IMAGES, image, 'Dockerfile');
  const notice = join(IMAGES, image, 'NOTICE');
  if (!existsSync(dockerfile) || !existsSync(notice)) continue;

  const ships = shipped(image);
  const credits = credited(readFileSync(notice, 'utf-8'));
  if (credits.size === 0) {
    problems.push(`${image}: could not read any component from its NOTICE`);
    continue;
  }
  checked++;
  for (const c of ships) if (!credits.has(c)) problems.push(`${image}/NOTICE does not credit "${c}", which the image ships`);
  for (const c of credits) if (!ships.has(c)) problems.push(`${image}/NOTICE credits "${c}", which the image does not ship`);

}

if (checked === 0) {
  console.error('✗ lint:notice — no <service>/ has both a Dockerfile and a NOTICE. Silence is not agreement.');
  process.exit(1);
}
if (problems.length > 0) {
  console.error('✗ lint:notice — a NOTICE disagrees with what its image ships:');
  for (const p of problems) console.error(`    ${p}`);
  console.error("  Credit what the last stages of the Dockerfile, and of the one it is FROM, install, and nothing else.");
  process.exit(1);
}
console.log(`✓ lint:notice — ${checked} service images credit exactly what they ship`);

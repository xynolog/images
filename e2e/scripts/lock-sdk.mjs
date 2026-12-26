/**
 * Write package-lock.json for the SDK's packages in .sdk/, where
 * scripts/stage-sdk.py lays them. `make lock-e2e` runs it, and `make check-e2e`
 * fails when the committed lock is not what it writes.
 *
 * The lock states nothing of which SDK commit the packages are from: no version
 * and no checksum of them, and not what they require of one another. So it
 * changes only when what they require of other packages does. A checksum would
 * do harm. `npm ci` looks for it in its cache before it opens the file, so once
 * the SDK's pin moved it would install the packages of the pin before, and
 * report no error. The bundle is verified against the pin before its packages
 * are laid in .sdk/.
 *
 * npm reads what a locked package requires from the lock, never again from its
 * file. So the SDK's entries are taken out first, and npm reads the files to
 * write them.
 */
import { execFileSync } from 'node:child_process';
import { readFileSync, writeFileSync } from 'node:fs';

const LOCK = 'package-lock.json';

/** Change the lock's packages, given with the paths of those that are the SDK's. */
function changeLock(change) {
  const lock = JSON.parse(readFileSync(LOCK, 'utf8'));
  const { packages } = lock;
  change(
    packages,
    Object.keys(packages).filter((path) =>
      path.startsWith('node_modules/@xynolog/'),
    ),
  );
  writeFileSync(LOCK, `${JSON.stringify(lock, null, 2)}\n`);
}

changeLock((packages, sdk) => {
  for (const path of sdk) delete packages[path];
});

execFileSync(
  'npm',
  [
    'install',
    '--package-lock-only',
    '--ignore-scripts',
    '--no-audit',
    '--no-fund',
  ],
  { stdio: 'inherit' },
);

changeLock((packages, sdk) => {
  for (const path of sdk) {
    const locked = packages[path];
    delete locked.version;
    delete locked.integrity;
    for (const required of Object.keys(locked.dependencies ?? {}))
      if (required.startsWith('@xynolog/'))
        delete locked.dependencies[required];
  }
});

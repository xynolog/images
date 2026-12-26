/**
 * Playwright's `test`, with what a spec of a booted stack needs:
 *
 * - `client`, signed in and disposed when the test is over;
 * - `otherClient`, a second sign-in of the same person. What it reads comes
 *   from the knowledge base, never from what `client` holds, and what `client`
 *   hears of its doing came over the wire;
 * - the spans of the stack's services, attached to the report of a test that
 *   fails (`docs/jaeger.md`).
 */

import { test as base } from '@playwright/test';
import type { XynologClient } from '@xynolog/sdk';
import { attachJaegerEvidence } from './jaeger';
import { signInSession } from './sdk-session';

export { expect } from '@playwright/test';

async function signedIn(
  use: (client: XynologClient) => Promise<void>,
): Promise<void> {
  const opened = await signInSession();
  await use(opened.session.client);
  opened.dispose();
}

export const test = base.extend<{
  client: XynologClient;
  otherClient: XynologClient;
  jaegerEvidence: void;
}>({
  client: async ({}, use) => signedIn(use),
  otherClient: async ({}, use) => signedIn(use),
  jaegerEvidence: [
    async ({}, use, testInfo) => {
      const startedAtMs = Date.now();
      await use();
      await attachJaegerEvidence(testInfo, startedAtMs);
    },
    { auto: true },
  ],
});

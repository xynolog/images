import type { SupportedMediaType } from '@xynolog/core';
import type { ResourceId, XynologClient } from '@xynolog/sdk';
import { PHOTOSYNTHESIS, uploadCopy } from '../fixtures/documents';
import { expectGeneratedAt } from '../fixtures/generated';
import { doneBy } from '../fixtures/jobs';
import { test, expect } from '../fixtures/test';

/**
 * The output format of a generation decides what the worker writes — and where.
 *
 * Specs 09 and 16 exercise the two generate flows themselves, but always at
 * the default (`text/markdown`), so nothing in them proves that choosing a
 * different format changes the artifact. This file covers the other two.
 *
 * Two seams, neither reachable from unit tests:
 *
 *   1. **text/plain** — the format reaches the worker and the
 *      descriptor names it. A defect here is silent: markdown rendered as
 *      plain text still reads fine, so only the descriptor catches it.
 *   2. **application/pdf** — the worker's Typst compile-and-repair loop runs
 *      for real. This is the only place in the suite that exercises it.
 *
 * PDF is in the DEFAULT tier by choice, not `@slow`: a two-page compile
 * finishes well inside the generation budget against a live stack. If it
 * ever starts crowding the budget, the fix is
 * to tag it `@slow` — not to widen the timeout.
 */

/** Generates a resource in `outputMediaType` at `storagePath`, and gives its id. */
async function generate(
  client: XynologClient,
  storagePath: string,
  outputMediaType: SupportedMediaType,
): Promise<ResourceId> {
  const source = await uploadCopy(client, PHOTOSYNTHESIS);
  const context = await client.gather.resource(source);
  const { resourceId } = doneBy(
    await client.yield.delegate({
      context,
      title: 'e2e-spec-26',
      storageUri: `file://${storagePath}`,
      outputMediaType,
    }),
  );
  return resourceId;
}

test.describe('generate output format', () => {
  test(
    'text/plain yields a text/plain resource at the path given',
    { tag: ['@model'] },
    async ({ client, otherClient }) => {
      test.setTimeout(180_000);

      const storagePath = `generated/e2e-26-${Date.now()}.txt`;
      const made = await generate(client, storagePath, 'text/plain');
      await expectGeneratedAt(otherClient, made, storagePath, 'text/plain');
    },
  );

  test(
    'application/pdf yields a PDF resource at the path given',
    { tag: ['@model'] },
    async ({ client, otherClient }) => {
      // Longer than the plain text's budget: this waits on a Typst compile
      // (and, if the first pass does not compile, the worker's repair
      // round-trip) on top of the inference call.
      test.setTimeout(240_000);

      const storagePath = `generated/e2e-26-${Date.now()}.pdf`;
      const made = await generate(client, storagePath, 'application/pdf');
      await expectGeneratedAt(
        otherClient,
        made,
        storagePath,
        'application/pdf',
      );

      const { data } = await otherClient.browse.resourceRepresentation(made);
      expect(
        Buffer.from(data).subarray(0, 5).toString('latin1'),
        'the bytes are a PDF, not the markup it is compiled from',
      ).toBe('%PDF-');
    },
  );
});

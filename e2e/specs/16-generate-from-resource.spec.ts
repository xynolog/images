import { getBodySource, getTargetSelector } from '@xynolog/core';
import type { GatheredContext } from '@xynolog/sdk';
import { QUANTUM_COMPUTING, uploadCopy } from '../fixtures/documents';
import { expectGeneratedAt } from '../fixtures/generated';
import { doneBy } from '../fixtures/jobs';
import { test, expect } from '../fixtures/test';

/**
 * Smoke test: the required end-to-end coverage of the resource-generate flow,
 * through the real bus.
 *
 * Flow:
 *   `gather.resource`, with an entity type excluded from recall
 *     → real `gather:resource-requested`→`-complete` round-trip
 *     → `yield.delegate` (resource focus) runs the `yield` job
 *     → new derived resource, which the source links to.
 *
 * Covers the seams unit tests can't reach: the real vector index behind the
 * recall, the real bus request/reply gather, and the cold delegation's job
 * lifecycle. The generation is a real LLM round-trip — hence the long timeout.
 */

/** Of the default vocabulary, and what one of the copies below is tagged with. */
const EXCLUDED = 'Event';

/** The resources a context recalls as similar to its focus. */
const recalledIn = ({ semanticContext }: GatheredContext) =>
  semanticContext?.similar.map(({ resourceId }) => resourceId);

test.describe('generate from resource', () => {
  test('a gather leaves out an excluded entity type, and the generation yields a derived resource', async ({
    client,
    otherClient,
  }) => {
    test.setTimeout(180_000);
    const runId = Date.now();

    // Three copies of one text, which names this run. Nothing is more similar
    // to a text than the same text, so the source recalls the other two before
    // the copies earlier runs left, whatever the embedding model.
    const text = {
      ...QUANTUM_COMPUTING,
      bytes: Buffer.concat([
        QUANTUM_COMPUTING.bytes,
        Buffer.from(`\nThis copy was made in run ${runId}.\n`, 'utf-8'),
      ]),
    };
    const source = await uploadCopy(client, text);
    const plain = await uploadCopy(client, text);
    const tagged = await uploadCopy(client, text, [EXCLUDED]);

    // Both are recalled before anything is excluded: the Smelter has indexed
    // them, so the one missing below is missing because it was excluded.
    await expect
      .poll(async () => recalledIn(await client.gather.resource(source)), {
        timeout: 60_000,
      })
      .toEqual(expect.arrayContaining([plain, tagged]));

    // ── Exclude an entity type from recall ─────────────────────────────
    const context = await client.gather.resource(source, {
      excludeEntityTypes: [EXCLUDED],
    });
    const recalled = recalledIn(context);
    expect(recalled, 'a resource of no excluded type').toContain(plain);
    expect(recalled, 'a resource of an excluded type').not.toContain(tagged);
    expect(
      context.semanticContext?.excludedEntityTypes,
      'the context says what was left out of it',
    ).toEqual([EXCLUDED]);

    // ── Generate from it ───────────────────────────────────────────────
    const storagePath = `generated/e2e-16-${runId}.md`;
    const made = doneBy(
      await client.yield.delegate({
        context,
        title: `e2e-spec-16-${runId}`,
        storageUri: `file://${storagePath}`,
      }),
    );
    await expectGeneratedAt(
      otherClient,
      made.resourceId,
      storagePath,
      'text/markdown',
    );

    // ── The provenance the worker records ──────────────────────────────
    // One link, from the source as a whole to what was made from it.
    const annotations = await otherClient.browse.annotations(source).fresh();
    expect(
      annotations.map(({ motivation, target, body }) => ({
        motivation,
        selector: getTargetSelector(target),
        linkedTo: getBodySource(body),
      })),
    ).toEqual([
      {
        motivation: 'linking',
        selector: undefined,
        linkedTo: made.resourceId,
      },
    ]);
  });
});

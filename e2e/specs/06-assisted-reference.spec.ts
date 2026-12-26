import { getEntityTypes } from '@xynolog/core';
import type { Annotation } from '@xynolog/core';
import { PHOTOSYNTHESIS, uploadCopy } from '../fixtures/documents';
import { doneBy } from '../fixtures/jobs';
import { show } from '../fixtures/live-query';
import { test, expect } from '../fixtures/test';

/**
 * Smoke test: delegated linking finds the references of a text **and they are
 * actually persisted.**
 *
 * The production chain is:
 *
 *   `client.mark.delegate(...)`
 *     → bus `job:create` (jobType="mark", params.motivation="linking" + params.entityTypes)
 *     → bus `job:created` (jobId)
 *     → worker entity-extraction → `mark:added` per entity
 *     → the resource's scope → an open query of its annotations is refreshed
 *     → `job:complete`, on which the delegation resolves.
 *
 * Why the annotations, and not only the job's word: a job completes for a
 * worker that silently drops every extracted entity (JSON parse failure →
 * `return []`). This spec is the system-level guard (structured output from
 * the model, and an unreadable extraction failing the job instead of returning
 * `[]`); the deterministic one is the Worker service's own: its
 * `parser-cases` table (protocol/specs/src/worker) and the conformance suite's cases.
 *
 * Entity-type choice: **Concept**. The document is Concept-dense, so the
 * extraction reliably yields references; Person/Location would legitimately
 * return zero on it and make the outcome flaky.
 */

const idsOf = (annotations: Annotation[] | undefined) =>
  annotations?.map(({ id }) => id).sort();

test.describe('delegated reference detection', () => {
  test('references of the entity type asked for are persisted, and reach an open query', async ({
    client,
    otherClient,
  }) => {
    test.setTimeout(120_000); // includes a real LLM entity-extraction round-trip

    const resourceId = await uploadCopy(client, PHOTOSYNTHESIS);
    const shown = show(client.browse.annotations(resourceId));
    await expect.poll(shown).toEqual([]);

    doneBy(
      await client.mark.delegate(resourceId, {
        motivation: 'linking',
        entityTypes: ['Concept'],
      }),
    );

    const stored = await otherClient.browse.annotations(resourceId).fresh();
    expect(stored.length, 'the job persisted references').toBeGreaterThan(0);
    for (const annotation of stored) {
      expect(annotation.motivation).toBe('linking');
      expect(getEntityTypes(annotation)).toEqual(['Concept']);
    }

    // The query that was open all along was refreshed by the job's events.
    await expect.poll(() => idsOf(shown())).toEqual(idsOf(stored));
  });
});

import { getBodySource } from '@xynolog/core';
import { PHOTOSYNTHESIS, uploadCopy } from '../fixtures/documents';
import { expectGeneratedAt } from '../fixtures/generated';
import { doneBy } from '../fixtures/jobs';
import { test, expect } from '../fixtures/test';

/**
 * Smoke test: the generate-from-unresolved-reference flow runs end-to-end
 * through the worker pool, makes a resource, and resolves the reference to it.
 *
 * The production chain is:
 *
 *   `client.gather.annotation(...)` → the reference's context
 *     → `client.yield.delegate(params)` (the job's resource derived from the context's focus)
 *     → bus `job:create` (with jobType="yield")
 *     → bus `job:created` (jobId)
 *     → worker claims job, calls inference, uploads result via
 *       `client.yield.resource(...)` (multipart POST /resources), which names
 *       the reference
 *     → the Archivist records the new resource, and the reference's new body
 *     → bus `job:complete` (with `result.resourceId`)
 *
 * Why we wait for completion (not just dispatch): the load-bearing failure
 * modes of a generation are downstream of dispatch — at upload time, when the
 * worker calls `client.yield.resource(...)`. A dispatch-only assertion misses
 * the failure where dispatch succeeds but the worker's upload path is broken.
 * A job that fails for good rejects the delegation, with the job's own error.
 *
 * Cost: this test is slow because it waits for a real LLM round-trip plus an
 * upload. If the knowledge base's inference provider is unreachable or slow,
 * this test will time out — but that's a real environmental break, not a
 * flake.
 */

/** What the reference quotes. The document has it once. */
const QUOTED = 'Calvin cycle';

test.describe('generate from unresolved reference', () => {
  test('the generation makes a resource at the path given, and the reference links to it', async ({
    client,
    otherClient,
  }) => {
    test.setTimeout(120_000);

    // ── A reference that links to nothing yet ──────────────────────────
    const resourceId = await uploadCopy(client, PHOTOSYNTHESIS);
    const start = PHOTOSYNTHESIS.bytes.toString('utf-8').indexOf(QUOTED);
    const { annotationId } = await client.mark.annotation({
      motivation: 'linking',
      target: {
        type: 'SpecificResource',
        source: resourceId,
        selector: [
          { type: 'TextPositionSelector', start, end: start + QUOTED.length },
          { type: 'TextQuoteSelector', exact: QUOTED },
        ],
      },
      body: [{ type: 'TextualBody', value: 'Concept', purpose: 'tagging' }],
    });

    // ── Its context, and a generation from it ──────────────────────────
    const { response: context } = await client.gather.annotation(
      resourceId,
      annotationId,
    );
    const runId = Date.now();
    const storagePath = `generated/e2e-09-${runId}.md`;
    const made = doneBy(
      await client.yield.delegate({
        context,
        title: `e2e-spec-09-${runId}`,
        storageUri: `file://${storagePath}`,
      }),
    );

    await expectGeneratedAt(
      otherClient,
      made.resourceId,
      storagePath,
      'text/markdown',
    );

    // The upload names the reference, and the Archivist records the
    // reference's link before it answers the upload. So by the time the job is
    // complete there is nothing left to wait for.
    const reference = await otherClient.browse
      .annotation(resourceId, annotationId)
      .fresh();
    expect(
      getBodySource(reference.body),
      'the reference links to what was generated from it',
    ).toBe(made.resourceId);
  });
});

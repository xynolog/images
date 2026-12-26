import {
  dispatcherMessagesRefusalsTagSchemaNotRegistered,
  getTagCategory,
  getTagSchemaId,
} from '@xynolog/core';
import type { TagSchema } from '@xynolog/sdk';
import { QUANTUM_COMPUTING, uploadCopy } from '../fixtures/documents';
import { doneBy } from '../fixtures/jobs';
import { show } from '../fixtures/live-query';
import { test, expect } from '../fixtures/test';

/**
 * Smoke test: the Frame flow's tag-schema runtime registry surface
 * end-to-end. The architecture it exercises: schemas are per-KB
 * runtime-registered (no build-time `TAG_SCHEMAS` constant); the
 * Dispatcher resolves a tagging job's `schemaId` against the projection at
 * job-creation time and embeds the full `TagSchema` in the worker's params.
 *
 * Four things are exercised end-to-end:
 *
 * 1. **Projection visibility.** `client.frame.addTagSchema(SCHEMA)`
 *    emits `frame:add-tag-schema`; the Archivist's Stower persists a
 *    `frame:tag-schema-added` domain event in the vocabulary's stream. After
 *    that, the schema must appear in `client.browse.tagSchemas()` — proves the
 *    Archivist wrote `tagschemas.json` and the projection
 *    reader serves it back.
 *
 * 2. **Broadcast.** The Stower broadcasts the event (a bridged channel — see
 *    `@xynolog/core/src/bridged-channels.ts`), and another session's open
 *    `browse.tagSchemas()` query is refreshed on receipt, and says the new
 *    schema without being asked again.
 *
 * 3. **Dispatcher rejects unregistered schema.** `mark.delegate` with a
 *    `schemaId` not in the projection must reject synchronously. The
 *    dispatcher does the schema
 *    lookup and the worker has no build-time fallback, so an
 *    unknown schemaId is a synchronous-at-job-creation error rather
 *    than a worker-time "Invalid tag schema".
 *
 * 4. **Tagging applies.** `mark.delegate(rid, { motivation: 'tagging',
 *    schemaId, categories })` against a registered schema runs the LLM tagging
 *    pass; the resulting annotations carry the canonical two-body
 *    shape — a `purpose: 'classifying'` `TextualBody` identifying the
 *    schema id, plus a `purpose: 'tagging'` `TextualBody` carrying
 *    the chosen category. Asserting both bodies is the load-bearing
 *    check that the dispatcher correctly resolved `schemaId` →
 *    `TagSchema` and that the worker used the embedded schema.
 *
 * What a failure means:
 *
 * - **Materialization** — the projection file isn't being
 *   written, so `browse.tagSchemas()` doesn't surface the registration.
 *   The Archivist's system projections would be the culprit.
 * - **Bridge** — the other session's query never says the schema even though
 *   a fresh read does. Means `'frame:tag-schema-added'` is missing from
 *   `BRIDGED_CHANNELS` or the gateway isn't fanning the event
 *   to SSE subscribers.
 * - **Dispatcher fallback** — `mark.delegate` against an
 *   unknown schemaId silently succeeds. Means the dispatcher is
 *   either consulting a stale build-time registry or the projection
 *   lookup is hiding errors.
 * - **Worker schema-embedding** — annotations arrive but
 *   without the `classifying` body, or with the wrong schemaId in
 *   that body. Means the dispatcher isn't embedding the resolved
 *   `TagSchema` in `TagDetectionParams`, or the processor isn't
 *   reading `params.schema.id` (the schema the dispatcher embedded).
 *
 * The schema's id carries a per-run timestamp: a schema equal to the one
 * registered under its id changes nothing, and nothing is broadcast. The
 * schema is left registered after the test; it's harmless to keep around.
 *
 * Slow because the tagging waits for a real LLM round-trip. Budget: 120s
 * (matches spec 09's generation-from-reference budget). If the knowledge
 * base's inference provider is unreachable or slow, the test will time
 * out — that's an environmental break, not a flake.
 */

const E2E_TAG_SCHEMA: TagSchema = {
  id: `e2e-test-schema-${Date.now()}`,
  name: 'E2E Test Schema',
  description:
    'Schema registered + applied by the e2e suite to exercise the runtime registration round-trip. Categories chosen to match the content of its "Quantum Computing Primer" so the LLM has something to tag.',
  domain: 'test',
  tags: [
    {
      name: 'Concept',
      description: 'A core theoretical idea introduced or defined in the text.',
      examples: [
        'a qubit is the quantum analogue of a bit',
        'superposition allows multiple states until measured',
        'entanglement links the joint state of two qubits',
      ],
    },
    {
      name: 'Mechanism',
      description:
        'A described physical process, operation, or measurement procedure.',
      examples: [
        'measurement collapses the qubit to a basis state',
        'operations on one entangled qubit affect the others',
      ],
    },
  ],
};

const CATEGORIES = E2E_TAG_SCHEMA.tags.map(({ name }) => name);

test.describe('frame tag-schema registry + tagging round-trip', () => {
  test(
    'register schema, observe bridged broadcast, reject unknown schemaId, apply via mark.delegate, verify annotation body shape',
    { tag: ['@model'] },
    async ({ client, otherClient }) => {
      test.setTimeout(120_000);

      // Answered before the registration, so what it says after that it was
      // told of.
      const registered = show(otherClient.browse.tagSchemas());
      await expect.poll(registered).toBeDefined();

      // ── Projection visibility ───────────────────────────────────────
      await client.frame.addTagSchema(E2E_TAG_SCHEMA);
      expect(await client.browse.tagSchemas().fresh()).toContainEqual(
        E2E_TAG_SCHEMA,
      );

      // ── Broadcast ───────────────────────────────────────────────────
      await expect.poll(registered).toContainEqual(E2E_TAG_SCHEMA);

      // ── The dispatcher rejects an unknown schemaId ──────────────────
      //
      // The contract: the dispatcher resolves schemaId → TagSchema at
      // job-creation time, so an unknown id surfaces as a synchronous
      // BusRequestError (job:create-failed) rather than a worker-time
      // "Invalid tag schema" exception.
      const resourceId = await uploadCopy(client, QUANTUM_COMPUTING);
      const schemaId = 'definitely-not-registered-schema-id';
      await expect(
        client.mark.delegate(resourceId, {
          motivation: 'tagging',
          schemaId,
          categories: CATEGORIES,
        }),
      ).rejects.toThrow(
        dispatcherMessagesRefusalsTagSchemaNotRegistered({ schemaId }),
      );

      // ── Real tagging round-trip ─────────────────────────────────────
      doneBy(
        await client.mark.delegate(resourceId, {
          motivation: 'tagging',
          schemaId: E2E_TAG_SCHEMA.id,
          categories: CATEGORIES,
        }),
      );

      // The dispatcher embeds the full TagSchema in TagDetectionParams,
      // and the processor stamps `params.schema.id` into the
      // classifying body — so the value here is load-bearing proof
      // that the worker pipeline used the embedded schema.
      const stored = await otherClient.browse.annotations(resourceId).fresh();
      expect(stored.length, 'the job persisted tags').toBeGreaterThan(0);
      for (const annotation of stored) {
        expect(annotation.motivation).toBe('tagging');
        expect(getTagSchemaId(annotation)).toBe(E2E_TAG_SCHEMA.id);
        expect(CATEGORIES).toContain(getTagCategory(annotation));
      }
    },
  );
});

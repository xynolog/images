import { show } from '../fixtures/live-query';
import { test, expect } from '../fixtures/test';

/**
 * Smoke test: the Frame flow's entity-type vocabulary surface end-to-end.
 *
 * Two things are exercised:
 *
 * 1. **Server bootstrap.** On startup the Archivist
 *    seeds the KB's vocabulary with the default entity types, recording
 *    each one the vocabulary lacks. After that runs, `browse.entityTypes()`
 *    must return all defaults.
 *
 * 2. **Live add round-trip.** One session's
 *    `client.frame.addEntityType(...)` emits `frame:add-entity-type`
 *    over the wire. The Archivist's Stower handles it and broadcasts
 *    `frame:entity-type-added` (a bridged channel — see
 *    `@xynolog/core/src/bridged-channels.ts`); another session's open
 *    `browse.entityTypes()` query is refreshed on receipt, and says the new
 *    type without being asked again.
 *
 * What a failure means:
 *
 * - Bootstrap: a default type missing, or none at all → bootstrap didn't
 *   fire / didn't reach the materialized view.
 * - Bridge: the new type never appears → `frame:entity-type-added` isn't
 *   reaching the other session.
 * - SDK: `addEntityType` rejects → the Archivist refused the command, or never
 *   answered it.
 *
 * The added type carries a per-test timestamp suffix so reruns don't
 * collide. The test does not clean up after itself — entity types are
 * additive and harmless to leave behind in a long-running KB.
 */

// The 9 defaults: Protocol's specs/src/archivist/default-entity-types.json.
const DEFAULT_ENTITY_TYPES = [
  'Person',
  'Organization',
  'Location',
  'Event',
  'Concept',
  'Product',
  'Technology',
  'Date',
  'Author',
];

test.describe('frame entity-type vocabulary', () => {
  test('the bootstrap-seeded defaults are there, and a type one session adds reaches another’s open query', async ({
    client,
    otherClient,
  }) => {
    const vocabulary = show(client.browse.entityTypes());
    await expect
      .poll(vocabulary)
      .toEqual(expect.arrayContaining(DEFAULT_ENTITY_TYPES));

    const added = `E2E-${Date.now()}`;
    await otherClient.frame.addEntityType(added);
    await expect.poll(vocabulary).toContain(added);
  });
});

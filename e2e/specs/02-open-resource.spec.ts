import { PHOTOSYNTHESIS, uploadCopy } from '../fixtures/documents';
import { show } from '../fixtures/live-query';
import { test, expect } from '../fixtures/test';

/**
 * Smoke test: opening a resource. Its descriptor, its content, its annotations
 * and the entity types are asked for together, over one session, and each is
 * answered.
 *
 * Regression target: an answer lost to the stream. Observing a resource's live
 * queries takes on the resource's scope, so the stream is handed over to a new
 * connection while those same queries wait for their answers. When answers
 * fell into that gap, the entity types stayed missing from an open resource,
 * with no error anywhere. A query whose answer is lost is still `pending` here
 * at the end, and fails the test.
 */
test.describe('open resource', () => {
  test('its descriptor, content and annotations, and the entity types, are all answered', async ({
    client,
    otherClient,
  }) => {
    // The other session's upload, so this one has seen nothing of it.
    const resourceId = await uploadCopy(otherClient, PHOTOSYNTHESIS);

    const descriptor = show(client.browse.resource(resourceId));
    const annotations = show(client.browse.annotations(resourceId));
    const entityTypes = show(client.browse.entityTypes());

    await Promise.all([
      expect.poll(() => descriptor()?.['@id']).toBe(resourceId),
      expect(client.browse.resourceContent(resourceId)).resolves.toBe(
        PHOTOSYNTHESIS.bytes.toString('utf-8'),
      ),
      expect.poll(annotations).toEqual([]),
      expect.poll(entityTypes).toContain('Concept'),
    ]);
  });
});

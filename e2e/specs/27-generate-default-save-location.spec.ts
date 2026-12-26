import { folderOf, getStorageUri, proposeStoragePath } from '@xynolog/core';
import { PHOTOSYNTHESIS, uploadCopy } from '../fixtures/documents';
import { expectGeneratedAt } from '../fixtures/generated';
import { doneBy } from '../fixtures/jobs';
import { test, expect } from '../fixtures/test';

/**
 * A generation to the PROPOSED path lands there.
 *
 * Every other generation spec makes up a path of its own, in letters no
 * working tree could mind. An app does not: until a person types one, it
 * proposes `<source-folder>/<title-slug><ext>`, made by @xynolog/core's
 * `proposeStoragePath` from the title as the person wrote it. The worker has
 * no fallback for the Save location, so a proposal the knowledge base refuses
 * would fail every default-path generation in the product while every other
 * spec stayed green.
 *
 * The expected value is DERIVED from core's own proposeStoragePath/folderOf
 * against the source's real descriptor — restating the slug rule here would
 * be a mirror.
 */
test.describe('generate to the proposed save location', () => {
  test(
    'a title as a person writes one proposes a path, and the artifact lands at the proposal',
    { tag: ['@model'] },
    async ({ client, otherClient }) => {
      test.setTimeout(180_000);

      const source = await uploadCopy(client, PHOTOSYNTHESIS);
      const folder = folderOf(
        getStorageUri(await client.browse.resource(source).fresh()),
      );
      const title = `Où va l'énergie ? Notes & Queries, no. 27 (${Date.now()})`;
      const proposed = proposeStoragePath(folder, title, 'text/plain');

      const made = doneBy(
        await client.yield.delegate({
          context: await client.gather.resource(source),
          title,
          storageUri: `file://${proposed}`,
          outputMediaType: 'text/plain',
        }),
      );
      expect(made.resourceName, 'the title is kept as it was written').toBe(
        title,
      );
      await expectGeneratedAt(
        otherClient,
        made.resourceId,
        proposed,
        'text/plain',
      );
    },
  );
});

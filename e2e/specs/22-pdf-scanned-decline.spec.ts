import { settledText } from '../fixtures/anchored-text';
import { SCANNED_PDF, uploadCopy } from '../fixtures/documents';
import { test, expect } from '../fixtures/test';

/**
 * A scanned PDF whose text cannot be recognized declines cleanly.
 *
 * The worker reads a scanned page's pixels and
 * OCRs them rather than refusing outright. This spec pins the *other* outcome —
 * what happens when recognition genuinely comes up empty. Three things must
 * hold, and the third is the one that matters:
 *
 *   1. the job completes rather than failing — a scan we cannot read is not an
 *      error, nothing broke;
 *   2. it says why, by a code an app words for its reader, and never as a job
 *      that did its work and found nothing;
 *   3. **no annotations are created** — no garbage rects anchored to text the
 *      recognizer never actually read.
 *
 * The document is a full-page raster with no text operators, whose image is
 * dark bars rather than glyphs so recognition reliably finds nothing. Nothing
 * of it reaches a model: a job with nothing to read asks for no inference.
 *
 * **What this spec cannot prove, and where that is pinned instead.** It cannot
 * distinguish "OCR ran and recognized nothing" from "OCR never ran at all" —
 * both produce the identical `no-text-layer` decline. Nothing separating them
 * is in the answer, and widening the protocol to make a test easier would be
 * the wrong trade.
 *
 * A defect that sends every real scan down the second path — a reader that
 * cannot decode a JPEG-coded image, say — leaves this spec passing.
 *
 * "The engine actually ran" is pinned where it is observable, in the
 * Smelter's own tests (`smelter/extraction/tests/extraction.rs`): one asserts
 * the engine was handed a scan's image, alongside the ones asserting it is
 * not asked for a document that has none. Change either and this spec still
 * passes.
 *
 * NOT covered here, deliberately: a scan OCR *can* read. That is
 * `23-pdf-anchored-text.spec.ts`, whose document is drawn in a real typeface.
 */

test.describe('delegated detection on an unreadable scanned PDF', () => {
  test('completes with the reason it was declined, and creates no annotations', async ({
    client,
    otherClient,
  }) => {
    test.setTimeout(120_000);

    const resourceId = await uploadCopy(client, SCANNED_PDF);
    expect(await settledText(client, resourceId)).toMatchObject({
      kind: 'declined',
      declined: 'no-text-layer',
    });

    const { result } = await client.mark.delegate(resourceId, {
      motivation: 'commenting',
    });
    expect(result).toEqual({ declined: true, reason: 'no-text-layer' });

    // The point: nothing was invented from text the recognizer never read.
    expect(await otherClient.browse.annotations(resourceId).fresh()).toEqual(
      [],
    );
  });
});

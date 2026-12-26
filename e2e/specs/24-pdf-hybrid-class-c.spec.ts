import { getAnnotationExactText } from '@xynolog/core';
import { extractedText, selectorsOf } from '../fixtures/anchored-text';
import { HYBRID_PDF, uploadCopy } from '../fixtures/documents';
import { test, expect } from '../fixtures/test';

/**
 * A hybrid PDF — one typed page, one scanned — works through the live stack.
 *
 * Class C is the only extraction class where native text and OCR'd text share a
 * document, so it is the only one where the offset arithmetic has to be right:
 * OCR output is *appended* after the native text, and every native item must
 * keep pointing at the characters it pointed at before. Get the shift wrong and
 * every annotation on the typed page silently moves.
 *
 * **What is already pinned elsewhere.** The Smelter's own tests
 * (`smelter/extraction/tests/extraction.rs`) cover the assembly thoroughly
 * against a *played* recognizer — native and
 * OCR'd items coexisting, each still selecting its own text, `unreadPages`
 * reported in both directions. Mocking the engine is what lets those tests
 * assert recovered text at all, and that is the right place for it. What no unit
 * test reaches is the same document travelling the real path: smelted at ingest,
 * served, annotated. Every other PDF of this suite is class A (typed) or a
 * class B scan; none carries a hybrid.
 *
 * **Why nothing here asserts recognized text.** The document's second page is a
 * raster of dark bars, not rendered glyphs. A synthetic bitmap is not a typeface
 * and the recognizer misreads it (measured: 'SCANNED' -> 'SCHMNE' at confidence
 * 0), so a constant compared against OCR output would pin engine noise.
 * Page 2 lands on the gap-reporting branch instead — not a consolation prize:
 * it is the branch a real scan with one unreadable page takes, and asserting the
 * document still works *around* that gap is the point.
 */

/** On page 1; see the document's note in `fixtures/documents.ts`. */
const NATIVE_PHRASE = 'genuine text layer';

/**
 * Generously over page 1's text, whose baselines run from y=720 down to y=640
 * in PDF points.
 */
const RECT = { page: 1, x: 60, y: 622, width: 480, height: 110 };

test.describe('a hybrid PDF (typed page + scanned page)', () => {
  test('the scanned page is reported and nothing is invented from it, and the typed page is annotatable', async ({
    client,
    otherClient,
  }) => {
    test.setTimeout(120_000);

    const resourceId = await uploadCopy(client, HYBRID_PDF);
    const anchored = await extractedText(client, resourceId);

    // A gap in extraction is not a gap in the document: page 2 is named as a
    // page nothing was read from — "reported, not invented", the contract
    // `unreadPages` exists to keep — and the text is page 1's alone.
    expect(anchored.unreadPages).toEqual([2]);
    expect(new Set(anchored.items.map(({ page }) => page))).toEqual(
      new Set([1]),
    );

    const { annotationId } = await client.mark.annotation({
      motivation: 'highlighting',
      target: {
        type: 'SpecificResource',
        source: resourceId,
        selector: selectorsOf(anchored, RECT),
      },
    });

    // The payoff, and the class-C-specific part: the quote comes from the NATIVE
    // text layer of a document that also holds an OCR'd page. If appending had
    // shifted native offsets, this quote would be wrong or empty even though the
    // rectangle is in the right place.
    const stored = await otherClient.browse
      .annotation(resourceId, annotationId)
      .fresh();
    expect(getAnnotationExactText(stored)).toContain(NATIVE_PHRASE);
  });
});

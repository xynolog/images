import {
  getCommentText,
  getEntityTypes,
  getExactText,
  getTargetSelector,
  parseFragmentSelector,
} from '@xynolog/core';
import type { Annotation } from '@xynolog/core';
import { extractedText } from '../fixtures/anchored-text';
import { CELLULAR_RESPIRATION_PDF, uploadCopy } from '../fixtures/documents';
import { doneBy } from '../fixtures/jobs';
import { test, expect } from '../fixtures/test';

/**
 * Smoke test: delegated (AI-directed) detection on a **text-layer PDF**.
 *
 * This proves the *AI-directed* detection pipeline runs end-to-end on a PDF —
 * the worker reads the PDF's anchored text, the model detects spans over that
 * text, and each span is anchored to PDF viewrects (FragmentSelector,
 * RFC 3778), which are stored with the words they are on.
 *
 * Two motivations, for the two shapes of body a detection makes:
 *   - commenting → a generated TextualBody (density-gated),
 *   - linking    → an entity-reference body (entity extraction).
 * Both anchor through `annotationOfSpan`, so both carry rectangles; the
 * per-body-shape detail is covered deterministically elsewhere (the Worker
 * service's conformance suite: its `pdf` cases; @xynolog/core:
 * annotation-of-span).
 *
 * Real-LLM spec: each test runs a live inference round-trip, so it asserts
 * where what the model found is anchored, never what or how much it found.
 */

/** The document's one page, in PDF points. */
const PAGE = { width: 612, height: 792 };

/** Each annotation is on the page, and quotes words the document has. */
function expectAnchored(annotations: Annotation[], text: string) {
  expect(annotations.length, 'the job persisted annotations').toBeGreaterThan(
    0,
  );
  for (const { id, target } of annotations) {
    const selector = getTargetSelector(target);

    const rects = [selector]
      .flat()
      .filter((s) => s?.type === 'FragmentSelector')
      .map((s) => parseFragmentSelector(s.value));
    expect(rects.length, `${id} has a rectangle`).toBeGreaterThan(0);
    for (const rect of rects) {
      if (rect === null) throw new Error(`${id} has a selector of no place`);
      expect(rect.page).toBe(1);
      expect(rect.x).toBeGreaterThanOrEqual(0);
      expect(rect.y).toBeGreaterThanOrEqual(0);
      expect(rect.x + rect.width).toBeLessThanOrEqual(PAGE.width);
      expect(rect.y + rect.height).toBeLessThanOrEqual(PAGE.height);
    }

    const quoted = getExactText(selector);
    expect(quoted, `${id} quotes its words`).not.toBe('');
    expect(text).toContain(quoted);
  }
}

test.describe('delegated detection on a text-layer PDF', () => {
  test(
    'delegated commenting on a PDF persists comments anchored to its page',
    { tag: ['@model'] },
    async ({ client, otherClient }) => {
      test.setTimeout(150_000); // includes a real LLM comment round-trip

      const resourceId = await uploadCopy(client, CELLULAR_RESPIRATION_PDF);
      const { text } = await extractedText(client, resourceId);

      // No density: the document is only ~346 words, so a "N per 2000 words"
      // target rounds toward zero. Without one the prompt lets the passage
      // decide, so the model comments on what's salient.
      doneBy(
        await client.mark.delegate(resourceId, { motivation: 'commenting' }),
      );

      const stored = await otherClient.browse.annotations(resourceId).fresh();
      expectAnchored(stored, text);
      for (const annotation of stored) {
        expect(annotation.motivation).toBe('commenting');
        expect(getCommentText(annotation)).toBeTruthy();
      }
    },
  );

  test(
    'delegated linking on a PDF persists references anchored to its page',
    { tag: ['@model'] },
    async ({ client, otherClient }) => {
      test.setTimeout(150_000); // includes a real LLM entity-extraction round-trip

      const resourceId = await uploadCopy(client, CELLULAR_RESPIRATION_PDF);
      const { text } = await extractedText(client, resourceId);

      // The respiration passage is Concept-dense (glucose, ATP, mitochondria,
      // …), so extraction reliably yields references.
      doneBy(
        await client.mark.delegate(resourceId, {
          motivation: 'linking',
          entityTypes: ['Concept'],
        }),
      );

      const stored = await otherClient.browse.annotations(resourceId).fresh();
      expectAnchored(stored, text);
      for (const annotation of stored) {
        expect(annotation.motivation).toBe('linking');
        expect(getEntityTypes(annotation)).toEqual(['Concept']);
      }
    },
  );
});

import { expect } from '@playwright/test';
import { createFragmentSelector, textUnder } from '@xynolog/core';
import type {
  AnchoredText,
  PdfCoordinate,
  Selector,
  components,
} from '@xynolog/core';
import type { ResourceId, XynologClient } from '@xynolog/sdk';

type Answer = components['schemas']['AnchoredTextAnswer'];
type Extracted = components['schemas']['ExtractedText'];

/**
 * What the Smelter made of a PDF, once it has read it: until then the
 * knowledge base answers `not-yet`. A job that meets that answer fails its
 * attempt and is tried again, so a spec that delegates one on a PDF it just
 * uploaded asks for this first.
 */
export async function settledText(
  client: XynologClient,
  resourceId: ResourceId,
): Promise<Answer> {
  let answer: Answer | undefined;
  await expect
    .poll(
      async () => {
        answer = await client.browse.resourceAnchoredText(resourceId);
        return answer.kind;
      },
      { timeout: 90_000, message: 'the Smelter has read the PDF' },
    )
    .not.toBe('not-yet');
  return answer!;
}

/** The text of a PDF that has one, with the place of each piece of it. */
export async function extractedText(
  client: XynologClient,
  resourceId: ResourceId,
): Promise<Extracted> {
  const answer = await settledText(client, resourceId);
  if (answer.kind !== 'extracted') {
    throw new Error(`the PDF has no text: ${JSON.stringify(answer)}`);
  }
  return answer;
}

/**
 * The selectors of a rectangle on a page: the rectangle, and the words under
 * it. An app makes the same two of a rectangle a person draws.
 */
export function selectorsOf(
  anchored: AnchoredText,
  rect: PdfCoordinate,
): Selector[] {
  return [
    {
      type: 'FragmentSelector',
      conformsTo: 'http://tools.ietf.org/rfc/rfc3778',
      value: createFragmentSelector(rect),
    },
    { type: 'TextQuoteSelector', exact: textUnder(anchored, rect) },
  ];
}

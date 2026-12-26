# Writing tests

## Minimal spec

A document of its own, something done to it, and what the knowledge base
holds afterwards:

```ts
// specs/NN-short-name.spec.ts
import { PHOTOSYNTHESIS, uploadCopy } from '../fixtures/documents';
import { doneBy } from '../fixtures/jobs';
import { test, expect } from '../fixtures/test';

test.describe('short description', () => {
  test('does the thing', async ({ client, otherClient }) => {
    const resourceId = await uploadCopy(client, PHOTOSYNTHESIS);

    doneBy(
      await client.mark.delegate(resourceId, {
        motivation: 'linking',
        entityTypes: ['Concept'],
      }),
    );

    // Read by another session: this is what was stored.
    const stored = await otherClient.browse.annotations(resourceId).fresh();
    expect(stored.length).toBeGreaterThan(0);
  });
});
```

## The fixtures

`test`, from [`fixtures/test.ts`](../fixtures/test.ts), is Playwright's with
these. Each is made only for a test that names it.

| Fixture | What it is |
|---|---|
| `client` | A `XynologClient` of `@xynolog/sdk`, signed in for this test, and disposed when it ends. That ends its live queries too, so a test unsubscribes nothing. |
| `otherClient` | A second sign-in of the same person. What it reads comes from the knowledge base, never from what `client` holds; what `client` hears of its doing came over the wire. |

The [spans of a failed test](jaeger.md) are attached with no fixture named.

Beside it, one file each:

- [`documents.ts`](../fixtures/documents.ts) — the documents, and `uploadCopy`.
- [`live-query.ts`](../fixtures/live-query.ts) — `show`, a live query held
  open, as an app holds it.
- [`jobs.ts`](../fixtures/jobs.ts) — `doneBy`, what a completed job did. A job
  that could read nothing completes too, so its completion alone proves
  nothing.
- [`generated.ts`](../fixtures/generated.ts) — `expectGeneratedAt`, a
  generation's artifact read back.
- [`anchored-text.ts`](../fixtures/anchored-text.ts) — a PDF's text once the
  Smelter has read it, and the selectors of a rectangle on a page.
- [`large-document.ts`](../fixtures/large-document.ts) — a text too long for
  one inference call.
- [`sdk-session.ts`](../fixtures/sdk-session.ts) — `signInSession`, the
  sign-in itself, for a spec that needs more of it than a client.

## A document of the test's own

Upload what the test works on; never look for something already there. An
annotation's id is worked out from what the annotation is, so a job run again
over a resource it has annotated already may record nothing new, and a count
of what a job added would be wrong on the second run.

The knowledge base is shared all the same, and so is what is not in a
resource: the vocabulary, the search index, the queue. Give what a test adds
there a name of the run's (`e2e-…-${Date.now()}`), and assert on that name,
never on a count of everything.

A test makes the state it needs, so there is nothing to skip for. Never leave
a test passing because it silently returned early.

## Assert on what was stored

"The job completed" is a weak assertion. It passes for a worker that dropped
every entity it extracted, and for one that wrote its artifact somewhere else
than it was told.

"The annotations are on the resource when another session reads it" is a
strong one. Read back with `otherClient`, by `.fresh()`, which asks the
knowledge base and never answers from a cache.

## Wait for things, not for time

- A command or an upload is answered once it is recorded, and a job completes
  once what it made is. A `.fresh()` read after either sees it: do not poll.
- What follows later needs `expect.poll`: the search index and a PDF's text,
  which the Smelter derives, and another session's live query, which an event
  refreshes.
- To prove that something did *not* arrive, send something later the same way
  and wait for that
  ([`17-tag-schema-single-delivery`](../specs/17-tag-schema-single-delivery.spec.ts)).
  A sleep proves nothing on a slow machine and wastes time on a fast one.

## What to target

The bar for adding an e2e test: **a path that has broken before and
which unit tests can't catch.** Cross-layer regressions — SSE timing, a job
whose result was never stored, what one session does reaching another — are
the sweet spot. Logic inside one component should stay in unit tests.

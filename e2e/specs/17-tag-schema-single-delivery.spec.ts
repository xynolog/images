import { Refused } from '@xynolog/sdk';
import type { TagSchema } from '@xynolog/sdk';
import { PHOTOSYNTHESIS, uploadCopy } from '../fixtures/documents';
import { test, expect } from '../fixtures/test';

/**
 * `frame:tag-schema-added` must reach a client that holds a resource EXACTLY
 * ONCE: no channel sits in `BRIDGED ∩ RESOURCE_SCOPED`.
 *
 * `BRIDGED_CHANNELS` is the global fan-in every client subscribes to, and
 * `RESOURCE_SCOPED_CHANNELS` the per-resource subscription opened by
 * `subscribeToResource`. A client with a resource open subscribes to a channel
 * in **both** twice on one SSE connection — once in its `global` list
 * (`scope=undefined`, ephemeral id) and once in a `scoped` entry
 * (`scope=<rId>`, persisted id). Two different SSE ids defeat the client's
 * dedup, so **both** copies are delivered. With no bridged channel in
 * `RESOURCE_SCOPED_CHANNELS`, there is the single global delivery.
 *
 * Why this is the *deterministic* half of duplicate delivery: unlike
 * a reconnect overlap, this double-delivery needs no make-before-break
 * race — it happens on any steady-state resource-subscribed connection.
 * (The reconnect-overlap half is guarded elsewhere: one id per frame
 * on every connection, `protocol/conformance/ocaml/gateway/stream.ml`, and the
 * client's overlap dedup,
 * `@xynolog/http-transport/src/transport/__tests__/actor-state-unit.test.ts`.)
 *
 * Mechanics:
 *  - `client` holds the resource, so its connection is the one that would
 *    double-deliver, and counts what it is given after the dedup.
 *  - `otherClient` triggers one `frame:tag-schema-added`.
 *  - Nothing is waited out. The stream keeps the order of each subscription,
 *    so what is sent later on both is heard after every copy of what is
 *    counted.
 */

/**
 * A schema that is registered and never applied. Its id carries a per-run
 * timestamp: a schema equal to the one registered under its id changes
 * nothing, and nothing is broadcast.
 */
const schemaCalled = (name: string): TagSchema => ({
  id: `e2e-delivery-${name}-${Date.now()}`,
  name: `E2E Delivery Schema (${name})`,
  description:
    'Registered by the e2e suite solely to emit one frame:tag-schema-added and count its deliveries to a client that holds a resource.',
  domain: 'test',
  tags: [
    {
      name: 'Marker',
      description:
        'A placeholder category; this schema is never applied, only registered.',
      examples: ['n/a'],
    },
  ],
});

test.describe('frame:tag-schema-added single delivery (BRIDGED ∩ RESOURCE_SCOPED)', () => {
  test('a client that holds a resource receives the bridged broadcast exactly once', async ({
    client,
    otherClient,
  }) => {
    const resourceId = await uploadCopy(client, PHOTOSYNTHESIS);
    const comment = (value: string) =>
      otherClient.mark.annotation({
        motivation: 'commenting',
        target: { source: resourceId },
        body: [{ type: 'TextualBody', value, purpose: 'commenting' }],
      });

    // ── Hold the resource, and hear both subscriptions ─────────────────
    // The ids of what is delivered, in the order it came: a frame that was
    // refused is in its place, as its refusal.
    const schemas: string[] = [];
    client.wire.frames('frame:tag-schema-added').subscribe((frame) => {
      schemas.push(
        frame instanceof Refused
          ? JSON.stringify(frame.refusal)
          : frame.payload.payload.schema.id,
      );
    });
    // Reading a channel of the resource takes on its scope, as an open
    // resource does.
    const comments: string[] = [];
    client.wire.frames('mark:added', resourceId).subscribe((frame) => {
      comments.push(
        frame instanceof Refused
          ? JSON.stringify(frame.refusal)
          : frame.payload.payload.annotation.id,
      );
    });

    // The scope is on the stream once a comment is heard on it. One recorded
    // before that is never sent on it, so each ask records another.
    let probes = 0;
    await expect
      .poll(async () => {
        await comment(`Is the scope on the stream? (${++probes})`);
        return comments.length;
      })
      .toBeGreaterThan(0);

    // ── One broadcast, then something later on each subscription ───────
    const counted = schemaCalled('counted');
    const later = schemaCalled('later');
    await otherClient.frame.addTagSchema(counted);
    await otherClient.frame.addTagSchema(later);
    const { annotationId } = await comment('Later than the broadcast.');
    await expect.poll(() => schemas).toContain(later.id);
    await expect.poll(() => comments).toContain(annotationId);

    expect(
      schemas.filter((id) => id === counted.id).length,
      'frame:tag-schema-added must be delivered to a client that holds a resource exactly once: ' +
        'none means it is not bridged, and two that the channel sits in BRIDGED ∩ RESOURCE_SCOPED ' +
        '(global + scoped dual-forward)',
    ).toBe(1);
  });
});

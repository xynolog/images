import type { ConsoleMessage, Page } from '@playwright/test';
import { expect } from '@playwright/test';
import { BUS_OPERATIONS, busLogTagOf } from '@xynolog/core';
import type {
  BusLogTag,
  BusOperationKey,
  EventName,
  ServiceTelemetryLogLinesBusOpsItem,
} from '@xynolog/core';

/**
 * Bus-log capture for e2e tests.
 *
 * Enables the cross-wire logging (`busLog()` in `@xynolog/core`) by
 * flipping `globalThis.__XYNOLOG_BUS_LOG__` at page init, then listens
 * for `console.debug` lines and keeps each one `busLogTagOf` reads as a
 * bus-log line, with the op, channel, scope, cid and trace it states.
 *
 * Tests use this for **protocol-level** assertions, not UI outcomes.
 * "Selecting text created a highlight" (UI) is weaker than
 * "`mark:create-request` was emitted, `mark:create-ok` was received
 * with matching correlationId" (protocol).
 *
 * When an OTel SDK is initialized in the page (Tier 2), each entry
 * also carries a `trace` field. The fixture captures it but does not
 * require it; tests can use it to correlate with span trees in the APM UI.
 */

export interface BusLogEntry extends BusLogTag {
  raw: string;
  at: number;
}

export class BusLogCapture {
  readonly entries: BusLogEntry[] = [];

  ingest(msg: ConsoleMessage): void {
    if (msg.type() !== 'debug') return;
    const text = msg.text();
    const tag = busLogTagOf(text);
    if (tag === undefined) return;
    this.entries.push({ ...tag, raw: text, at: Date.now() });
  }

  // ── Op-specific filters ───────────────────────────────────────────────

  emits(channel: EventName): BusLogEntry[] {
    return this.byOp('EMIT', channel);
  }

  receives(channel: EventName): BusLogEntry[] {
    return this.byOp('RECV', channel);
  }

  /** Server-side SSE writes (visible only when the gateway's stderr is captured). */
  sses(channel: EventName): BusLogEntry[] {
    return this.byOp('SSE', channel);
  }

  /** Content uploads: a PUT is only ever one. */
  contentPuts(): BusLogEntry[] {
    return this.byOp('PUT');
  }

  /** Content downloads: a GET is only ever one. */
  contentGets(): BusLogEntry[] {
    return this.byOp('GET');
  }

  /** Generic op + optional channel filter. */
  byOp(
    op: ServiceTelemetryLogLinesBusOpsItem,
    channel?: EventName,
  ): BusLogEntry[] {
    return this.entries.filter(
      (e) => e.op === op && (channel === undefined || e.channel === channel),
    );
  }

  // ── Polling waiters ───────────────────────────────────────────────────

  /** Poll until a RECV for `channel` (optionally matching `cid`) appears, or time out. */
  async waitForRecv(
    channel: EventName,
    opts: { cid?: string; timeout?: number } = {},
  ): Promise<BusLogEntry> {
    return this.waitForOp('RECV', channel, opts);
  }

  /** Poll until an EMIT for `channel` appears. */
  async waitForEmit(
    channel: EventName,
    opts: { cid?: string; timeout?: number } = {},
  ): Promise<BusLogEntry> {
    return this.waitForOp('EMIT', channel, opts);
  }

  /** Generic poller for any op + channel + optional cid match. */
  async waitForOp(
    op: ServiceTelemetryLogLinesBusOpsItem,
    channel: EventName,
    opts: { cid?: string; timeout?: number } = {},
  ): Promise<BusLogEntry> {
    const timeout = opts.timeout ?? 10_000;
    const deadline = Date.now() + timeout;
    while (Date.now() < deadline) {
      const hit = this.entries.find(
        (e) =>
          e.op === op &&
          e.channel === channel &&
          (!opts.cid || e.cid === opts.cid),
      );
      if (hit) return hit;
      await new Promise((r) => setTimeout(r, 50));
    }
    throw new Error(
      `Timed out after ${timeout}ms waiting for ${op} on "${channel}"` +
        (opts.cid ? ` with cid=${opts.cid}` : '') +
        `. Recent entries: ${JSON.stringify(this.entries.slice(-10).map((e) => ({ op: e.op, c: e.channel, cid: e.cid })))}`,
    );
  }

  /**
   * Assert that the operation `requestChannel` was emitted and its result
   * (BUS_OPERATIONS) received with the same correlationId. Returns the
   * completed pair for further inspection.
   */
  async expectRequestResponse(
    requestChannel: BusOperationKey,
    timeout = 20_000,
  ): Promise<{ request: BusLogEntry; response: BusLogEntry }> {
    const responseChannel = BUS_OPERATIONS[requestChannel].result;
    const request = await this.waitForEmit(requestChannel, { timeout });
    expect(
      request.cid,
      `EMIT ${requestChannel} must carry a correlationId`,
    ).toBeTruthy();
    const response = await this.waitForRecv(responseChannel, {
      cid: request.cid,
      timeout,
    });
    return { request, response };
  }

  /** Reset between phases of a test. */
  clear(): void {
    this.entries.length = 0;
  }
}

/**
 * Wire bus-log capture to a Playwright page. Returns the capture for
 * assertions. Call this once per test, before `page.goto(...)`.
 */
export async function attachBusLog(page: Page): Promise<BusLogCapture> {
  const capture = new BusLogCapture();
  await page.addInitScript(() => {
    (
      globalThis as unknown as { __XYNOLOG_BUS_LOG__?: boolean }
    ).__XYNOLOG_BUS_LOG__ = true;
  });
  page.on('console', (msg) => capture.ingest(msg));
  return capture;
}

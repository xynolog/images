/**
 * Jaeger evidence capture for e2e tests.
 *
 * Pulls from Jaeger the **distributed spans** of every service of the stack
 * while a test ran, and attaches them to the Playwright report — so a failing
 * test's artifact bundle includes the cross-process trace tree. A trace names
 * no test, so a test's traces are those of its time window.
 *
 * Configuration via env vars (with sensible defaults):
 *   - `JAEGER_QUERY_URL`  — Jaeger UI/Query base URL.
 *                           Default: `http://192.168.64.1:16686`
 *   - `JAEGER_SERVICES`   — Comma-separated services to query.
 *                           Default: `xynolog-gateway,xynolog-worker,xynolog-smelter`
 *   - `JAEGER_ATTACH`     — `failure` (default), `always`, or `off`.
 *                           Controls when the fixture attaches spans
 *                           to the Playwright report.
 */

import { promises as fs } from 'fs';
import type { TestInfo } from '@playwright/test';

const JAEGER_QUERY_URL =
  process.env.JAEGER_QUERY_URL ?? 'http://192.168.64.1:16686';

const JAEGER_SERVICES = (
  process.env.JAEGER_SERVICES ??
  'xynolog-gateway,xynolog-worker,xynolog-smelter'
)
  .split(',')
  .map((s) => s.trim())
  .filter(Boolean);

type AttachMode = 'failure' | 'always' | 'off';
const JAEGER_ATTACH: AttachMode =
  (process.env.JAEGER_ATTACH as AttachMode) ?? 'failure';

interface JaegerSpan {
  traceID: string;
  spanID: string;
  operationName: string;
  startTime: number;
  duration: number;
  references?: { refType: string; traceID: string; spanID: string }[];
  tags?: { key: string; type: string; value: unknown }[];
  process?: { serviceName: string };
}

interface JaegerTrace {
  traceID: string;
  spans: JaegerSpan[];
  processes: Record<string, { serviceName: string }>;
}

interface JaegerTracesResponse {
  data: JaegerTrace[];
}

/**
 * Fetch traces for one service in the [start, end] window.
 *
 * Jaeger's `/api/traces` endpoint takes microsecond timestamps and a
 * `lookback` it ignores when both `start` and `end` are present. We
 * cap the result with a generous limit; tests rarely produce more than
 * a few dozen traces.
 */
async function fetchTracesForService(
  service: string,
  startUs: number,
  endUs: number,
): Promise<JaegerTrace[]> {
  const url = new URL(`${JAEGER_QUERY_URL}/api/traces`);
  url.searchParams.set('service', service);
  url.searchParams.set('start', String(startUs));
  url.searchParams.set('end', String(endUs));
  url.searchParams.set('limit', '500');
  // Jaeger's API requires a lookback parameter even when start/end are set.
  url.searchParams.set('lookback', 'custom');

  const response = await fetch(url.toString()).catch(() => null);
  if (!response || !response.ok) return [];
  const body = (await response
    .json()
    .catch(() => null)) as JaegerTracesResponse | null;
  return body?.data ?? [];
}

/**
 * Attach the traces of a test's time window, from every configured service,
 * to its Playwright report if appropriate. Called when the test is over.
 */
export async function attachJaegerEvidence(
  testInfo: TestInfo,
  startedAtMs: number,
): Promise<void> {
  if (JAEGER_ATTACH === 'off') return;
  const failed = testInfo.status !== testInfo.expectedStatus;
  if (JAEGER_ATTACH === 'failure' && !failed) return;

  const endedAtMs = Date.now();
  // Pad the window by 5s on each side: a service exports its spans after they
  // end.
  const startUs = (startedAtMs - 5_000) * 1000;
  const endUs = (endedAtMs + 5_000) * 1000;
  const found = await Promise.all(
    JAEGER_SERVICES.map(async (service) => ({
      service,
      traces: await fetchTracesForService(service, startUs, endUs),
    })),
  );
  const traces = found.filter((r) => r.traces.length > 0);

  const summary = {
    test: testInfo.title,
    status: testInfo.status,
    // Absolute ISO timestamps so a host-side post-process
    // (`e2e/scripts/slice-container-logs.py`) can slice container
    // logs to the precise test window without re-deriving from the
    // Playwright report.
    startedAtIso: new Date(startedAtMs).toISOString(),
    endedAtIso: new Date(endedAtMs).toISOString(),
    durationMs: endedAtMs - startedAtMs,
    jaegerQueryUrl: JAEGER_QUERY_URL,
    servicesQueried: JAEGER_SERVICES,
    windowTraceCount: traces.reduce((n, r) => n + r.traces.length, 0),
  };

  // Write through `testInfo.outputPath` and attach by `path` (rather
  // than `body`). Playwright's HTML reporter is more reliable about
  // surfacing path-attached files than body-attached strings — body
  // attachments from fixture teardowns sometimes don't make it into
  // the report's attachment list.
  await writeAttachment(
    testInfo,
    'jaeger-summary.json',
    JSON.stringify(summary, null, 2),
  );
  if (traces.length === 0) return;

  await writeAttachment(
    testInfo,
    'jaeger-window-traces.json',
    JSON.stringify(traces, null, 2),
  );
  await writeAttachment(
    testInfo,
    'jaeger-trace-links.txt',
    traces
      .flatMap((r) =>
        r.traces.map((t) => `${JAEGER_QUERY_URL}/trace/${t.traceID}`),
      )
      .join('\n'),
  );
}

async function writeAttachment(
  testInfo: TestInfo,
  name: string,
  body: string,
): Promise<void> {
  const filePath = testInfo.outputPath(name);
  try {
    await fs.writeFile(filePath, body, 'utf8');
    const contentType = name.endsWith('.json')
      ? 'application/json'
      : 'text/plain';
    await testInfo.attach(name, { path: filePath, contentType });
  } catch (err) {
    // Surface the failure so a missing artifact is visible without
    // silently swallowing the cause. Don't rethrow — losing evidence
    // shouldn't fail an otherwise-passing test.
    // eslint-disable-next-line no-console
    console.error(`[jaeger-fixture] attach ${name} failed:`, err);
  }
}

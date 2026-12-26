/**
 * The suite's sign-in: a session with the knowledge base at
 * `E2E_GATEWAY_URL`, through the issuer it trusts.
 *
 * Headless, but honest: there is no password grant to call. The sign-in is
 * the same authorization-code grant with PKCE an app runs — begun by the SDK,
 * approved on the issuer's own login page by a throwaway Playwright page,
 * completed by the SDK from the redirect that page intercepts. No test-only
 * client exists at the issuer.
 *
 * A session rather than a bare client: the access token lives minutes, and a
 * long spec outlives that; the session renews it at the issuer. The pending
 * sign-in is kept in an `InMemorySessionStorage` and the sign-in in a
 * `MemorySignIn` because the suite wants no persistence: each sign-in is
 * fresh and leaves nothing.
 */

import { chromium } from '@playwright/test';
import {
  BROWSER_CLIENT_ID,
  InMemorySessionStorage,
  MemorySignIn,
  XynologSession,
  type OpenedSession,
  beginAuthorization,
  completeAuthorization,
  httpKb,
  storedSessionOf,
} from '@xynolog/sdk';
import { DEFAULT_CLIENT_TIMING, DEFAULT_TRANSPORT_TIMING } from '@xynolog/core';
import { GATEWAY_URL, E2E_EMAIL, E2E_PASSWORD } from '../playwright.config';

/**
 * Where the issuer sends the sign-in back to: its client may be sent to any
 * address of localhost. The page below answers it, so nothing listens there.
 */
const CALLBACK = 'http://localhost/signed-in';

/**
 * Signs in and gives the live session with its client. Callers reach the
 * verbs through `opened.session.client` and MUST call `opened.dispose()` when
 * done: it ends the session, whose refresh timer would keep a worker alive,
 * and closes the client's stream.
 */
export async function signInSession(): Promise<OpenedSession> {
  const url = new URL(GATEWAY_URL);
  const endpoint = {
    kind: 'http' as const,
    host: url.hostname,
    port: Number(url.port || (url.protocol === 'https:' ? 443 : 80)),
    protocol:
      url.protocol === 'https:' ? ('https' as const) : ('http' as const),
  };
  const storage = new InMemorySessionStorage();
  const authorizationUrl = await beginAuthorization(
    { target: endpoint, redirectUri: CALLBACK },
    storage,
    DEFAULT_TRANSPORT_TIMING,
  );

  const browser = await chromium.launch();
  let callbackUrl: string;
  try {
    const page = await browser.newPage();
    await page.route(`${CALLBACK}*`, (route) =>
      route.fulfill({ status: 200, body: 'signed in' }),
    );
    const returned = page.waitForRequest((request) =>
      request.url().startsWith(CALLBACK),
    );
    await page.goto(authorizationUrl);
    // The issuer's login page. These are the ids of the launcher-run
    // Keycloak's default theme — the e2e stack's issuer, not a Xynolog surface.
    await page.fill('#username', E2E_EMAIL);
    await page.fill('#password', E2E_PASSWORD);
    await page.click('#kc-login');
    // An account nobody has signed in as yet has no name, and the realm's user
    // profile requires one, so Keycloak asks for it before it redirects.
    // `xynolog useradd` sets none: against a fresh realm the run's first
    // sign-in meets this form, and every later one goes straight back. Its
    // fields are named by the profile's attributes. The redirect is raced
    // against the form, so the wait is the redirect's own: a form wait of its
    // own, ten seconds by the config's actionTimeout, failed sign-ins on a
    // runner busy with inference that the redirect would have outlasted.
    const firstName = page.locator('#firstName');
    const profileAsked = firstName.waitFor({ timeout: 0 }).then(
      () => true,
      () => false,
    );
    if (await Promise.race([returned.then(() => false), profileAsked])) {
      await firstName.fill('Playwright');
      await page.fill('#lastName', 'Suite');
      await page.press('#lastName', 'Enter');
    }
    callbackUrl = (await returned).url();
  } finally {
    await browser.close();
  }

  const { pending, tokens } = await completeAuthorization(
    callbackUrl,
    storage,
    DEFAULT_TRANSPORT_TIMING,
  );
  const kept = new MemorySignIn(
    storedSessionOf(BROWSER_CLIENT_ID, pending.issuer, tokens),
  );
  return XynologSession.fromKept({
    kb: httpKb({
      id: 'e2e',
      label: 'E2E',
      host: endpoint.host,
      port: endpoint.port,
      protocol: endpoint.protocol,
    }),
    kept,
    clientTiming: DEFAULT_CLIENT_TIMING,
    transportTiming: DEFAULT_TRANSPORT_TIMING,
  });
}

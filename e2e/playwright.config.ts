import { defineConfig } from '@playwright/test';

/**
 * Read required env vars early and fail fast with a clear message.
 * Tests don't run without these: test-user creation is not automated, so
 * the test runner expects the user to bring up a gateway with a known user.
 */
function requireEnv(name: string): string {
  const value = process.env[name];
  if (!value) {
    // eslint-disable-next-line no-console
    console.error(
      `\n[e2e] Missing required env var: ${name}\n` +
        `      Export it before running, e.g.:\n` +
        `        export ${name}=...\n` +
        `      See e2e/README.md for the full list.\n`,
    );
    process.exit(1);
  }
  return value;
}

// The gateway of the knowledge base under test. Default matches the launcher's
// port for a machine's first knowledge base.
export const GATEWAY_URL =
  process.env.E2E_GATEWAY_URL ?? 'http://localhost:4000';

// Credentials for the sign-in flow. Required — no defaults so tests can't
// accidentally hit a shared account.
export const E2E_EMAIL = requireEnv('E2E_EMAIL');
export const E2E_PASSWORD = requireEnv('E2E_PASSWORD');

export default defineConfig({
  testDir: './specs',
  timeout: 60_000,
  expect: { timeout: 15_000 },
  fullyParallel: false, // One test at a time: they share a stack, and its model.
  workers: 1,
  retries: 0, // Flakes should be diagnosed, not retried away.
  reporter: [['list'], ['html', { open: 'never' }]],
  // The one page a test opens is the issuer's login page, to sign in.
  use: {
    trace: 'retain-on-failure',
    screenshot: 'only-on-failure',
    actionTimeout: 10_000,
    navigationTimeout: 30_000,
  },
});

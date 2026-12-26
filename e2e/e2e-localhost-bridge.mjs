/**
 * Harness-only. Forwards the e2e container's localhost ports to the host
 * bridge, so that the suite reaches the stack where the stack says it is: a
 * sign-in goes to the issuer the gateway names, at `http://localhost:8080`,
 * both from Node and from the login page in Chromium.
 *
 * Each port goes to where a container dials it under Apple container. The
 * gateway listens for a person on the Mac's loopback, which no container
 * reaches, so it is forwarded to its container's side on the bridge address,
 * 10000 above. The gateway's port is the knowledge base's own (a second one
 * here has the next port block), so it is the port E2E_GATEWAY_URL names. The
 * launcher's suite holds this map to the launcher's own
 * (xynolog/cli's `internal/launcher/exposure_test.go`).
 *
 * A stopgap: the container cannot reach the host as localhost.
 */
import net from 'node:net';
const HOST = process.env.E2E_HOST_BRIDGE ?? '192.168.64.1';
if (!process.env.E2E_GATEWAY_URL) {
  throw new Error(
    'E2E_GATEWAY_URL names the gateway the bridge forwards: set it as for the suite',
  );
}
const gateway = Number(new URL(process.env.E2E_GATEWAY_URL).port);
if (!gateway)
  throw new Error(
    `E2E_GATEWAY_URL (${process.env.E2E_GATEWAY_URL}) names no port`,
  );
const PORTS = {
  8080: 8080,
  24100: 24100,
  [gateway]: gateway + 10000,
};
for (const [local, remote] of Object.entries(PORTS)) {
  net
    .createServer((c) => {
      const up = net.connect(remote, HOST);
      c.on('error', () => up.destroy());
      up.on('error', () => c.destroy());
      c.pipe(up).pipe(c);
    })
    .listen(Number(local), '127.0.0.1', () =>
      console.log(`[bridge] 127.0.0.1:${local} -> ${HOST}:${remote}`),
    );
}

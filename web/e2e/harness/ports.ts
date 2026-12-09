// Fixed local addresses for the end-to-end stack. Everything is on loopback.
// Override with FA_E2E_PORT_BASE if 18080 to 18083 are taken.

const base = Number(process.env.FA_E2E_PORT_BASE ?? 18080);

export const SERVER_PORT = base;
/** The fakes: identity provider, Google, local model, speech, Jev, cloud model. */
export const FAKES_PORT = base + 1;
/** The test-only server's clock control port. */
export const CLOCK_PORT = base + 2;

export const SERVER_URL = `http://127.0.0.1:${SERVER_PORT}`;
export const FAKES_URL = `http://127.0.0.1:${FAKES_PORT}`;
export const CLOCK_URL = `http://127.0.0.1:${CLOCK_PORT}`;

/** The fake clock starts here: Tuesday 8 December 2026, 09:00 in Los Angeles. */
export const START = '2026-12-08T09:00:00-08:00';
export const TIMEZONE = 'America/Los_Angeles';

export const CLIENT_ID = 'e2e-family-client';
export const CLIENT_SECRET = 'e2e-client-secret';

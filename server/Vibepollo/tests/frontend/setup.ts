// Shared Vitest setup target for the legacy Vue component suite.
import { atob, btoa } from 'node:buffer';

// jsdom delegates these functions to the Node globals. Vitest 0.34 with
// --threads false otherwise binds them back to jsdom, causing recursion.
Object.assign(globalThis, { atob, btoa });

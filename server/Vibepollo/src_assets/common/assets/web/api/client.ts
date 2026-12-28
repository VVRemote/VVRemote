export type ApiPayload = Record<string, unknown> | unknown[] | string | number | boolean | null;

export type ApiErrorCode =
  | 'invalid-json'
  | 'csrf-request-failed'
  | 'csrf-token-missing'
  | 'session-renewed'
  | 'request-failed';

let translateError = (_key: string) => 'Request failed';

export function setApiErrorTranslator(translate: (key: string) => string): void {
  translateError = translate;
}

function errorMessageKey(code: ApiErrorCode, status: number): string {
  if (code === 'session-renewed') return 'ui.auth.retry_action';
  if (status === 403) return 'ui.auth.forbidden';
  if (status === 429) return 'ui.auth.too_many_requests';
  if (status >= 500) return 'ui.auth.service_unavailable';
  if (code === 'invalid-json') return 'ui.auth.invalid_response';
  if (code.startsWith('csrf-')) return 'ui.auth.verification_failed';
  if (status === 401) return 'ui.auth.session_expired';
  return 'auth.request_failed';
}

export class ApiError extends Error {
  readonly code: ApiErrorCode;
  readonly messageKey: string;
  readonly status: number;
  readonly payload: unknown;

  constructor(code: ApiErrorCode, status: number, payload?: unknown) {
    const messageKey = errorMessageKey(code, status);
    super(translateError(messageKey));
    this.messageKey = messageKey;
    this.name = 'ApiError';
    this.code = code;
    this.status = status;
    this.payload = payload;
  }
}

interface ApiRequestOptions extends Omit<RequestInit, 'body'> {
  body?: BodyInit | null;
  json?: ApiPayload;
}

let csrfRequest: Promise<string> | null = null;

interface ApiSession {
  renew: () => Promise<boolean>;
  expired: () => void;
  revision: number;
  pending?: Promise<boolean>;
}

let session: ApiSession | null = null;

export function beginApiSession(renew: ApiSession['renew'], expired: ApiSession['expired']): void {
  session = { renew, expired, revision: 0 };
}

export async function endApiSession(): Promise<void> {
  const pending = session?.pending;
  session = null;
  // Revoke the latest cookies even if a refresh was already in flight when logout was clicked.
  await pending?.catch(() => false);
}

function renewSession(owner: ApiSession): Promise<boolean> {
  owner.pending ??= owner
    .renew()
    .then((ok) => {
      if (owner !== session) return false;
      if (ok) owner.revision++;
      else owner.expired();
      return ok;
    })
    .finally(() => {
      owner.pending = undefined;
    });
  return owner.pending;
}

function usesSession(path: string, headers: Headers, credentials?: RequestCredentials): boolean {
  const endpoint = path.split('?')[0];
  return (
    endpoint.startsWith('/api/') &&
    !/^\/api\/(auth\/(login|logout|status|refresh)|csrf-token|password|configLocale)$/.test(
      endpoint,
    ) &&
    !headers.has('Authorization') &&
    credentials !== 'omit'
  );
}

function isMutation(method: string): boolean {
  return ['POST', 'PUT', 'PATCH', 'DELETE'].includes(method);
}

function isCsrfFailure(payload: unknown): boolean {
  if (!payload || typeof payload !== 'object') return false;
  const error = (payload as { error?: unknown }).error;
  return typeof error === 'string' && error.toLocaleLowerCase().includes('csrf');
}

async function parseResponse(response: Response): Promise<unknown> {
  if (response.status === 204) return null;

  const text = await response.text();
  if (!text) return null;

  const contentType = response.headers.get('content-type') ?? '';
  if (contentType.includes('json')) {
    try {
      return JSON.parse(text) as unknown;
    } catch {
      throw new ApiError('invalid-json', response.status);
    }
  }
  return text;
}

async function requestCsrfToken(): Promise<string> {
  if (csrfRequest) return csrfRequest;

  const request = (async () => {
    const response = await fetch('/api/csrf-token', {
      cache: 'no-store',
      credentials: 'same-origin',
      headers: { Accept: 'application/json' },
      signal: AbortSignal.timeout(5000),
    });
    const payload = await parseResponse(response);
    if (!response.ok) {
      throw new ApiError('csrf-request-failed', response.status);
    }
    const token = (payload as { csrf_token?: unknown } | null)?.csrf_token;
    if (typeof token !== 'string' || !token) {
      throw new ApiError('csrf-token-missing', response.status);
    }
    return token;
  })();

  csrfRequest = request;
  try {
    return await request;
  } catch (cause) {
    if (csrfRequest === request) clearCsrfToken();
    throw cause;
  }
}

export function clearCsrfToken(): void {
  csrfRequest = null;
}

export async function apiRequest<T>(
  path: string,
  options: ApiRequestOptions = {},
  allowRenewal = true,
): Promise<T> {
  const method = (options.method ?? 'GET').toUpperCase();
  const headers = new Headers(options.headers);
  headers.set('Accept', 'application/json');
  const owner = usesSession(path, headers, options.credentials) ? session : null;
  const revision = owner?.revision;

  let body = options.body;
  if (options.json !== undefined) {
    headers.set('Content-Type', 'application/json');
    body = JSON.stringify(options.json);
  }

  if (isMutation(method)) {
    headers.set('X-CSRF-Token', await requestCsrfToken());
    if (owner && owner !== session) throw new ApiError('request-failed', 401);
  }

  const response = await fetch(path, {
    ...options,
    body,
    credentials: options.credentials ?? 'same-origin',
    headers,
    method,
  });
  if (response.status === 401 && owner && owner === session) {
    // A late 401 may belong to a request sent before another read renewed the cookies.
    if (!allowRenewal) {
      if (revision === owner.revision) owner.expired();
    } else if (revision !== owner.revision || (await renewSession(owner))) {
      if (owner === session && !options.signal?.aborted) {
        if (method === 'GET' || method === 'HEAD') return apiRequest<T>(path, options, false);
        throw new ApiError('session-renewed', 401);
      }
    }
    throw new ApiError('request-failed', 401);
  }

  const payload = await parseResponse(response);
  if (!response.ok) {
    if (isMutation(method) && response.status === 400 && isCsrfFailure(payload)) {
      // Obtain a new token on the next explicit action, never resend a write.
      clearCsrfToken();
      throw new ApiError('csrf-request-failed', response.status);
    }
    if (response.status === 401 || response.status === 403) clearCsrfToken();
    const sensitive = path.startsWith('/api/auth/') || path === '/api/password';
    throw new ApiError('request-failed', response.status, sensitive ? undefined : payload);
  }

  return payload as T;
}

export function apiGet<T>(path: string, options: ApiRequestOptions = {}): Promise<T> {
  return apiRequest<T>(path, { ...options, method: 'GET' });
}

export function apiPost<T>(path: string, json?: ApiPayload): Promise<T> {
  return apiRequest<T>(path, { method: 'POST', json: json ?? {} });
}

export function apiPatch<T>(path: string, json: ApiPayload): Promise<T> {
  return apiRequest<T>(path, { method: 'PATCH', json });
}

export function apiPut<T>(path: string, json: ApiPayload): Promise<T> {
  return apiRequest<T>(path, { method: 'PUT', json });
}

export function apiDelete<T>(path: string, json?: ApiPayload): Promise<T> {
  return apiRequest<T>(path, { method: 'DELETE', json });
}

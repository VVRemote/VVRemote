import { computed, ref } from 'vue';
import { defineStore } from 'pinia';

import {
  ApiError,
  apiGet,
  apiPost,
  apiRequest,
  beginApiSession,
  clearCsrfToken,
  endApiSession,
} from '@/api/client';
import { hostReadiness, type ReadinessMetadata } from '@/utils/hostReadiness';
import type { SessionStatus } from '@/types/sessions';

export interface AuthStatus {
  authenticated: boolean;
  credentials_configured: boolean;
  login_required: boolean;
}

export interface HostMetadata extends ReadinessMetadata {
  gpus?: Array<{
    description?: string;
    pnp_id?: string;
    vendor_id?: number | string;
    dedicated_video_memory?: number | string;
  }>;
  prerelease?: string;
  rtx_hdr_supported?: boolean;
  windows_build_number?: number;
  windows_major_version?: number;
  platform?: string;
  architecture?: string;
  status?: boolean;
  version?: string;
  commit?: string;
  branch?: string;
  release_date?: string;
  [key: string]: unknown;
}

export type ThemePreference = 'auto' | 'dark' | 'light';

const defaultAuth: AuthStatus = {
  authenticated: false,
  credentials_configured: true,
  login_required: true,
};

// If a tab reloads during a failed sign-out, only an explicit retry or login can clear it.
const pendingLogoutKey = 'vibepollo.ui.logoutPending';

function pendingLogout(value?: boolean): boolean {
  try {
    if (value === true) sessionStorage.setItem(pendingLogoutKey, '1');
    if (value === false) sessionStorage.removeItem(pendingLogoutKey);
    return sessionStorage.getItem(pendingLogoutKey) === '1';
  } catch {
    return false;
  }
}

async function readAuthStatus(): Promise<AuthStatus> {
  const status = await apiGet<AuthStatus>('/api/auth/status', {
    cache: 'no-store',
    signal: AbortSignal.timeout(5000),
  });
  if (
    typeof status?.credentials_configured !== 'boolean' ||
    typeof status.authenticated !== 'boolean' ||
    status.login_required !== (status.credentials_configured && !status.authenticated)
  ) {
    throw new ApiError('invalid-json', 200);
  }
  const { authenticated, credentials_configured, login_required } = status;
  return { authenticated, credentials_configured, login_required };
}

async function restoreSession(): Promise<AuthStatus | null> {
  // Only the host can validate the HttpOnly cookies. Never persist the response's credentials.
  clearCsrfToken();
  try {
    const response = await apiRequest<{ status: boolean }>('/api/auth/refresh', {
      method: 'POST',
      json: {},
      signal: AbortSignal.timeout(5000),
    });
    if (response?.status !== true) return null;
    const status = await readAuthStatus();
    return status.credentials_configured && status.authenticated ? status : null;
  } catch (cause) {
    if (cause instanceof ApiError && (cause.status === 401 || cause.status === 403)) return null;
    throw cause;
  } finally {
    clearCsrfToken();
  }
}

function storedBoolean(key: string, fallback: boolean): boolean {
  const value = localStorage.getItem(key);
  return value === null ? fallback : value === 'true';
}

function readThemePreference(): ThemePreference {
  const value = localStorage.getItem('vibepollo.theme');
  return value === 'dark' || value === 'light' || value === 'auto' ? value : 'auto';
}

export const useSystemStore = defineStore('system', () => {
  const booting = ref(true);
  const auth = ref<AuthStatus>({ ...defaultAuth });
  const metadata = ref<HostMetadata | null>(null);
  const session = ref<SessionStatus | null>(null);
  const sessionUnavailable = ref(false);
  const loadingHost = ref(false);
  const error = ref('');
  const navCollapsed = ref(storedBoolean('vibepollo.nav-collapsed', false));
  const mobileNavOpen = ref(false);
  const theme = ref<ThemePreference>(readThemePreference());
  const lastUpdatedAt = ref<number | null>(null);

  const needsSetup = computed(() => !auth.value.credentials_configured);
  const needsLogin = computed(() => auth.value.credentials_configured && auth.value.login_required);
  const canUseApp = computed(() => !needsSetup.value && !needsLogin.value);
  const isStreaming = computed(() =>
    Boolean(session.value?.appRunning || (session.value?.activeSessions ?? 0) > 0),
  );
  const restartRequired = ref(false);
  const health = computed(() =>
    hostReadiness(metadata.value, isStreaming.value, Boolean(error.value)),
  );

  function applyTheme(): void {
    const resolved =
      theme.value === 'auto'
        ? window.matchMedia('(prefers-color-scheme: light)').matches
          ? 'light'
          : 'dark'
        : theme.value;
    document.documentElement.dataset.theme = resolved;
    const themeMeta = document.querySelector<HTMLMetaElement>('meta[name="theme-color"]');
    themeMeta?.setAttribute(
      'content',
      getComputedStyle(document.documentElement).getPropertyValue('--vs-color-bg-canvas').trim(),
    );
  }

  function setTheme(value: ThemePreference): void {
    theme.value = value;
    localStorage.setItem('vibepollo.theme', value);
    applyTheme();
  }

  function toggleNav(): void {
    navCollapsed.value = !navCollapsed.value;
    localStorage.setItem('vibepollo.nav-collapsed', String(navCollapsed.value));
  }

  function resetSession(reason = ''): void {
    auth.value = { ...defaultAuth };
    metadata.value = null;
    session.value = null;
    sessionUnavailable.value = false;
    lastUpdatedAt.value = null;
    restartRequired.value = false;
    mobileNavOpen.value = false;
    error.value = reason;
    clearCsrfToken();
  }

  function applyAuthStatus(status: AuthStatus): void {
    if (status.credentials_configured && status.authenticated) {
      beginApiSession(
        async () => Boolean(await restoreSession()),
        () => {
          void endApiSession();
          resetSession('ui.auth.session_expired');
        },
      );
    } else {
      void endApiSession();
      resetSession();
    }
    auth.value = status;
  }

  async function fetchAuthStatus(): Promise<AuthStatus> {
    const owner = auth.value;
    const result = await readAuthStatus();
    if (auth.value === owner) applyAuthStatus(result);
    return result;
  }

  // Update notices and Windows driver diagnostics start together when metadata
  // arrives. Share only the pending read, never a previous user's configuration.
  let configRead: { owner: AuthStatus; request: Promise<Record<string, unknown>> } | undefined;
  function readShellConfig(): Promise<Record<string, unknown>> {
    const owner = auth.value;
    if (configRead?.owner === owner) return configRead.request;
    const request = apiGet<Record<string, unknown>>('/api/config', {
      signal: AbortSignal.timeout(5000),
    }).finally(() => {
      if (configRead?.owner === owner) configRead = undefined;
    });
    configRead = { owner, request };
    return request;
  }

  let refreshOwner: AuthStatus | undefined;
  async function refreshHost(): Promise<void> {
    const owner = auth.value;
    if (refreshOwner === owner || needsLogin.value || needsSetup.value) return;
    refreshOwner = owner;
    loadingHost.value = true;
    try {
      // A stalled display driver must not delay the session status, or vice versa.
      const results = await Promise.allSettled([
        apiGet<HostMetadata>('/api/metadata', { signal: AbortSignal.timeout(5000) }).then(
          (value) => {
            if (auth.value === owner) metadata.value = value;
          },
        ),
        apiGet<SessionStatus>('/api/session/status', { signal: AbortSignal.timeout(5000) }).then(
          (value) => {
            if (auth.value !== owner) return;
            session.value = value;
            sessionUnavailable.value = false;
          },
          (cause) => {
            if (auth.value === owner) sessionUnavailable.value = true;
            throw cause;
          },
        ),
      ]);
      if (auth.value !== owner) return;
      error.value = results.some((result) => result.status === 'rejected')
        ? 'ui.system.host_status_unavailable'
        : '';
      lastUpdatedAt.value = Date.now();
    } finally {
      if (refreshOwner === owner) {
        refreshOwner = undefined;
        loadingHost.value = false;
      }
    }
  }

  async function initialize(): Promise<void> {
    booting.value = true;
    error.value = '';
    applyTheme();
    try {
      if (pendingLogout()) {
        resetSession('ui.auth.logout_failed');
        return;
      }
      const initial = await readAuthStatus();
      const restored = initial.login_required ? await restoreSession() : null;
      applyAuthStatus(restored ?? initial);
      // Display capability discovery can wait on the driver during pause or
      // topology changes. Authentication is sufficient to open the UI.
      void refreshHost();
    } catch (cause) {
      error.value = cause instanceof ApiError ? cause.messageKey : 'ui.system.unreachable';
    } finally {
      booting.value = false;
    }
  }

  async function login(username: string, password: string, rememberMe: boolean): Promise<void> {
    const result = await apiPost<{ status: boolean }>('/api/auth/login', {
      password,
      remember_me: rememberMe,
      username,
    });
    clearCsrfToken();
    if (result?.status !== true) throw new ApiError('request-failed', 401);
    await fetchAuthStatus();
    if (!canUseApp.value) throw new ApiError('invalid-json', 200);
    pendingLogout(false);
    error.value = '';
    void refreshHost();
  }

  async function createCredentials(
    username: string,
    password: string,
    confirmPassword: string,
  ): Promise<void> {
    const result = await apiPost<{ status: boolean }>('/api/password', {
      confirmNewPassword: confirmPassword,
      currentPassword: '',
      currentUsername: '',
      newPassword: password,
      newUsername: username,
    });
    clearCsrfToken();
    if (result?.status !== true) throw new ApiError('request-failed', 400);
    await fetchAuthStatus();
  }

  async function logout(): Promise<void> {
    if (booting.value) return;
    booting.value = true;
    pendingLogout(true);
    resetSession();
    try {
      await endApiSession();
      const response = await apiRequest<{ status: boolean }>('/api/auth/logout', {
        method: 'POST',
        json: {},
        signal: AbortSignal.timeout(5000),
      });
      if (response?.status === true) pendingLogout(false);
      else error.value = 'ui.auth.logout_failed';
    } catch {
      error.value = 'ui.auth.logout_failed';
    } finally {
      clearCsrfToken();
      booting.value = false;
    }
  }

  const media = window.matchMedia('(prefers-color-scheme: light)');
  media.addEventListener('change', () => {
    if (theme.value === 'auto') applyTheme();
  });

  return {
    applyTheme,
    auth,
    booting,
    canUseApp,
    createCredentials,
    error,
    fetchAuthStatus,
    health,
    initialize,
    isStreaming,
    lastUpdatedAt,
    loadingHost,
    login,
    logout,
    metadata,
    mobileNavOpen,
    navCollapsed,
    needsLogin,
    needsSetup,
    readShellConfig,
    refreshHost,
    restartRequired,
    session,
    sessionUnavailable,
    setTheme,
    theme,
    toggleNav,
  };
});

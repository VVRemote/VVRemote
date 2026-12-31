import { tr, type Message } from '@/i18n';

export interface UiErrorPayload {
  code: string;
  params?: string[];
  technical_detail?: string | null;
}

export interface DisplayError {
  message: string;
  code?: string;
  technicalDetail?: string;
}

const CODE_TO_MESSAGE = {
  'pair.invalidUri': 'errors.pairInvalidUri',
  'pair.invalidPinOrKey': 'errors.pairInvalidPinOrKey',
  'pair.invalidAddress': 'errors.pairInvalidAddress',
  'pair.remoteRequiresKey': 'errors.pairRemoteRequiresKey',
  'pair.selfLoopback': 'errors.pairSelfLoopback',
  'pair.busy': 'errors.pairBusy',
  'pair.rejected': 'errors.pairRejected',
  'pair.securityVerificationFailed': 'errors.pairSecurityFailed',
  'pair.timeout': 'errors.pairTimeout',
  'pair.connectFailed': 'errors.pairConnectFailed',
  'pair.meshUnavailable': 'errors.pairMeshUnavailable',
  'transfer.selectLocalFile': 'errors.transferSelectLocalFile',
  'transfer.sourceUnreadable': 'errors.transferSourceUnreadable',
  'transfer.symlinkUnsupported': 'errors.transferSymlinkUnsupported',
  'transfer.notRegularFile': 'errors.transferNotRegularFile',
  'transfer.pairFirst': 'errors.transferPairFirst',
  'transfer.resolveFailed': 'errors.transferResolveFailed',
  'transfer.timeout': 'errors.transferTimeout',
  'transfer.failed': 'errors.transferFailed',
  'ime.emptyText': 'errors.imeEmptyText',
  'ime.untrusted': 'errors.imeUntrusted',
  'ime.resolveFailed': 'errors.transferResolveFailed',
  'ime.timeout': 'errors.transferTimeout',
  'ime.failed': 'errors.imeFailed',
  'clipboard.pairFirst': 'errors.clipboardPairFirst',
  'clipboard.timeout': 'errors.clipboardTimeout',
  'clipboard.invalid': 'errors.clipboardInvalid',
  'clipboard.empty': 'errors.clipboardEmpty',
  'clipboard.failed': 'errors.clipboardFailed',
  'audio.installFailed': 'errors.audioInstallFailed',
  'settings.saveFailed': 'errors.settingsSaveFailed',
  'diagnostics.captureBusy': 'diagnostics.captureBusy',
  'diagnostics.exportFailed': 'diagnostics.exportFailed',
  'diagnostics.revealFailed': 'diagnostics.revealFailed',
} as const satisfies Record<string, Message>;

type ErrorCode = keyof typeof CODE_TO_MESSAGE;
function isKnownCode(code: string): code is ErrorCode {
  return Object.hasOwn(CODE_TO_MESSAGE, code);
}

export function isUiErrorPayload(value: unknown): value is UiErrorPayload {
  if (!value || typeof value !== 'object') return false;
  const candidate = value as Record<string, unknown>;
  return typeof candidate.code === 'string' && candidate.code.trim().length > 0;
}

// Legacy errors may contain an invitation, including the room secret. Never
// render those values, even in a collapsed disclosure or a fallback message.
function safeText(value: unknown): string {
  return typeof value === 'string' && !/vsp:|(?:secret|token)=/i.test(value) ? value.trim() : '';
}

export function formatUiErrorPayload(
  payload: UiErrorPayload,
  fallbackMessage?: string,
): DisplayError {
  if (!isKnownCode(payload.code)) return { message: safeText(fallbackMessage) || tr('errors.unknown') };
  const param = Array.isArray(payload.params) ? safeText(payload.params[0]) : '';
  let messageId: Message = CODE_TO_MESSAGE[payload.code];
  if (messageId === 'errors.transferTimeout' && !param) messageId = 'errors.connectionTimeout';
  if (payload.code === 'pair.invalidAddress' && param) messageId = 'errors.pairInvalidAddressFor';
  if (!param && (payload.code === 'transfer.sourceUnreadable' || payload.code === 'transfer.notRegularFile' ||
    payload.code === 'transfer.resolveFailed')) messageId = 'errors.transferFailed';
  if (!param && payload.code === 'ime.resolveFailed') messageId = 'errors.imeFailed';
  const message = tr(messageId, param);
  const detail = safeText(payload.technical_detail);
  return {
    message,
    code: payload.code,
    ...(detail ? { technicalDetail: detail } : {}),
  };
}

function tryParseJsonPayload(raw: string): UiErrorPayload | null {
  const trimmed = raw.trim();
  if (!trimmed.startsWith('{') || !trimmed.endsWith('}')) return null;
  try {
    const parsed: unknown = JSON.parse(trimmed);
    return isUiErrorPayload(parsed) ? parsed : null;
  } catch {
    return null;
  }
}

export function toDisplayError(
  error: unknown,
  fallbackCode: ErrorCode | 'unknown' = 'unknown',
): DisplayError {
  if (isUiErrorPayload(error)) {
    return formatUiErrorPayload(error);
  }
  if (typeof error === 'string') {
    const parsed = tryParseJsonPayload(error);
    if (parsed) return formatUiErrorPayload(parsed);
  }
  if (error instanceof Error) {
    const parsed = tryParseJsonPayload(error.message);
    if (parsed) return formatUiErrorPayload(parsed);
  }
  const rawDetail = error instanceof Error
    ? error.message
    : typeof error === 'string'
      ? error
      : error != null
        ? String(error)
        : '';
  const detail = fallbackCode.startsWith('pair.') ? '' : safeText(rawDetail);
  const fallbackId: Message = fallbackCode === 'unknown'
    ? 'errors.unknown'
    : (CODE_TO_MESSAGE[fallbackCode] ?? 'errors.unknown');
  return {
    message: tr(fallbackId),
    ...(fallbackCode !== 'unknown' ? { code: fallbackCode } : {}),
    ...(detail ? { technicalDetail: detail } : {}),
  };
}

export function fromCommandError(
  response: { message?: string; error?: UiErrorPayload } | null | undefined,
  fallbackCode: ErrorCode | 'unknown' = 'unknown',
): DisplayError {
  if (response?.error && isUiErrorPayload(response.error)) {
    const fallback = fallbackCode === 'unknown' ? 'errors.unknown' : CODE_TO_MESSAGE[fallbackCode];
    return formatUiErrorPayload(response.error, tr(fallback));
  }
  const message = safeText(response?.message);
  if (message) return { message };
  const fallbackId: Message = fallbackCode === 'unknown'
    ? 'errors.unknown'
    : (CODE_TO_MESSAGE[fallbackCode] ?? 'errors.unknown');
  return { message: tr(fallbackId) };
}

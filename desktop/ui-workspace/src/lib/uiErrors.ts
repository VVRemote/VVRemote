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

const CODE_TO_MESSAGE: Record<string, Message> = {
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
  'clipboard.failed': 'errors.clipboardInvalid',
  'settings.saveFailed': 'errors.settingsSaveFailed',
};

export function isUiErrorPayload(value: unknown): value is UiErrorPayload {
  if (!value || typeof value !== 'object') return false;
  const candidate = value as Record<string, unknown>;
  return typeof candidate.code === 'string' && candidate.code.trim().length > 0;
}

export function formatUiErrorPayload(
  payload: UiErrorPayload,
  fallbackMessage?: string,
): DisplayError {
  const params = Array.isArray(payload.params) ? payload.params : [];
  let messageId: Message | undefined = CODE_TO_MESSAGE[payload.code];
  if (payload.code === 'pair.invalidAddress' && params.length > 0 && params[0]) {
    messageId = 'errors.pairInvalidAddressFor';
  }
  const message = messageId
    ? tr(messageId, ...params)
    : (fallbackMessage?.trim() || tr('errors.unknown'));
  const detail = typeof payload.technical_detail === 'string'
    ? payload.technical_detail.trim()
    : '';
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
  fallbackCode: keyof typeof CODE_TO_MESSAGE | 'unknown' = 'unknown',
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
  const detail = rawDetail.trim();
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
  fallbackCode: keyof typeof CODE_TO_MESSAGE | 'unknown' = 'unknown',
): DisplayError {
  if (response?.error && isUiErrorPayload(response.error)) {
    return formatUiErrorPayload(response.error, response.message);
  }
  if (response?.message && response.message.trim()) {
    return { message: response.message.trim() };
  }
  const fallbackId: Message = fallbackCode === 'unknown'
    ? 'errors.unknown'
    : (CODE_TO_MESSAGE[fallbackCode] ?? 'errors.unknown');
  return { message: tr(fallbackId) };
}

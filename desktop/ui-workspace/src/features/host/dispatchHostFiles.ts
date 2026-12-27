import { tr } from '@/i18n';
import { invokeDesktopCommand } from '@/lib/tauriBridge';

export const HOST_DROP_STATUS_EVENT = 'vvremote:host-push-status';

export interface HostPushStatusDetail {
  text: string;
  isError: boolean;
}

export async function dispatchHostFilesToController(paths: string[]): Promise<HostPushStatusDetail> {
  const cleaned = paths.map((p) => p.trim()).filter(Boolean);
  if (cleaned.length === 0) {
    return { text: tr('push.nothing'), isError: true };
  }
  const res = await invokeDesktopCommand<{
    ok: boolean;
    offer_id?: number;
    error?: string;
    message?: string;
  }>('host_push_files_to_controller', { paths: cleaned }).catch(
    (
      err,
    ): {
      ok: boolean;
      offer_id?: number;
      error?: string;
      message?: string;
    } => ({
      ok: false,
      message: String(err),
    }),
  );
  const firstLeaf = cleaned[0].split(/[\\/]/).filter(Boolean).pop() ?? cleaned[0];
  const summary = cleaned.length > 1 ? tr('transfer.items', firstLeaf, cleaned.length) : firstLeaf;
  const detail: HostPushStatusDetail = res.ok ? { text: tr('push.sent', summary), isError: false } : { text: res.error ?? res.message ?? tr('push.failure'), isError: true };
  if (typeof window !== 'undefined') {
    window.dispatchEvent(new CustomEvent<HostPushStatusDetail>(HOST_DROP_STATUS_EVENT, { detail }));
  }
  return detail;
}

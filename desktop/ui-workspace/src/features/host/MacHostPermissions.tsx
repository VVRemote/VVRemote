import { useCallback, useEffect, useRef, useState } from 'react';
import { Camera, Check, Keyboard, Monitor } from 'lucide-react';
import { Badge, Button } from '@/components/ui/Primitives';
import { tr } from '@/i18n';
import { invokeDesktopCommand } from '@/lib/tauriBridge';
import { sharedRefresh } from '@/store/refresh';
import { useActiveVisibility } from '@/store/useRuntimeSync';
import { useWorkbenchStore } from '@/store/useWorkbenchStore';

type Grants = { screen: boolean; input: boolean };
const readPermissions = sharedRefresh(() => invokeDesktopCommand<Grants>('macos_host_permissions', { request: null }));

export function MacHostPermissions() {
  const preview = useWorkbenchStore((state) => state.captureLocalHostPreview);
  const [grants, setGrants] = useState<Grants>();
  const [pending, setPending] = useState(false);
  const [failed, setFailed] = useState(false);
  const sequence = useRef(0);
  const uiActive = useActiveVisibility();

  const refresh = useCallback(async (request?: keyof Grants) => {
    const id = ++sequence.current;
    setPending(true);
    try {
      const result = request ? await invokeDesktopCommand<Grants>('macos_host_permissions', { request }) : await readPermissions();
      if (sequence.current !== id) return;
      setFailed(false);
      setGrants(result);
    } catch {
      if (sequence.current === id) setFailed(true);
    } finally {
      if (sequence.current === id) setPending(false);
    }
  }, []);

  useEffect(() => {
    if (!uiActive) return;
    const check = () => void refresh();
    check();
    window.addEventListener('focus', check);
    return () => {
      sequence.current++;
      window.removeEventListener('focus', check);
    };
  }, [refresh, uiActive]);

  return (
    <div className="flex flex-col gap-3 rounded-md border border-vd-border bg-vd-container p-3">
      <p className="text-xs text-vd-muted">{tr('host.macPrivacyHint')}</p>
      {(['screen', 'input'] as const).map((key) => {
        const Icon = key === 'screen' ? Monitor : Keyboard;
        const name = key === 'screen' ? tr('host.macScreen') : tr('host.macAccessibility');
        return (
          <div className="flex items-center justify-between gap-3" key={key}>
            <span className="inline-flex items-center gap-2 text-[0.8125rem] font-medium text-vd-fg">
              <Icon className="h-4 w-4 shrink-0" />
              {name}
            </span>
            {grants?.[key] ? (
              <Badge tone="emerald">
                <Check className="h-3.5 w-3.5" />
                {tr('host.macGranted')}
              </Badge>
            ) : (
              <Button variant="outline" size="xs" disabled={pending} aria-label={tr('host.macAllowPermission', name)} onClick={() => void refresh(key)}>
                {tr('host.macAllow')}
              </Button>
            )}
          </div>
        );
      })}
      {failed && (
        <p role="alert" className="text-xs text-vd-error">
          {tr('host.macCheckFailed')}
        </p>
      )}
      {grants?.screen && (
        <Button variant="outline" size="xs" onClick={() => void preview()}>
          <Camera className="h-3 w-3" />
          {tr('host.refreshPreview')}
        </Button>
      )}
    </div>
  );
}

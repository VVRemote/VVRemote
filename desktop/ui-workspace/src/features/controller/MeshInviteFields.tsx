import { Input } from '@/components/ui/Primitives';
import { tr } from '@/i18n';
import { isEncryptedMeshInvite, isLegacyPlaintextMeshInvite } from '@/lib/meshInvitation';

export function MeshInviteFields({
  raw,
  idPrefix,
  passphrase,
  onPassphraseChange,
  legacyConfirmed,
  onLegacyConfirmedChange,
}: {
  raw: string;
  idPrefix: string;
  passphrase: string;
  onPassphraseChange: (value: string) => void;
  legacyConfirmed: boolean;
  onLegacyConfirmedChange: (checked: boolean) => void;
}) {
  const encrypted = isEncryptedMeshInvite(raw);
  const legacy = isLegacyPlaintextMeshInvite(raw);
  if (!encrypted && !legacy) return null;

  return (
    <div className="flex flex-col gap-2">
      <p id={`${idPrefix}-room`} className="text-xs text-vd-muted">
        {tr('connection.meshNotice')}
      </p>
      {encrypted && (
        <label className="flex flex-col gap-1 text-xs text-vd-muted">
          <span>{tr('connection.bundlePassphrase')}</span>
          <Input
            type="password"
            autoComplete="off"
            spellCheck={false}
            value={passphrase}
            onChange={(e) => onPassphraseChange(e.target.value)}
            placeholder={tr('connection.bundlePassphraseHint')}
            className="font-mono text-xs"
          />
        </label>
      )}
      {legacy && (
        <div role="alert" className="rounded-[6px] border border-vd-tertiary/50 bg-vd-tertiary/10 p-2.5 flex flex-col gap-2">
          <p className="text-xs text-vd-fg">{tr('connection.legacyWarning')}</p>
          <label className="inline-flex items-center gap-2 text-xs text-vd-fg cursor-pointer">
            <input
              type="checkbox"
              checked={legacyConfirmed}
              onChange={(e) => onLegacyConfirmedChange(e.target.checked)}
              className="accent-vd-primary"
            />
            <span>{tr('connection.legacyConfirm')}</span>
          </label>
        </div>
      )}
    </div>
  );
}

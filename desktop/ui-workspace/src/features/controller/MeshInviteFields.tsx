import { Button, Input, LiveNotice, ModalDialog } from '@/components/ui/Primitives';
import { ErrorBanner } from '@/components/ui/ErrorBanner';
import { tr } from '@/i18n';
import {
  formatMeshJoinProgress,
  hasMeshInvite,
  isEncryptedMeshInvite,
  isLegacyPlaintextMeshInvite,
  type MeshInvitePairOptions,
} from '@/lib/meshInvitationDetect';
import type { FleetDeviceCard, PairRemoteHostResult } from '@/lib/tauriBridge';
import { fromCommandError, type DisplayError } from '@/lib/uiErrors';

export type PairNotice = { text: string; isError: boolean; error?: DisplayError };

export function KeyPairModal({
  target,
  pairingKeyInput,
  onPairingKeyChange,
  passphrase,
  onPassphraseChange,
  legacyConfirmed,
  onLegacyConfirmedChange,
  statusMsg,
  onStatusMsgChange,
  onClose,
  onPaired,
  pair,
}: {
  target: FleetDeviceCard | null;
  pairingKeyInput: string;
  onPairingKeyChange: (value: string) => void;
  passphrase: string;
  onPassphraseChange: (value: string) => void;
  legacyConfirmed: boolean;
  onLegacyConfirmedChange: (checked: boolean) => void;
  statusMsg: PairNotice | null;
  onStatusMsgChange: (notice: PairNotice | null) => void;
  onClose: () => void;
  onPaired: (message: string) => void;
  pair: (deviceId: string, endpoint: string, input: string, options?: MeshInvitePairOptions) => Promise<PairRemoteHostResult>;
}) {
  return (
    <ModalDialog
      open={Boolean(target)}
      title={tr('connection.keyTitle', target?.display_name ?? '')}
      onClose={onClose}
      footer={
        <>
          <Button variant="outline" size="sm" onClick={onClose}>{tr('stream.cancel')}</Button>
          <Button
            variant="primary"
            size="sm"
            disabled={
              !pairingKeyInput.trim().startsWith('vsp://')
              || (isEncryptedMeshInvite(pairingKeyInput) && !passphrase.trim())
              || (isLegacyPlaintextMeshInvite(pairingKeyInput) && !legacyConfirmed)
            }
            onClick={() => {
              if (!target) return;
              if (hasMeshInvite(pairingKeyInput)) onStatusMsgChange({ text: tr('connection.meshJoining'), isError: false });
              void pair(target.device_id, target.endpoint, pairingKeyInput.trim(), {
                passphrase: passphrase.trim() || undefined,
                allowLegacyPlaintext: legacyConfirmed,
                onProgress: progress => onStatusMsgChange({ text: formatMeshJoinProgress(progress), isError: false }),
              }).then((res) => {
                if (res.ok) {
                  onPaired(res.message);
                  onClose();
                } else {
                  const display = fromCommandError(res, 'pair.connectFailed');
                  onStatusMsgChange({ text: display.message, isError: true, error: display });
                }
              });
            }}
          >{tr('connection.confirm')}</Button>
        </>
      }
    >
      <Input
        aria-label={tr('connection.key')}
        required aria-invalid={statusMsg?.isError}
        aria-describedby={hasMeshInvite(pairingKeyInput) ? 'pair-room pair-result' : 'pair-result'}
        maxLength={8192}
        type="password"
        autoComplete="off"
        value={pairingKeyInput}
        onChange={(e) => {
          onPairingKeyChange(e.target.value.trim());
          onLegacyConfirmedChange(false);
          onStatusMsgChange(null);
        }}
        placeholder={tr('connection.pasteKey')}
        textSize="xs"
        className="font-mono"
      />
      <MeshInviteFields
        raw={pairingKeyInput}
        idPrefix="pair"
        passphrase={passphrase}
        onPassphraseChange={onPassphraseChange}
        legacyConfirmed={legacyConfirmed}
        onLegacyConfirmedChange={onLegacyConfirmedChange}
      />
      {statusMsg?.isError && statusMsg.error ? (
        <ErrorBanner id="pair-result" error={statusMsg.error} />
      ) : (
        <LiveNotice id="pair-result" isError={statusMsg?.isError}>{statusMsg?.text}</LiveNotice>
      )}
    </ModalDialog>
  );
}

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

import { useState } from 'react';
import { Button, ModalDialog } from '@/components/ui/Primitives';
import { tr, type Message } from '@/i18n';
import type { DeviceSetting } from '@/store/workbenchTypes';

// Include inactive routes, locked settings and the collapsed experiments group.
const labels: Record<DeviceSetting, [Message, Message?]> = {
  resolution: ['stream.resolution', 'stream.routeLan'],
  fps: ['stream.fpsLimit', 'stream.routeLan'],
  bitrateKbps: ['stream.bitrate', 'stream.routeLan'],
  p2pResolution: ['stream.resolution', 'stream.routeP2p'],
  p2pFps: ['stream.fpsLimit', 'stream.routeP2p'],
  p2pBitrateKbps: ['stream.bitrate', 'stream.routeP2p'],
  relayResolution: ['stream.resolution', 'stream.routeRelay'],
  relayFps: ['stream.fpsLimit', 'stream.routeRelay'],
  relayBitrateKbps: ['stream.bitrate', 'stream.routeRelay'],
  codec: ['stream.codec'],
  displayMode: ['stream.displayMode'],
  audioOutputMode: ['stream.audio'],
  privacyScreen: ['stream.privacy'],
  privacyCurtain: ['stream.curtain'],
  asSecondary: ['stream.secondary'],
  stretchToFit: ['stream.stretch'],
  viewportMode: ['stream.viewportMode'],
  viewportZoomPercent: ['stream.viewportZoom'],
  renderCursor: ['stream.localCursor'],
  directTouch: ['stream.touch'],
  gamepadInput: ['stream.gamepad'],
  showStats: ['stream.stats'],
  streamWarnings: ['stream.warnings'],
  autoSyncClipboard: ['stream.clipboard'],
  enableHdr10: ['stream.hdr'],
  enableDuplexMic: ['stream.microphone'],
  dragDropTransfer: ['stream.dragFiles'],
  experimentRequests: ['experiments.heading'],
};

export function DeviceDefaultsDialog({
  name,
  fields,
  follow,
}: {
  name: string;
  fields: DeviceSetting[];
  follow: (selected: DeviceSetting[]) => void;
}) {
  const [open, setOpen] = useState(false);
  const [selection, setSelection] = useState<DeviceSetting[]>([]);
  const choices = (Object.keys(labels) as DeviceSetting[]).filter((field) => fields.includes(field));
  const selected = choices.filter((field) => selection.includes(field));
  const close = () => {
    setOpen(false);
    setSelection([]);
  };
  return (
    <>
      <Button variant="outline" size="sm" onClick={() => setOpen(true)} aria-haspopup="dialog">
        {choices.length ? tr('stream.manageOverrides', choices.length) : tr('stream.allFollow')}
      </Button>
      <ModalDialog
        open={open}
        title={tr(choices.length ? 'stream.followChoose' : 'stream.allFollow')}
        onClose={close}
        footer={
          choices.length ? (
            <>
              <Button variant="ghost" size="sm" className="mr-auto" onClick={() => setSelection(choices)}>
                {tr('stream.selectAll')}
              </Button>
              <Button variant="outline" size="sm" onClick={close}>
                {tr('stream.cancel')}
              </Button>
              <Button
                variant="primary"
                size="sm"
                disabled={!selected.length}
                onClick={() => {
                  follow(selected);
                  close();
                }}
              >
                {tr('stream.applyDefaults')}
              </Button>
            </>
          ) : (
            <Button variant="primary" size="sm" onClick={close}>
              {tr('connection.close')}
            </Button>
          )
        }
      >
        <p className="break-words text-sm text-vd-muted">{choices.length ? tr('stream.confirmOverwrite', name) : tr('stream.followExplanation')}</p>
        {choices.length > 0 && (
          <div role="region" aria-label={tr('stream.followChoose')} tabIndex={0} className="vd-scroll max-h-[46vh] overflow-y-auto">
            {choices.map((field) => {
              const [label, route] = labels[field];
              return (
                <label key={field} className="flex min-h-9 cursor-pointer items-center gap-2 rounded-md px-2 py-1 text-sm hover:bg-vd-high">
                  <input
                    type="checkbox"
                    className="size-4 shrink-0 accent-vd-primary"
                    checked={selected.includes(field)}
                    onChange={(event) => setSelection(event.target.checked ? [...selected, field] : selected.filter((key) => key !== field))}
                  />
                  {route ? tr('stream.routeSetting', tr(route), tr(label)) : tr(label)}
                </label>
              );
            })}
          </div>
        )}
      </ModalDialog>
    </>
  );
}

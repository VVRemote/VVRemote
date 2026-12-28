import type { StoreApi } from 'zustand';
import { Channel } from '@tauri-apps/api/core';
import { invokeDesktopCommand, type FleetDeviceCard, type NatDiagnosticsReport } from '@/lib/tauriBridge';
import type { PeerReady } from '@/lib/tauriCommandArgs';
import { retainSnapshot } from './refresh';
import type { WorkbenchStore } from './workbenchTypes';

type Target = Pick<PeerReady, 'ed25519_pubkey_hex' | 'endpoint'>;
interface WarmReport {
  rtt_ms: Record<string, number>;
  catalogs: Record<string, PeerReady['catalog']>;
  targets: Record<string, Target>;
  nat: NatDiagnosticsReport | null;
}

function matches(request: Target, target?: Target) {
  return target?.endpoint === request.endpoint
    && target.ed25519_pubkey_hex?.toLowerCase() === request.ed25519_pubkey_hex.toLowerCase();
}

export async function prewarmPeers(
  store: StoreApi<WorkbenchStore>, fleet: FleetDeviceCard[], current: () => boolean, synced: Set<string>,
) {
  if (!current() || !store.getState().prewarmEnabled) return;
  const pending = new Map(fleet
    .filter(d => d.paired && !d.is_self_host && d.ed25519_pubkey_hex && d.endpoint)
    .map(d => [d.device_id, d]));
  // Invalidate permanently for this batch even if the same address or key
  // later reappears. The next discovery will establish a fresh set of peers.
  const stop = store.subscribe((state, previous) => {
    if (!pending.size || (state.fleet === previous.fleet && state.runningAppIds === previous.runningAppIds)) return;
    const cards = new Map(state.fleet.map(d => [d.device_id, d]));
    for (const [id, request] of pending) {
      const live = cards.get(id);
      if (!live?.paired || live.is_self_host || !matches(request, live)) {
        pending.delete(id);
      } else if (state.runningAppIds[id] !== previous.runningAppIds[id] || live.display_name !== request.display_name
        || retainSnapshot(request.apps, live.apps) !== request.apps) {
        // A cache hit has no channel notification. Protect newer app state
        // from the final report without throwing away this route's RTT.
        synced.add(id);
      }
    }
  });

  function publish(report: WarmReport) {
    if (!current() || !store.getState().prewarmEnabled) return;
    store.setState(state => {
      const running = { ...state.runningAppIds };
      const cards = state.fleet.map(card => {
        const id = card.device_id;
        const request = pending.get(id);
        if (!request || !card.paired || card.is_self_host || !matches(request, card)
          || !matches(request, report.targets[id])) return card;
        const catalog = synced.has(id) ? undefined : report.catalogs[id];
        const rtt = report.rtt_ms[id];
        if (!catalog && rtt === undefined) return card;
        if (catalog) {
          // The final report repeats streamed catalogs. A newer manual
          // device refresh must win over that duplicate.
          pending.delete(id);
          if (catalog.running_app_id > 0) running[id] = catalog.running_app_id;
          else delete running[id];
        }
        return retainSnapshot(card, {
          ...card, rtt_ms: rtt ?? card.rtt_ms,
          display_name: catalog?.name || card.display_name, apps: catalog?.apps ?? card.apps,
        });
      });
      const runningAppIds = retainSnapshot(state.runningAppIds, running);
      const natDiagnostics = retainSnapshot(state.natDiagnostics, report.nat ?? state.natDiagnostics);
      const changed = cards.some((card, index) => card !== state.fleet[index]);
      return !changed && runningAppIds === state.runningAppIds && natDiagnostics === state.natDiagnostics
        ? state : { fleet: changed ? cards : state.fleet, runningAppIds, natDiagnostics };
    });
  }

  let onPeer: Channel<PeerReady> | undefined;
  try {
    if ('__TAURI_INTERNALS__' in window) {
      onPeer = new Channel<PeerReady>(peer => {
        const id = peer.device_id;
        if (!pending.has(id)) return;
        publish({ targets: { [id]: peer }, rtt_ms: { [id]: peer.rtt_ms }, catalogs: { [id]: peer.catalog }, nat: null });
      });
    }
    const report = await invokeDesktopCommand<WarmReport>('prewarm_controller_peers', { onPeer });
    // Legacy bridge mocks have no Channel or target map. Native reports must
    // carry the route and key actually used, not just a reusable device ID.
    publish({ ...report, targets: report.targets ?? (onPeer ? {} : Object.fromEntries(pending)) });
  } finally {
    stop();
    if (onPeer) onPeer.onmessage = () => {};
  }
}

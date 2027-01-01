import { tr } from '@/i18n';

export interface MeshInviteParseOptions {
  passphrase?: string;
  allowLegacyPlaintext?: boolean;
}

export type MeshJoinPhase = 'applying_config' | 'starting_mesh' | 'syncing_routes' | 'discovering_peer' | 'pairing_rpc';

export interface MeshJoinProgress {
  phase: MeshJoinPhase;
  elapsedMs: number;
}

export interface MeshInvitePairOptions extends MeshInviteParseOptions {
  onProgress?: (progress: MeshJoinProgress) => void;
}

export const isEncryptedMeshInvite = (s: string) => s.trim().startsWith('vsp://') && /[?&]bundle=/.test(s);
export const isLegacyPlaintextMeshInvite = (s: string) =>
  s.trim().startsWith('vsp://') && /[?&](?:mesh|room|secret|peers)=/.test(s) && !/[?&]bundle=/.test(s);
export const hasMeshInvite = (s: string) => isEncryptedMeshInvite(s) || isLegacyPlaintextMeshInvite(s);

export function formatMeshJoinProgress(progress: MeshJoinProgress): string {
  const sec = String(Math.floor(progress.elapsedMs / 1000));
  switch (progress.phase) {
    case 'applying_config': return tr('connection.meshPhaseApplying', sec);
    case 'starting_mesh': return tr('connection.meshPhaseStarting', sec);
    case 'syncing_routes': return tr('connection.meshPhaseSyncing', sec);
    case 'discovering_peer': return tr('connection.meshPhaseDiscovering', sec);
    case 'pairing_rpc': return tr('connection.meshPhasePairing', sec);
  }
}

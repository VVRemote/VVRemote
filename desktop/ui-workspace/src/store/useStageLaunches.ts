import { stageLaunches } from './stageSessions';
import { useWorkbenchStore } from './useWorkbenchStore';

export function useStageLaunches() {
  const pending = useWorkbenchStore(s => s.pendingLaunches);
  const sessions = useWorkbenchStore(s => s.stageStatus?.active_sessions?.length ? s.stageStatus.active_sessions : null);
  const fleet = useWorkbenchStore(s => s.stageStatus?.active_sessions?.some(entry => entry.phase === 'handshaking')
    ? s.fleet : null);
  return stageLaunches(pending, sessions ?? [], fleet ?? []);
}

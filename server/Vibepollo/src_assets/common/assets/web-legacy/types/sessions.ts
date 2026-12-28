// The classic UI does not require the encoder probe flag in its status response.
export interface SessionStatus {
  activeSessions: number;
  appRunning: boolean;
  appName: string;
  paused: boolean;
  status: boolean;
}

export type {
  ActiveSession,
  ActiveSessionsResponse,
  RTSPSession,
  SessionDetail,
  SessionEvent,
  SessionHistoryResponse,
  SessionSample,
  SessionSummary,
  WebRTCSession,
} from '../../web/types/sessions.ts';

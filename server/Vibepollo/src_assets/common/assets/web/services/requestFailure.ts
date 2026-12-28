import { ApiError } from '@/api/client';

// Only ApiError's translated category is safe to add to a user-facing action.
// Raw payloads and browser exceptions may contain paths or request details.
export function requestFailure(cause: unknown, action: string): string {
  if (!(cause instanceof ApiError) || cause.messageKey === 'auth.request_failed') return action;
  return `${action} ${cause.message}`;
}

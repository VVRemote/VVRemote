import type { UiText } from '@/i18n';
import type { DisplayError } from '@/lib/uiErrors';

export interface TransferQueueItem {
  id: string;
  name: string | UiText;
  detail: UiText;
  done: boolean;
  failed?: boolean;
  error?: DisplayError;
}

export const MAX_CONCURRENT_FILE_UPLOADS = 4;

/**
 * Shared FIFO bounded-concurrency task queue so multi-file picks and
 * drag-and-drop batches saturate a pooled QUIC session without serializing
 * or opening unbounded parallel IPC calls.
 */
export class BoundedTaskQueue {
  private active = 0;
  private readonly pending: Array<() => void> = [];
  private readonly limit: number;

  constructor(limit = MAX_CONCURRENT_FILE_UPLOADS) {
    this.limit = Math.max(1, Math.floor(limit));
  }

  enqueue<T>(task: () => Promise<T>): Promise<T> {
    return new Promise<T>((resolve, reject) => {
      const run = () => {
        this.active += 1;
        Promise.resolve()
          .then(task)
          .then(resolve, reject)
          .finally(() => {
            this.active -= 1;
            const next = this.pending.shift();
            if (next) next();
          });
      };
      if (this.active < this.limit) {
        run();
      } else {
        this.pending.push(run);
      }
    });
  }
}

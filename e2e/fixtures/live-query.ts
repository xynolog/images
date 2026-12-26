import { readyValue } from '@xynolog/sdk';
import type { CacheObservable, CacheState } from '@xynolog/sdk';

/**
 * Holds a live query open, as an app holds it while it shows what the query
 * says, and gives a reading of it: its value now, or `undefined` until it is
 * answered. Reading a query that failed throws why. It stays open until its
 * client is disposed.
 */
export function show<T>(query: CacheObservable<T>): () => T | undefined {
  let state: CacheState<T> = { status: 'pending' };
  query.subscribe((next) => {
    state = next;
  });
  return () => {
    if (state.status === 'failed') throw state.error;
    return readyValue(state);
  };
}

import {
  EMPTY_LINK_LIST,
  type ErrorCode,
  type LinkList,
  type LinkListAction,
  linkListReducer,
  linksToStart,
  linkToOpen,
  type SourceInfo,
} from '@ask2clip/core';
import { invoke } from '@tauri-apps/api/core';
import { useCallback, useEffect, useReducer, useRef, useState } from 'react';

interface LinkListHandlers {
  /** What an earlier lookup found for this very link. */
  known: (url: string) => SourceInfo | undefined;
  /** A video of the list is ready. */
  onReady: (info: SourceInfo) => void;
  /** The one of the list that is to be shown. */
  onOpen: (info: SourceInfo) => void;
}

/** Looks up a list of links and says how far each one is. */
export function useLinkList(handlers: LinkListHandlers) {
  const [list, dispatch] = useReducer(linkListReducer, EMPTY_LINK_LIST);
  /** Picture tokens by link. */
  const [pictures, setPictures] = useState<Record<string, string>>({});
  const listRef = useRef<LinkList>(list);
  listRef.current = list;
  const handlersRef = useRef(handlers);
  handlersRef.current = handlers;
  const infosRef = useRef(new Map<string, SourceInfo>());
  const askedRef = useRef(new Set<string>());
  const pictureQueueRef = useRef<Promise<void>>(Promise.resolve());

  useEffect(() => {
    for (const { id, url } of linksToStart(list)) {
      dispatch({ type: 'start', id });
      invoke<SourceInfo>('probe_source', {
        requestId: `link_${id}_${Date.now()}`,
        url,
        sourceKey: null,
      }).then(
        (info) => {
          // The list may have been cleared in the meantime.
          if (!listRef.current.rows.some((row) => row.id === id)) return;
          infosRef.current.set(info.source_key, info);
          handlersRef.current.onReady(info);
          dispatch({ type: 'ready', id, sourceKey: info.source_key });
        },
        (err: unknown) => {
          const { code } = (err ?? {}) as { code?: ErrorCode };
          dispatch({ type: 'failed', id, errorCode: code ?? 'INTERNAL_STATE_ERROR' });
        },
      );
    }
  }, [list]);

  useEffect(() => {
    const row = linkToOpen(list);
    if (!row?.sourceKey) return;
    dispatch({ type: 'opened' });
    const info = infosRef.current.get(row.sourceKey);
    if (info) handlersRef.current.onOpen(info);
  }, [list]);

  // `lookup_picture` takes one at a time.
  useEffect(() => {
    for (const { url, state } of list.rows) {
      if (state === 'ready' || askedRef.current.has(url)) continue;
      askedRef.current.add(url);
      pictureQueueRef.current = pictureQueueRef.current.then(() =>
        invoke<string | null>('lookup_picture', { url })
          .then((token) => {
            if (token) setPictures((prev) => ({ ...prev, [url]: token }));
          })
          .catch(() => {}),
      );
    }
  }, [list.rows]);

  const load = useCallback((urls: readonly string[], leftOut = 0) => {
    const links = urls.map((url) => {
      const info = handlersRef.current.known(url);
      if (info) infosRef.current.set(info.source_key, info);
      return { url, sourceKey: info?.source_key };
    });
    const action: LinkListAction = { type: 'load', links, leftOut };
    for (const row of linkListReducer(listRef.current, action).rows) {
      const info = row.latest && row.sourceKey ? infosRef.current.get(row.sourceKey) : undefined;
      if (info) handlersRef.current.onReady(info);
    }
    dispatch(action);
  }, []);

  const retryAllFailed = useCallback(() => dispatch({ type: 'retry_all' }), []);

  return { list, pictures, load, retryAllFailed, dispatch };
}

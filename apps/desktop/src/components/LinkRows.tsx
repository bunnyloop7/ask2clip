import {
  errorGuidance,
  failedLinkCount,
  type LinkList,
  type LinkRow,
  type Locale,
  linkProgress,
  type MessageCatalog,
} from '@ask2clip/core';

export interface PendingLinkRowProps {
  row: LinkRow;
  picture?: string;
  locale: Locale;
  t: MessageCatalog;
  onRetry: () => void;
  onRemove: () => void;
}

/** A link that has no video to show yet. */
export function PendingLinkRow({
  row,
  picture,
  locale,
  t,
  onRetry,
  onRemove,
}: PendingLinkRowProps) {
  const failed = row.state === 'failed';
  const [label, tone] = failed
    ? [t.candidateStatusFailed, 'badge-danger']
    : row.state === 'looking'
      ? [t.candidateStatusProbing, 'badge-accent']
      : [t.linkStateWaiting, ''];
  return (
    <div className="clip-row">
      <span className="candidate-picture">
        {picture && <img className="thumb-sm" src={picture} alt="" />}
      </span>
      <span className="candidate-text">
        <strong className="ellipsis" title={row.url}>
          {row.url}
        </strong>
        {row.errorCode && (
          <span className="warn">{errorGuidance(row.errorCode, locale).cause}</span>
        )}
      </span>
      <span className={`badge ${tone}`}>{label}</span>
      {failed && (
        <>
          <button type="button" className="btn-sm" onClick={onRetry}>
            {t.jobRetry}
          </button>
          <button
            type="button"
            className="btn-sm"
            aria-label={t.removeClip}
            title={t.removeClip}
            onClick={onRemove}
          >
            ×
          </button>
        </>
      )}
    </div>
  );
}

export interface LinkListStatusProps {
  list: LinkList;
  t: MessageCatalog;
  onStop: () => void;
  onDismiss: () => void;
  onRetryAllFailed: () => void;
}

/** How far the list is, and what of it was left out. */
export function LinkListStatus({
  list,
  t,
  onStop,
  onDismiss,
  onRetryAllFailed,
}: LinkListStatusProps) {
  const { running, loaded, total } = linkProgress(list);
  const failed = failedLinkCount(list);
  return (
    <>
      {running && (
        <div className="row">
          <span className="muted" role="status">
            {t.linkProgress.replace('{done}', String(loaded)).replace('{total}', String(total))}
          </span>
          <button type="button" className="btn-sm" onClick={onStop}>
            {t.stopBoardBtn}
          </button>
        </div>
      )}
      {failed >= 2 && (
        <div className="row">
          <button type="button" className="btn-sm" onClick={onRetryAllFailed}>
            {t.linkRetryAllFailed.replace('{n}', String(failed))}
          </button>
        </div>
      )}
      {list.leftOut > 0 && (
        <div className="row">
          <span className="warn" role="status">
            {t.linksLeftOut.replace('{n}', String(list.leftOut))}
          </span>
          <button
            type="button"
            className="btn-sm"
            aria-label={t.close}
            title={t.close}
            onClick={onDismiss}
          >
            ×
          </button>
        </div>
      )}
    </>
  );
}

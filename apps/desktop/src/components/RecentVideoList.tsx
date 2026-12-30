import { type Bootstrap, formatDurationSeconds, type MessageCatalog } from '@ask2clip/core';
import { mediaUrlForToken } from './TrimTimeline';

/** A video that was open in this run, with the range it had when it was left. Never stored. */
export interface RecentVideo {
  sourceKey: string;
  url: string;
  title: string;
  channel: string | null;
  durationMs: number;
  thumbToken: string | null;
  inMs: number;
  outMs: number;
}

interface RecentVideoListProps {
  os: Bootstrap['os'];
  videos: readonly RecentVideo[];
  t: MessageCatalog;
  onOpen: (video: RecentVideo) => void;
  onClear: () => void;
}

export function RecentVideoList({ os, videos, t, onOpen, onClear }: RecentVideoListProps) {
  // `tabIndex`: WebKit leaves buttons out of the Tab order unless told otherwise.
  return (
    <div className="recent-videos">
      <div className="header-row">
        <span className="field-label">{t.recentVideos}</span>
        <button type="button" className="btn-ghost btn-sm" tabIndex={0} onClick={onClear}>
          {t.clearRecentVideos}
        </button>
      </div>
      <div className="wb-scroll-list">
        {videos.map((video) => (
          <button
            key={video.sourceKey}
            type="button"
            className="candidate-open"
            tabIndex={0}
            title={video.title}
            onClick={() => onOpen(video)}
          >
            <span className="candidate-picture">
              {video.thumbToken && (
                <img className="thumb-sm" src={mediaUrlForToken(os, video.thumbToken)} alt="" />
              )}
            </span>
            <span className="candidate-text">
              <span className="ellipsis">{video.title}</span>
              <span className="muted ellipsis">{video.channel}</span>
            </span>
            <span className="badge mono">{formatDurationSeconds(video.durationMs)}</span>
          </button>
        ))}
      </div>
    </div>
  );
}

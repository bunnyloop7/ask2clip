import { BoardClipsCard, type BoardClipsCardProps } from './BoardClipsCard';
import { BoardExportBar, type BoardExportBarProps } from './BoardExportBar';
import { BoardExportSettings, type BoardExportSettingsProps } from './BoardExportSettings';
import { JobList, type JobListProps } from './JobList';

interface BoardRailProps {
  clips: BoardClipsCardProps;
  /** `null` as long as there is no board. */
  settings: BoardExportSettingsProps | null;
  exportBar: BoardExportBarProps | null;
  jobs: JobListProps;
}

/** The right column: the clips, the export settings with the jobs, and [Export] at the end. */
export function BoardRail({ clips, settings, exportBar, jobs }: BoardRailProps) {
  return (
    <aside className="wb-rail">
      <BoardClipsCard {...clips} />
      <div className="wb-rail-middle">
        {settings && <BoardExportSettings {...settings} />}
        <JobList {...jobs} />
      </div>
      {exportBar && <BoardExportBar {...exportBar} />}
    </aside>
  );
}

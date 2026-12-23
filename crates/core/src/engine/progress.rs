//! Progress lines of `yt-dlp` and `ffmpeg` (docs/02 §2.4, docs/03 §3.3).

/// A line that the download arguments of [`super::ytdlp`] make `yt-dlp` print.
#[derive(Debug, Clone, PartialEq)]
pub enum DownloadLine {
    Received(Received),
    /// Always the last line. Without it the download is not complete.
    Finished {
        format_id: String,
        extension: String,
    },
}

/// Counts one file. Video and audio usually come as two files, one after the other.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Received {
    pub bytes: u64,
    pub total: Option<u64>,
    /// HLS formats only have this one.
    pub estimated_total: Option<u64>,
    pub bytes_per_second: Option<f64>,
    pub seconds_left: Option<f64>,
}

impl DownloadLine {
    /// `None` for any other line.
    pub fn parse(line: &str) -> Option<Self> {
        let line = line.trim_end();
        if let Some(rest) = line.strip_prefix("A2CF ") {
            let (format_id, extension) = rest.rsplit_once(' ')?;
            // The extension becomes part of a file name.
            let is_plain = extension.bytes().all(|b| b.is_ascii_alphanumeric());
            return (is_plain && !extension.is_empty()).then(|| Self::Finished {
                format_id: format_id.to_owned(),
                extension: extension.to_owned(),
            });
        }
        let mut fields = line.strip_prefix("A2CP ")?.split(' ').map(|field| {
            // `NA` for unknown.
            let number = field.parse::<f64>().ok();
            number.filter(|number| number.is_finite() && *number >= 0.0)
        });
        let mut next = || fields.next();
        let (bytes, total, estimate) = (next()?, next()?, next()?);
        let (speed, seconds_left) = (next()?, next()?);
        Some(Self::Received(Received {
            bytes: bytes? as u64,
            total: total.map(|bytes| bytes as u64),
            estimated_total: estimate.map(|bytes| bytes as u64),
            bytes_per_second: speed,
            seconds_left,
        }))
    }
}

/// Turns the counts of several files into one share that never goes back.
#[derive(Debug, Clone)]
pub struct DownloadProgress {
    /// Sizes from the lookup, in the order of the download.
    expected: Vec<Option<u64>>,
    file: usize,
    finished_files: u64,
    bytes: u64,
    share: f64,
}

impl DownloadProgress {
    pub fn new(expected: Vec<Option<u64>>) -> Self {
        Self {
            expected,
            file: 0,
            finished_files: 0,
            bytes: 0,
            share: 0.0,
        }
    }

    /// From 0 to 1. `None` while a size is unknown.
    pub fn update(&mut self, line: &Received) -> Option<f64> {
        if line.bytes < self.bytes && self.file + 1 < self.expected.len() {
            self.file += 1;
            self.finished_files += self.bytes;
        }
        self.bytes = line.bytes;

        let expected = self.expected.get(self.file).copied().flatten();
        let total = line.total.or(line.estimated_total).or(expected)?;
        let later = self.expected.iter().skip(self.file + 1).copied();
        let later = later.sum::<Option<u64>>()?;
        let received = self.finished_files + self.bytes;
        let all = self.finished_files + total.max(self.bytes) + later;
        if all > 0 {
            self.share = self.share.max(received as f64 / all as f64);
        }
        Some(self.share)
    }
}

/// One block of `ffmpeg -progress`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Encoded {
    /// Stays at 0 while streams are only copied.
    pub out_time_us: u64,
    pub total_size: u64,
    pub is_last: bool,
}

impl Encoded {
    /// From 0 to 1. Only for encoding, see `out_time_us`.
    pub fn share(&self, planned_us: u64) -> f64 {
        if self.is_last || planned_us == 0 {
            return 1.0;
        }
        (self.out_time_us as f64 / planned_us as f64).min(1.0)
    }
}

/// Collects the lines of `ffmpeg -progress` into blocks.
#[derive(Debug, Clone, Default)]
pub struct EncodeProgress(Encoded);

impl EncodeProgress {
    /// Returns a block with its last line.
    pub fn line(&mut self, line: &str) -> Option<Encoded> {
        let (key, value) = line.trim().split_once('=')?;
        // `N/A` or a negative number before the first frame.
        let number = || value.trim().parse().unwrap_or(0);
        match key {
            "out_time_us" => self.0.out_time_us = number(),
            "total_size" => self.0.total_size = number(),
            "progress" => {
                self.0.is_last = value == "end";
                return Some(self.0);
            }
            _ => {}
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn received(line: &str) -> Received {
        match DownloadLine::parse(line) {
            Some(DownloadLine::Received(received)) => received,
            other => panic!("{line}: {other:?}"),
        }
    }

    #[test]
    fn download_lines() {
        let known = received("A2CP 1024 2048 NA 512.5 2\r\n");
        assert_eq!((known.bytes, known.total), (1024, Some(2048)));
        assert_eq!(known.estimated_total, None);
        assert_eq!(known.bytes_per_second, Some(512.5));
        assert_eq!(known.seconds_left, Some(2.0));
        // HLS: no total, decimals everywhere.
        let hls = received("A2CP 262144 NA 4194304.7 1048576.25 0.53");
        assert_eq!((hls.total, hls.estimated_total), (None, Some(4_194_304)));
        assert_eq!(hls.seconds_left, Some(0.53));

        let finished = |format_id: &str, extension: &str| {
            Some(DownloadLine::Finished {
                format_id: format_id.to_owned(),
                extension: extension.to_owned(),
            })
        };
        assert_eq!(
            DownloadLine::parse("A2CF 137+140 mp4"),
            finished("137+140", "mp4")
        );
        assert_eq!(
            DownloadLine::parse("A2CF hls 720p mkv\n"),
            finished("hls 720p", "mkv")
        );

        for line in [
            "",
            "[download] 50 %",
            "A2CP",
            "A2CP NA NA NA NA NA",
            "A2CP 1 2 3 4",
            "A2CP -5 2 3 4 5",
            "A2CP inf 2 3 4 5",
            "A2CF mp4",
            "A2CF 137 ../mp4",
            "A2CF 137 ",
        ] {
            assert_eq!(DownloadLine::parse(line), None, "{line}");
        }
    }

    #[test]
    fn two_files_count_as_one_download() {
        let mut progress = DownloadProgress::new(vec![Some(900), Some(100)]);
        let mut share = |line| progress.update(&received(line));
        assert_eq!(share("A2CP 0 900 NA NA NA"), Some(0.0));
        assert_eq!(share("A2CP 450 900 NA NA NA"), Some(0.45));
        assert_eq!(share("A2CP 900 900 NA NA NA"), Some(0.9));
        // The audio starts at 0 again.
        assert_eq!(share("A2CP 0 100 NA NA NA"), Some(0.9));
        assert_eq!(share("A2CP 50 100 NA NA NA"), Some(0.95));
        assert_eq!(share("A2CP 100 100 NA NA NA"), Some(1.0));
    }

    #[test]
    fn downloads_without_known_sizes() {
        // The size of the audio is missing until its own lines give it.
        let mut progress = DownloadProgress::new(vec![Some(900), None]);
        assert_eq!(progress.update(&received("A2CP 900 900 NA NA NA")), None);
        let audio = progress.update(&received("A2CP 50 100 NA NA NA"));
        assert_eq!(audio, Some(0.95));

        // A growing estimate does not move the bar back.
        let mut progress = DownloadProgress::new(vec![None]);
        assert_eq!(progress.update(&received("A2CP 50 NA NA NA NA")), None);
        let mut share = |line| progress.update(&received(line));
        assert_eq!(share("A2CP 50 NA 100 NA NA"), Some(0.5));
        assert_eq!(share("A2CP 60 NA 200 NA NA"), Some(0.5));
        // More than was announced.
        assert_eq!(share("A2CP 250 NA 200 NA NA"), Some(1.0));
    }

    #[test]
    fn encoding_blocks() {
        let mut progress = EncodeProgress::default();
        let mut read = |text: &str| -> Vec<_> {
            text.lines()
                .filter_map(|line| progress.line(line))
                .collect()
        };
        let blocks = read(
            "frame=0\nout_time_us=N/A\ntotal_size=48\nprogress=continue\n\
             frame=30\nout_time_us=1000000\ntotal_size=9000\nspeed=2.1x\nprogress=continue\n\
             out_time_us=1990000\ntotal_size=12000\nprogress=end\n",
        );
        let shares: Vec<_> = blocks.iter().map(|block| block.share(2_000_000)).collect();
        assert_eq!(shares, [0.0, 0.5, 1.0]);
        assert_eq!(blocks[1].total_size, 9000);
        assert_eq!(blocks[1].share(500_000), 1.0);
        assert_eq!(read("Press [q] to stop\nout_time_us=-23219\n"), []);
    }
}

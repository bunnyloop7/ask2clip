//! docs/03 §3.3 and docs/02 §6.2, `ffmpeg`. Filter graphs consist of fixed text and numbers only.

use std::path::Path;

use super::ffprobe::{ColorTags, MediaInfo};
use super::{Args, from_us as seconds};
use crate::edl::Fit;
use crate::geometry::{
    CropArea, Ratio, blur_radius, contain, cover, crop_area, display_ratio, output_size,
};
use crate::time::{Fade, FrameRate, HeldFrame, PreciseCut, Retime, Speed};

/// A tick that fits all allowed frame rates.
const TIME_BASE: &str = "1:120000";
const TIME_SCALE: &str = "120000";
/// Untagged video is BT.709 from this short edge on.
const HD_EDGE: u32 = 720;
const PROXY_EDGE: (u32, u32) = (144, 720);

const TO_BT709: &str = "out_color_matrix=bt709:out_range=tv";
const BT709_TAGS: &str =
    "setparams=color_primaries=bt709:color_trc=bt709:colorspace=bt709:range=tv";
const HDR_TO_SDR: &str = "zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,\
    tonemap=tonemap=hable:desat=0,zscale=t=bt709:m=bt709:r=tv,format=yuv420p,";
const RESTART: &str = "setpts=PTS-STARTPTS";
const RESTART_AUDIO: &str = "asetpts=PTS-STARTPTS";
/// Repeats the last frame up to five times. If more are missing, the source is incomplete and the
/// output has too few frames.
const HOLD_END: &str = "tpad=stop_mode=clone:stop=5";

/// How the colours of a source become BT.709.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Color {
    Tagged,
    AssumeBt601,
    AssumeBt709,
    /// Needs `zscale` and `tonemap`.
    Hdr,
}

impl Color {
    /// `None` for HDR video that does not say how to convert it.
    pub fn of(tags: &ColorTags, short_edge: u32) -> Option<Self> {
        let is_wide = |tag: &Option<String>| tag.as_ref().is_some_and(|t| t.starts_with("bt2020"));
        match tags.transfer.as_deref() {
            Some("smpte2084" | "arib-std-b67") => {
                (tags.matrix.is_some() && tags.primaries.is_some()).then_some(Self::Hdr)
            }
            None if is_wide(&tags.matrix) || is_wide(&tags.primaries) => None,
            _ if tags.matrix.is_some() => Some(Self::Tagged),
            _ if short_edge >= HD_EDGE => Some(Self::AssumeBt709),
            _ => Some(Self::AssumeBt601),
        }
    }

    /// Goes in front of all other filters.
    fn first(self) -> &'static str {
        if self == Self::Hdr { HDR_TO_SDR } else { "" }
    }

    /// Options for `scale`, always with their names.
    fn options(self) -> String {
        match self {
            Self::Tagged | Self::Hdr => TO_BT709.to_owned(),
            Self::AssumeBt601 => format!("in_color_matrix=bt601:{TO_BT709}"),
            Self::AssumeBt709 => format!("in_color_matrix=bt709:{TO_BT709}"),
        }
    }
}

/// A file that is encoded again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Source<'a> {
    pub file: &'a Path,
    /// As shown on screen.
    pub shape: Ratio,
    pub short_edge: u32,
    pub color: Color,
    pub has_audio: bool,
    pub is_mono: bool,
    /// Only for precise cuts. `shape` and `short_edge` are those of this part.
    pub crop: Option<CropArea>,
    /// Only for precise cuts and GIFs.
    pub retime: Option<Retime>,
    /// Only for precise cuts.
    pub fade: Fade,
}

/// Whether the sound that a cut takes has a single channel.
fn is_mono(info: &MediaInfo) -> bool {
    info.audio.first().and_then(|audio| audio.channels) == Some(1)
}

/// For cuts without a size limit. The AAC encoder of FFmpeg 9.1 never ends if it has to give a
/// single channel 192k and the sound sets in after silence.
fn audio_rate(is_mono: bool) -> &'static str {
    if is_mono { "128k" } else { "192k" }
}

impl<'a> Source<'a> {
    /// `None` if there is no picture or its colours are unknown.
    pub fn new(file: &'a Path, info: &MediaInfo) -> Option<Self> {
        let video = info.video.first()?;
        let short_edge = video.size.0.min(video.size.1);
        Some(Self {
            file,
            shape: display_ratio(video.size, video.pixel_ratio, video.rotation)?,
            short_edge,
            color: Color::of(&video.colors, short_edge)?,
            has_audio: !info.audio.is_empty(),
            is_mono: is_mono(info),
            crop: None,
            retime: None,
            fade: Fade::NONE,
        })
    }

    /// The same, saved at `speed`.
    pub fn at_speed(self, info: &MediaInfo, speed: Speed) -> Self {
        let average = info.video.first().map_or((0, 0), |v| v.average_rate);
        Self {
            retime: Retime::new(speed, average),
            ..self
        }
    }

    /// The same, with a soft start and end.
    pub fn faded(self, fade: Fade) -> Self {
        Self { fade, ..self }
    }

    /// The frames and microseconds of the file that a precise cut writes.
    pub fn output_length(&self, cut: &PreciseCut) -> (u64, u64) {
        self.retimed(cut)
            .map_or((cut.frames, cut.length_us), |Retime { speed, rate }| {
                let length_us = speed.output_length(cut.length_us);
                (rate.frames_us(length_us), length_us)
            })
    }

    /// `retime` for this cut. A held frame has its own rate, which is kept.
    fn retimed(&self, cut: &PreciseCut) -> Option<Retime> {
        self.retime.map(|retime| Retime {
            rate: cut.held.map_or(retime.rate, |held| held.rate),
            ..retime
        })
    }

    /// The same if the picture has the shape `ratio` already.
    pub fn cropped(self, info: &MediaInfo, ratio: Ratio, position: u16) -> Option<Self> {
        let video = info.video.first()?;
        let turned = |(a, b)| {
            if video.rotation.rem_euclid(180) == 90 {
                (b, a)
            } else {
                (a, b)
            }
        };
        let pixel_ratio = turned(video.pixel_ratio);
        let Some(crop) = crop_area(turned(video.size), pixel_ratio, ratio, position) else {
            return Some(self);
        };
        Some(Self {
            shape: display_ratio((crop.width, crop.height), pixel_ratio, 0)?,
            short_edge: crop.width.min(crop.height),
            crop: Some(crop),
            ..self
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoder {
    Libx264,
    Nvenc,
    Qsv,
    Amf,
    MediaFoundation,
    VideoToolbox,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Export,
    /// A part of a composite. The picture is not encoded again after this.
    Clip,
    Proxy,
}

impl Encoder {
    pub const ALL: [Self; 6] = [
        Self::Libx264,
        Self::Nvenc,
        Self::Qsv,
        Self::Amf,
        Self::MediaFoundation,
        Self::VideoToolbox,
    ];

    /// The name that FFmpeg uses.
    pub fn name(self) -> &'static str {
        match self {
            Self::Libx264 => "libx264",
            Self::Nvenc => "h264_nvenc",
            Self::Qsv => "h264_qsv",
            Self::Amf => "h264_amf",
            Self::MediaFoundation => "h264_mf",
            Self::VideoToolbox => "h264_videotoolbox",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|encoder| encoder.name() == name)
    }

    pub fn probe_args(self, output: &Path) -> Args {
        Args::new(["-nostdin", "-hide_banner", "-v", "error", "-y"])
            .with([
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=256x144:rate=24:duration=0.5",
            ])
            .with(["-frames:v", "12"])
            .encoder(self, Purpose::Export)
            .output(output)
    }

    fn options(self, purpose: Purpose) -> &'static str {
        let is_proxy = purpose == Purpose::Proxy;
        match self {
            Self::Libx264 => match purpose {
                Purpose::Export => "-preset veryfast -crf 18",
                Purpose::Clip => "-preset veryfast -crf 16",
                Purpose::Proxy => "-preset ultrafast -crf 26",
            },
            // The same quality and size as libx264 above, measured with VMAF.
            Self::Nvenc => match purpose {
                Purpose::Export => "-preset p4 -rc vbr -cq 27 -b:v 0",
                Purpose::Clip => "-preset p4 -rc vbr -cq 25 -b:v 0",
                Purpose::Proxy => "-preset p1 -rc vbr -cq 28 -b:v 0",
            },
            Self::Qsv if is_proxy => "-global_quality 28",
            Self::Qsv => "-global_quality 20",
            Self::Amf if is_proxy => "-rc cqp -qp_i 28 -qp_p 30",
            Self::Amf => "-rc cqp -qp_i 18 -qp_p 20",
            Self::MediaFoundation if is_proxy => "-rate_control quality -quality 60",
            Self::MediaFoundation => "-rate_control quality -quality 80",
            Self::VideoToolbox if is_proxy => "-q:v 45",
            Self::VideoToolbox => "-q:v 65",
        }
    }
}

/// Copies the streams into another container without the title, chapters and tags. For saving a
/// whole video, for playing an MKV file as WebM and for turning an MPEG-TS file into MP4.
pub fn copy(source: &Path, output: &Path) -> Args {
    first_streams(common().option("-i", source))
        .with(["-c", "copy"])
        .output(output)
}

/// Copies the streams from the key frame before `from_us`, which counts from the start of the file.
pub fn fast_cut(source: &Path, from_us: u64, length_us: u64, output: &Path) -> Args {
    let input = common()
        .option("-ss", seconds(from_us))
        .option("-i", source)
        .option("-t", seconds(length_us));
    first_streams(input)
        .with(["-c", "copy", "-avoid_negative_ts", "make_zero"])
        .output(output)
}

pub fn precise_cut(source: &Source, cut: &PreciseCut, encoder: Encoder, output: &Path) -> Args {
    precise_cut_with_audio(source, cut, encoder, None, output)
}

pub fn precise_cut_with_audio(
    source: &Source,
    cut: &PreciseCut,
    encoder: Encoder,
    audio_norm_filter: Option<&str>,
    output: &Path,
) -> Args {
    let mut args = precise_cut_filters(source, cut, None, audio_norm_filter, source.has_audio)
        .encoder(encoder, Purpose::Export);
    if source.has_audio {
        args = args.with(["-c:a", "aac", "-b:a", audio_rate(source.is_mono)]);
    }
    args.output(output)
}

/// What a precise cut with a size limit may use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    pub video_bps: u64,
    pub audio_bps: u64,
    /// Smaller than the source, if the bits do not suffice for its size.
    pub size: Option<(u32, u32)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BudgetPass<'a> {
    Measure,
    Write {
        audio_norm_filter: Option<&'a str>,
        output: &'a Path,
    },
}

/// Lies in the working folder of the job, where FFmpeg runs.
const PASS_LOG: &str = "two_pass";

/// A precise cut in two passes of libx264. The first one only measures the picture.
pub fn precise_cut_within(
    source: &Source,
    cut: &PreciseCut,
    budget: &Budget,
    pass: BudgetPass,
) -> Args {
    let (number, norm, has_audio) = match pass {
        BudgetPass::Measure => ("1", None, false),
        BudgetPass::Write {
            audio_norm_filter, ..
        } => ("2", audio_norm_filter, source.has_audio),
    };
    let bps = budget.video_bps;
    let mut args = precise_cut_filters(source, cut, budget.size, norm, has_audio)
        .with(["-c:v", Encoder::Libx264.name(), "-profile:v", "high"])
        .with(["-pix_fmt", "yuv420p", "-preset", "fast"])
        .option("-b:v", bps.to_string())
        .option("-maxrate", (bps * 2).to_string())
        .option("-bufsize", (bps * 4).to_string())
        .with(["-pass", number, "-passlogfile", PASS_LOG]);
    match pass {
        BudgetPass::Measure => args.with(["-an", "-f", "null", "-"]),
        BudgetPass::Write { output, .. } => {
            if has_audio {
                args = args
                    .with(["-c:a", "aac"])
                    .option("-b:a", budget.audio_bps.to_string());
            }
            args.output(output)
        }
    }
}

fn precise_cut_filters(
    source: &Source,
    cut: &PreciseCut,
    size: Option<(u32, u32)>,
    audio_norm_filter: Option<&str>,
    has_audio: bool,
) -> Args {
    let speed = source.retime.map_or(Speed::NORMAL, |retime| retime.speed);
    let mut audio = exact_audio(cut.length_us, speed, audio_norm_filter, source.fade);
    let fades = soft_ends("fade", source.fade, source.output_length(cut).1);
    let retime = source
        .retimed(cut)
        .map_or(String::new(), |Retime { speed, rate }| {
            let (frames, _) = source.output_length(cut);
            format!(
                "{},{},{HOLD_END},trim=end_frame={frames},",
                stretch(speed),
                fps(rate)
            )
        });
    let fitted = match size {
        None => format!(
            "scale={},pad=ceil(iw/2)*2:ceil(ih/2)*2",
            source.color.options()
        ),
        Some((width, height)) => {
            format!("scale={width}:{height}:{},setsar=1", source.color.options())
        }
    };
    let crop = source.crop.map_or(String::new(), |area| {
        let CropArea {
            width,
            height,
            x,
            y,
        } = area;
        format!("crop={width}:{height}:{x}:{y},")
    });
    let mut video = format!(
        "{crop}{}{fitted},format=yuv420p{fades},{BT709_TAGS}",
        source.color.first(),
    );
    let mut args = first_streams(seek(source.file, cut));
    match cut.held {
        None => {
            video = format!("trim=end_frame={},{retime}{video}", cut.frames);
            args = args.with(["-fps_mode", "passthrough"]);
        }
        Some(HeldFrame { skip_us, rate }) => {
            let (skip, frames) = (seconds(skip_us), cut.frames);
            video = format!(
                "{RESTART},{},trim=start={skip},{RESTART},{HOLD_END},trim=end_frame={frames},{retime}{video}",
                fps(rate)
            );
            audio = format!("atrim=start={skip},{RESTART_AUDIO},{audio}");
        }
    }
    args = args.with(["-enc_time_base:v", TIME_BASE, "-vf", &video]);
    if has_audio {
        args = args.with(["-af", &audio]);
    }
    args
}

/// Fades in at the start and out at the end of a file of `output_us`, with `filter` being `fade`
/// or `afade`. Empty without a fade. The timestamps have to start at zero.
fn soft_ends(filter: &str, fade: Fade, output_us: u64) -> String {
    let fade_us = fade.effective_us(output_us);
    if fade_us == 0 {
        return String::new();
    }
    let (length, out_start) = (seconds(fade_us), seconds(output_us - fade_us));
    format!(",{filter}=t=in:st=0:d={length},{filter}=t=out:st={out_start}:d={length}")
}

/// Silence fills what is missing at either end. `length_us` is that of the source. At another
/// speed the sound is cut to it first and then played faster or slower at the same pitch. A fade
/// comes last, on the exact length.
fn exact_audio(length_us: u64, speed: Speed, norm_filter: Option<&str>, fade: Fade) -> String {
    let exact = |length_us| {
        let length = seconds(length_us);
        format!("apad=whole_dur={length},atrim=duration={length},{RESTART_AUDIO}")
    };
    let tempo = if speed == Speed::NORMAL {
        String::new()
    } else {
        format!("{},atempo={},", exact(length_us), speed.factor())
    };
    let norm = norm_filter.map_or(String::new(), |norm| format!("{norm},aresample=48000,"));
    let output_us = speed.output_length(length_us);
    format!(
        "aresample=async=1:first_pts=0,{tempo}{norm}{}{}",
        exact(output_us),
        soft_ends("afade", fade, output_us)
    )
}

/// Restarts the timestamps and divides them by the speed.
fn stretch(speed: Speed) -> String {
    format!("setpts=(PTS-STARTPTS)*100/{}", speed.pct())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundCodec {
    Aac,
    Mp3,
}

impl SoundCodec {
    /// The name that `ffprobe` uses.
    pub fn name(self) -> &'static str {
        match self {
            Self::Aac => "aac",
            Self::Mp3 => "mp3",
        }
    }
}

/// Only the sound. `from_us` counts from the start of the file, `length_us` is that of the source.
#[allow(clippy::too_many_arguments)]
pub fn sound(
    source: &Path,
    info: &MediaInfo,
    from_us: u64,
    length_us: u64,
    speed: Speed,
    codec: SoundCodec,
    norm_filter: Option<&str>,
    fade: Fade,
    output: &Path,
) -> Args {
    let encoder = match codec {
        SoundCodec::Aac => "aac",
        SoundCodec::Mp3 => "libmp3lame",
    };
    let mut args = common()
        .option("-ss", seconds(from_us))
        .option("-i", source)
        .with(["-map", "0:a:0"])
        .without_tags()
        .option("-af", exact_audio(length_us, speed, norm_filter, fade))
        .with(["-c:a", encoder, "-b:a", audio_rate(is_mono(info))]);
    let sample_rate = info.audio.first().and_then(|audio| audio.sample_rate);
    if codec == SoundCodec::Mp3 && sample_rate.is_some_and(|rate| rate < 32_000) {
        // With these rates FFmpeg 9.1 writes a wrong encoder delay, and the sound is late.
        args = args.with(["-ar", "48000"]);
    }
    args.output(output)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GifSize {
    pub width: u32,
    pub height: u32,
    /// Pictures per second.
    pub rate: u32,
}

/// `from_us` counts from the start of the file.
///
/// The length limits the input: the palette is made of all pictures that arrive, and none may come
/// from behind the range. Three pictures per second give the same palette as all of them.
pub fn gif(source: &Source, from_us: u64, length_us: u64, size: GifSize, output: &Path) -> Args {
    let GifSize {
        width,
        height,
        rate,
    } = size;
    let (stretched, output_us) = source.retime.map_or((String::new(), length_us), |retime| {
        let speed = retime.speed;
        let stretched = format!("{},", stretch(speed));
        (stretched, speed.output_length(length_us))
    });
    let frames = (output_us * u64::from(rate) + 500_000) / 1_000_000;
    let video = format!(
        "{}{stretched}fps={rate}:start_time=0,{HOLD_END},trim=end_frame={frames},\
         scale={width}:{height}:{},setsar=1,{BT709_TAGS},format=bgra,split[all][some];\
         [some]fps=3,palettegen[palette];\
         [all][palette]paletteuse=dither=bayer:bayer_scale=3:diff_mode=rectangle",
        source.color.first(),
        source.color.options(),
    );
    common()
        .option("-ss", seconds(from_us))
        .option("-t", seconds(length_us))
        .option("-i", source.file)
        .with(["-map", "0:v:0"])
        .without_tags()
        .option("-vf", video)
        .output(output)
}

/// The one frame at `from_us`, which counts from the start of the file. `size` is that of the
/// picture with square pixels.
pub fn still(source: &Source, from_us: u64, size: (u32, u32), output: &Path) -> Args {
    let (width, height) = size;
    let crop = source.crop.map_or(String::new(), |area| {
        let CropArea {
            width,
            height,
            x,
            y,
        } = area;
        format!("crop={width}:{height}:{x}:{y},")
    });
    let matrix = match source.color {
        Color::Tagged => "",
        Color::AssumeBt601 => ":in_color_matrix=bt601",
        Color::AssumeBt709 | Color::Hdr => ":in_color_matrix=bt709",
    };
    // Without colour tags, viewers show the picture like any other one.
    let video = format!(
        "{crop}{}scale={width}:{height}{matrix}:flags=accurate_rnd+full_chroma_int,setsar=1,format=rgb24,\
         setparams=color_primaries=unknown:color_trc=unknown",
        source.color.first(),
    );
    common()
        .option("-ss", seconds(from_us))
        .option("-i", source.file)
        .with(["-map", "0:v:0"])
        .without_tags()
        .option("-vf", video)
        .with(["-frames:v", "1", "-update", "1"])
        .output(output)
}

/// What all clips of a composite have in common.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Canvas {
    pub size: (u32, u32),
    pub fit: Fit,
    pub rate: FrameRate,
}

/// The exact length of one clip of a composite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClipLength {
    pub frames: u64,
    /// At 48 kHz.
    pub samples: u64,
    pub fades: Fades,
}

/// Where the sound of a clip rises from or falls to silence, so that a cut in the middle of a wave
/// does not click. Not where the next clip goes on without a gap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fades {
    pub start: bool,
    pub end: bool,
}

/// 5 ms at 48 kHz.
const FADE_SAMPLES: u64 = 240;

impl Fades {
    fn filters(self, samples: u64) -> String {
        let length = FADE_SAMPLES.min(samples / 2);
        let mut filters = String::new();
        if self.start {
            filters += &format!(",afade=t=in:ss=0:ns={length}");
        }
        if self.end {
            filters += &format!(",afade=t=out:ss={}:ns={length}", samples - length);
        }
        filters
    }
}

/// Stage B: one clip of a composite. All clips must use the same encoder. `None` if the picture
/// cannot be placed on the canvas.
pub fn composite_clip(
    source: &Source,
    cut: &PreciseCut,
    length: ClipLength,
    canvas: &Canvas,
    encoder: Encoder,
    output: &Path,
) -> Option<Args> {
    composite_clip_with_audio(source, cut, length, canvas, encoder, None, output)
}

pub fn composite_clip_with_audio(
    source: &Source,
    cut: &PreciseCut,
    length: ClipLength,
    canvas: &Canvas,
    encoder: Encoder,
    audio_norm_filter: Option<&str>,
    output: &Path,
) -> Option<Args> {
    let ClipLength {
        frames,
        samples,
        fades,
    } = length;
    let fades = fades.filters(samples);
    let (skip_video, skip_audio) = match cut.held {
        None => Default::default(),
        Some(HeldFrame { skip_us, .. }) => {
            let skip = seconds(skip_us);
            (
                format!("trim=start={skip},{RESTART},"),
                format!("atrim=start={skip},{RESTART_AUDIO},"),
            )
        }
    };
    let video = format!(
        "{}{},{RESTART},{},{skip_video}{HOLD_END},trim=end_frame={frames},format=yuv420p,{BT709_TAGS}",
        source.color.first(),
        place(source, canvas)?,
        fps(canvas.rate),
    );
    let mut args = seek(source.file, cut);
    let audio = if source.has_audio {
        match audio_norm_filter {
            Some(norm) => format!(
                "[0:a:0]{skip_audio}aresample=48000:async=1:first_pts=0,{norm},aresample=48000,\
                 aformat=sample_fmts=s16:channel_layouts=stereo,\
                 apad=whole_len={samples},atrim=end_sample={samples}{fades}"
            ),
            None => format!(
                "[0:a:0]{skip_audio}aresample=48000:async=1:first_pts=0,\
                 aformat=sample_fmts=s16:channel_layouts=stereo,\
                 apad=whole_len={samples},atrim=end_sample={samples}{fades}"
            ),
        }
    } else {
        let silence = "anullsrc=channel_layout=stereo:sample_rate=48000";
        args = args.with(["-f", "lavfi", "-i", silence]);
        format!("[1:a:0]atrim=end_sample={samples}")
    };
    let key_frames = (4 * canvas.rate.num() + canvas.rate.den()) / (2 * canvas.rate.den());
    Some(
        args.option("-filter_complex", format!("[0:v:0]{video}[v];{audio}[a]"))
            .with(["-map", "[v]", "-map", "[a]"])
            .without_tags()
            .encoder(encoder, Purpose::Clip)
            .option("-g", key_frames.to_string())
            .with(["-video_track_timescale", TIME_SCALE, "-c:a", "pcm_s16le"])
            .output(output),
    )
}

/// The file name of a clip in [`clip_list`].
pub fn clip_name(index: usize) -> String {
    format!("clip_{index:03}.mov")
}

/// The list for [`join_clips`], from the number of frames of every clip. It has to lie in the same
/// folder as the clips.
///
/// Without a length FFmpeg takes that of the longer stream. The audio can be up to one sample longer
/// than the video, and all later frames would move by that.
pub fn clip_list(rate: FrameRate, clips: &[u64]) -> String {
    let (num, den) = (u64::from(rate.num()), u64::from(rate.den()));
    let end_us = |frames: u64| (2 * frames * den * 1_000_000 + num) / (2 * num);
    let mut list = String::new();
    let mut total = 0;
    for (index, frames) in clips.iter().enumerate() {
        let length = seconds(end_us(total + frames) - end_us(total));
        list += &format!("file '{}'\nduration {length}\n", clip_name(index));
        total += frames;
    }
    list
}

/// Stage C: joins the clips of a composite. `chapters` is an FFmpeg metadata file.
pub fn join_clips(list: &Path, chapters: Option<&Path>, output: &Path) -> Args {
    let input = common()
        .with(["-f", "concat", "-safe", "1"])
        .option("-i", list);
    let streams = ["-map", "0:v:0", "-map", "0:a:0"];
    let mapped = match chapters {
        None => input.with(streams).without_tags(),
        // `-map_metadata -1` would drop the titles of the chapters too. Only those of the file
        // and of its streams are left out.
        Some(file) => input
            .with(["-f", "ffmetadata"])
            .option("-i", file)
            .with(streams)
            .with(["-map_metadata:g", "-1", "-map_metadata:s", "-1"])
            .with(["-map_chapters", "1"]),
    };
    mapped
        .with(["-c:v", "copy", "-video_track_timescale", TIME_SCALE])
        .with(["-c:a", "aac", "-b:a", "192k"])
        .output(output)
}

/// Decodes everything and fails at the first damaged frame.
pub fn decode_check(file: &Path) -> Args {
    common()
        .with(["-xerror"])
        .option("-i", file)
        .with(["-map", "0:v:0", "-map", "0:a:0?", "-f", "null", "-"])
}

/// [`decode_check`] for a file without a picture.
pub fn sound_decode_check(file: &Path) -> Args {
    common()
        .with(["-xerror"])
        .option("-i", file)
        .with(["-map", "0:a:0", "-f", "null", "-"])
}

/// Mono comes first because filtering at the source rate costs more than decoding. Sampling at
/// 8 kHz already cuts everything above the voice band.
const VOICE_BAND: &str = "aformat=channel_layouts=mono,aresample=8000,highpass=f=85";

/// Extracts low-rate mono 16-bit PCM of the voice band to stdout, for the timeline waveform and
/// the pauses in it.
pub fn waveform_pcm(source: &Path, sample_rate: u32, max_seconds: u32) -> Args {
    Args::new(["-nostdin", "-hide_banner", "-v", "error"])
        .option("-i", source)
        .option("-t", max_seconds.to_string())
        .with(["-vn", "-sn", "-dn", "-ac", "1"])
        .with(["-af", VOICE_BAND])
        .option("-ar", sample_rate.to_string())
        .with(["-f", "s16le", "pipe:1"])
}

/// A small copy for the player. `None` if the picture is too narrow.
pub fn proxy(source: &Source, encoder: Encoder, output: &Path) -> Option<Args> {
    let short_edge = (source.short_edge / 2 * 2).clamp(PROXY_EDGE.0, PROXY_EDGE.1);
    let (width, height) = output_size(source.shape, short_edge)?;
    let video = format!(
        "{}scale={width}:{height}:{},setsar=1,format=yuv420p",
        source.color.first(),
        source.color.options(),
    );
    let mut args = first_streams(common().option("-i", source.file))
        .with(["-vf", &video, "-fps_mode", "passthrough"])
        .with(["-enc_time_base:v", TIME_BASE])
        .encoder(encoder, Purpose::Proxy)
        .with(["-g", "30"]);
    if source.has_audio {
        args = args.with(["-c:a", "aac", "-b:a", "128k", "-ac", "2"]);
    }
    Some(args.output(output))
}

/// Scales the picture and puts it on the canvas.
fn place(source: &Source, canvas: &Canvas) -> Option<String> {
    let (width, height) = canvas.size;
    let color = source.color.options();
    let scale = |w, h| format!("scale={w}:{h}:{color},format=yuv420p,setsar=1");
    let filled = || {
        let picture = cover(source.shape, canvas.size)?;
        let scale = scale(picture.width, picture.height);
        Some(format!(
            "{scale},crop={width}:{height}:{}:{}",
            picture.x, picture.y
        ))
    };
    let whole = || {
        let picture = contain(source.shape, canvas.size)?;
        Some((scale(picture.width, picture.height), picture.x, picture.y))
    };
    Some(match canvas.fit {
        Fit::Letterbox => {
            let (scale, x, y) = whole()?;
            format!("{scale},pad={width}:{height}:{x}:{y}:color=black")
        }
        Fit::CropCenter => filled()?,
        Fit::BlurPad => {
            let (scale, x, y) = whole()?;
            let blur = blur_radius(canvas.size);
            format!(
                "split=2[bg][fg];[bg]{},boxblur=luma_radius={blur}:luma_power=2:\
                 chroma_radius={blur}:chroma_power=2[bgb];[fg]{scale}[fgs];\
                 [bgb][fgs]overlay={x}:{y}",
                filled()?
            )
        }
    })
}

fn common() -> Args {
    Args::new(["-nostdin", "-hide_banner", "-v", "error", "-y"]).with(["-progress", "pipe:1"])
}

fn seek(file: &Path, cut: &PreciseCut) -> Args {
    common()
        .option("-ss", seconds(cut.seek_us))
        .option("-i", file)
}

fn first_streams(args: Args) -> Args {
    args.with(["-map", "0:v:0", "-map", "0:a:0?", "-sn", "-dn"])
        .without_tags()
}

fn fps(rate: FrameRate) -> String {
    format!("fps={}/{}", rate.num(), rate.den())
}

impl Args {
    fn without_tags(self) -> Self {
        self.with(["-map_metadata", "-1", "-map_chapters", "-1"])
    }

    fn encoder(mut self, encoder: Encoder, purpose: Purpose) -> Self {
        let profile = match encoder {
            Encoder::MediaFoundation => "100",
            _ => "high",
        };
        self = self.with(["-c:v", encoder.name(), "-profile:v", profile]);
        self = self.with(["-pix_fmt", "yuv420p"]);
        for option in encoder.options(purpose).split(' ') {
            self = self.with([option]);
        }
        self
    }

    /// FFmpeg takes the container from the extension.
    fn output(mut self, file: &Path) -> Self {
        if file
            .extension()
            .is_some_and(|extension| extension == "mp4" || extension == "m4a")
        {
            self = self.with(["-movflags", "+faststart"]);
        }
        self.value(file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors() {
        let color = |matrix: &str, transfer: &str, primaries: &str, short_edge| {
            let tag = |text: &str| (!text.is_empty()).then(|| text.to_owned());
            let tags = ColorTags {
                matrix: tag(matrix),
                transfer: tag(transfer),
                primaries: tag(primaries),
                range: None,
            };
            Color::of(&tags, short_edge)
        };
        assert_eq!(color("bt709", "bt709", "bt709", 480), Some(Color::Tagged));
        assert_eq!(color("smpte170m", "", "", 1080), Some(Color::Tagged));
        assert_eq!(color("", "", "", 720), Some(Color::AssumeBt709));
        assert_eq!(color("", "bt709", "bt709", 719), Some(Color::AssumeBt601));
        assert_eq!(
            color("bt2020nc", "smpte2084", "bt2020", 2160),
            Some(Color::Hdr)
        );
        assert_eq!(
            color("bt2020nc", "arib-std-b67", "bt2020", 720),
            Some(Color::Hdr)
        );
        assert_eq!(
            color("bt2020nc", "bt2020-10", "bt2020", 720),
            Some(Color::Tagged)
        );
        assert_eq!(color("", "smpte2084", "bt2020", 2160), None);
        assert_eq!(color("bt2020nc", "arib-std-b67", "", 2160), None);
        assert_eq!(color("bt2020nc", "", "bt2020", 2160), None);
        assert_eq!(color("", "", "bt2020", 2160), None);
    }

    #[test]
    fn waveform_pcm_uses_fixed_argument_array() {
        let args = waveform_pcm(Path::new("/media/clip & test.mp4"), 8000, 600);
        let list: Vec<String> = args
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            list,
            vec![
                "-nostdin",
                "-hide_banner",
                "-v",
                "error",
                "-i",
                "/media/clip & test.mp4",
                "-t",
                "600",
                "-vn",
                "-sn",
                "-dn",
                "-ac",
                "1",
                "-af",
                "aformat=channel_layouts=mono,aresample=8000,highpass=f=85",
                "-ar",
                "8000",
                "-f",
                "s16le",
                "pipe:1",
            ]
        );
    }
}

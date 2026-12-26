//! Every video codec there is for a stream, and every one for a recording. These are two lists: a stream has
//! to go through RTMP and be taken by a platform, a recording has to fit into a file.

use serde::{Deserialize, Serialize};

use crate::project::Size;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Codec {
    #[default]
    H264,
    Hevc,
    Av1,
    Vvc,
    Vp9,
    Evc,
    ProRes,
    DnxHr,
    CineForm,
    Apv,
    Jpeg2000,
    Vc2,
    SpeedHq,
    V210,
    Ffv1,
    H264Lossless,
    HevcLossless,
    Vp9Lossless,
    JpegLs,
    LosslessJpeg,
    Png,
    Animation,
    /// The pictures as they are, NV12.
    Raw,
    UtVideo,
    MagicYuv,
    FfvHuff,
    HuffYuv,
    Mjpeg,
    Hap,
    Dxv,
    Zmbv,
    Mpeg4,
    Mpeg2,
    Mpeg1,
    H263,
    Vp8,
    Theora,
    Wmv8,
    Wmv7,
    MsMpeg4,
    Dv,
    Sorenson,
    ScreenVideo,
    ScreenVideo2,
}

impl Codec {
    pub fn name(self) -> &'static str {
        match self {
            Self::H264 => "H.264 (AVC)",
            Self::Hevc => "H.265 (HEVC)",
            Self::Av1 => "AV1",
            Self::Vvc => "H.266 (VVC)",
            Self::Vp9 => "VP9",
            Self::Evc => "MPEG-5 EVC",
            Self::ProRes => "Apple ProRes",
            Self::DnxHr => "Avid DNxHR",
            Self::CineForm => "GoPro CineForm",
            Self::Apv => "APV",
            Self::Jpeg2000 => "JPEG 2000",
            Self::Vc2 => "VC-2 (Dirac Pro)",
            Self::SpeedHq => "SpeedHQ",
            Self::V210 => "Uncompressed 10-bit 4:2:2 (v210)",
            Self::Ffv1 => "FFV1",
            Self::H264Lossless => "H.264, lossless",
            Self::HevcLossless => "H.265, lossless",
            Self::Vp9Lossless => "VP9, lossless",
            Self::JpegLs => "JPEG-LS",
            Self::LosslessJpeg => "Lossless JPEG",
            Self::Png => "PNG",
            Self::Animation => "QuickTime Animation",
            Self::Raw => "Uncompressed (NV12)",
            Self::UtVideo => "Ut Video",
            Self::MagicYuv => "MagicYUV",
            Self::FfvHuff => "FFVHUFF",
            Self::HuffYuv => "HuffYUV",
            Self::Mjpeg => "Motion JPEG",
            Self::Hap => "HAP",
            Self::Dxv => "Resolume DXV",
            Self::Zmbv => "ZMBV",
            Self::Mpeg4 => "MPEG-4 Part 2 (Xvid, DivX)",
            Self::Mpeg2 => "MPEG-2",
            Self::Mpeg1 => "MPEG-1",
            Self::H263 => "H.263+",
            Self::Vp8 => "VP8",
            Self::Theora => "Theora",
            Self::Wmv8 => "Windows Media Video 8",
            Self::Wmv7 => "Windows Media Video 7",
            Self::MsMpeg4 => "Microsoft MPEG-4 v3",
            Self::Dv => "DV",
            Self::Sorenson => "Sorenson H.263 (Flash)",
            Self::ScreenVideo => "Screen Video (Flash)",
            Self::ScreenVideo2 => "Screen Video 2 (Flash)",
        }
    }

    /// What it is called in streams, if it can be in one.
    pub fn carried(self) -> Option<Carried> {
        streamed(self).ok().map(|s| s.carried)
    }
}

/// What a codec is for.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Family {
    Primary,
    NextGen,
    Editing,
    Lossless,
    Capture,
    Legacy,
}

impl Family {
    pub const ALL: [Self; 6] = [Self::Primary, Self::NextGen, Self::Editing, Self::Lossless, Self::Capture, Self::Legacy];

    pub fn name(self) -> &'static str {
        match self {
            Self::Primary => "Primary",
            Self::NextGen => "Next generation",
            Self::Editing => "Editing",
            Self::Lossless => "Lossless and archive",
            Self::Capture => "Capture, light on the processor",
            Self::Legacy => "Legacy",
        }
    }
}

/// How hard an encoder tries: a better picture for the same bits takes it longer.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effort {
    Low,
    /// As the encoder does it by itself.
    #[default]
    Normal,
    High,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Quality {
    /// The same number of bits every second, as platforms want it.
    Steady(u32),
    /// As many as the picture needs, from 0 to 100.
    Picture(u32),
}

impl Default for Quality {
    fn default() -> Self {
        Self::Picture(65)
    }
}

/// How an encoder of FFmpeg is told how good the picture has to be: at 0, and at 100.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Scale {
    /// With this, and a number after it.
    By(&'static str, f32, f32),
    /// With the bits for each dot of a picture.
    Bits(f32, f32),
    /// Not at all: it is lossless, or its profile says it.
    Fixed,
}

/// An encoder of FFmpeg, and how it is used.
#[derive(PartialEq, Debug)]
pub struct Tool {
    /// What FFmpeg calls it.
    pub name: &'static str,
    /// As people know it.
    pub label: &'static str,
    pub hardware: bool,
    /// How it wants the dots of a picture.
    pub pixels: &'static str,
    pub args: &'static str,
    /// For each `Effort`.
    pub effort: [&'static str; 3],
    pub scale: Scale,
    /// How it is told to keep a steady rate, if it can: that is where `#` is.
    pub steady: Option<&'static str>,
    /// Its pictures need each other, so that some have to be keys.
    pub keyed: bool,
    /// Too slow for a large picture at 60 a second on most computers.
    pub slow: bool,
}

/// What most have.
const TOOL: Tool = Tool { name: "", label: "", hardware: false, pixels: "yuv420p", args: "", effort: [""; 3], scale: Scale::Fixed, steady: None, keyed: false, slow: false };

/// What an encoder has to do.
#[derive(Clone, Copy, Debug)]
pub struct Wish<'a> {
    pub size: Size,
    pub fps: u32,
    pub quality: Quality,
    pub key: u32,
    pub effort: Effort,
    /// The name of one of the profiles that the codec has, or nothing.
    pub profile: &'a str,
}

impl Tool {
    /// What FFmpeg has to be told.
    pub fn arguments(&self, wish: &Wish, profiles: &[Profile]) -> Vec<String> {
        let mut out = vec!["-c:v".to_owned(), self.name.to_owned()];
        let mut add = |text: &str| out.extend(text.split_whitespace().map(str::to_owned));
        add(self.args);
        add(self.effort[wish.effort as usize]);
        if self.keyed {
            add(&format!("-g {}", wish.fps * wish.key.max(1)));
        }
        let along = |low: f32, high: f32, at: u32| low + (high - low) * at.min(100) as f32 / 100.0;
        let bits = |low: f32, high: f32, at: u32| f64::from(along(low, high, at)) * f64::from(wish.size.0) * f64::from(wish.size.1) * f64::from(wish.fps) / 1000.0;
        match (wish.quality, self.scale, self.steady) {
            (Quality::Steady(rate), _, Some(how)) => add(&how.replace('#', &rate.to_string())),
            (Quality::Picture(at), Scale::By(flag, low, high), _) => add(&format!("{flag} {:.0}", along(low, high, at))),
            (Quality::Picture(at), Scale::Bits(low, high), _) => add(&format!("-b:v {:.0}k", bits(low, high, at))),
            // It has no steady rate: good is right for all.
            (_, Scale::By(flag, low, high), None) => add(&format!("{flag} {:.0}", along(low, high, 75))),
            (_, Scale::Bits(low, high), None) => add(&format!("-b:v {:.0}k", bits(low, high, 75))),
            (_, Scale::Fixed, _) => {}
        }
        match profiles.iter().find(|p| p.name == wish.profile).or(profiles.get(profiles.len() / 2)) {
            Some(profile) => add(profile.args),
            None => add(&format!("-pix_fmt {}", self.pixels)),
        }
        out
    }
}

/// No more than a second's worth at once.
const ABOUT: &str = "-b:v # -maxrate # -bufsize #";
const STEADY: &str = "-b:v # -minrate # -maxrate # -bufsize #";

const X264: Tool = Tool {
    name: "libx264", label: "x264", args: "-bf 0", effort: ["-preset ultrafast", "-preset veryfast", "-preset medium"],
    scale: Scale::By("-crf", 38.0, 12.0), steady: Some(STEADY), keyed: true, ..TOOL
};
const X265: Tool = Tool {
    name: "libx265", label: "x265", args: "-bf 0 -x265-params log-level=error", effort: ["-preset ultrafast", "-preset superfast", "-preset fast"],
    scale: Scale::By("-crf", 40.0, 12.0), steady: Some(STEADY), keyed: true, ..TOOL
};
const SVT: Tool = Tool {
    name: "libsvtav1", label: "SVT-AV1", effort: ["-preset 12", "-preset 10", "-preset 8"],
    // Its steady rate needs pictures that wait for no later ones. Older versions refuse to be told the most as well.
    scale: Scale::By("-crf", 58.0, 14.0), steady: Some("-b:v # -bufsize # -svtav1-params rc=2:pred-struct=1"), keyed: true, ..TOOL
};
const VP9: Tool = Tool {
    name: "libvpx-vp9", label: "libvpx", args: "-deadline realtime -row-mt 1 -tile-columns 2 -lag-in-frames 0 -auto-alt-ref 0", effort: ["-cpu-used 9", "-cpu-used 8", "-cpu-used 6"],
    scale: Scale::By("-b:v 0 -crf", 55.0, 10.0), steady: Some(STEADY), keyed: true, ..TOOL
};
const VP9_QSV: Tool = Tool { name: "vp9_qsv", label: "Intel QuickSync", hardware: true, pixels: "nv12", scale: Scale::By("-global_quality", 180.0, 30.0), steady: Some(STEADY), keyed: true, ..TOOL };
const VP8: Tool = Tool {
    name: "libvpx", label: "libvpx", args: "-deadline realtime -lag-in-frames 0 -auto-alt-ref 0 -vf scale=out_color_matrix=bt601 -colorspace smpte170m", effort: ["-cpu-used 16", "-cpu-used 8", "-cpu-used 5"],
    scale: Scale::By("-b:v 60M -crf", 55.0, 8.0), steady: Some(STEADY), keyed: true, ..TOOL
};
const VVENC: Tool = Tool {
    name: "libvvenc", label: "VVenC", pixels: "yuv420p10le", effort: ["-preset faster", "-preset faster", "-preset fast"],
    // Its rate goes up and down: it refuses to keep it in between.
    scale: Scale::By("-qp", 48.0, 17.0), steady: Some("-b:v #"), keyed: true, slow: true, ..TOOL
};
const SORENSON: Tool = Tool { name: "flv", label: "FFmpeg", scale: Scale::By("-q:v", 25.0, 2.0), steady: Some(ABOUT), keyed: true, args: "-vf scale=out_color_matrix=bt601 -colorspace smpte170m", ..TOOL };
const SCREEN: Tool = Tool { name: "flashsv", label: "FFmpeg", pixels: "bgr24", keyed: true, ..TOOL };
const SCREEN2: Tool = Tool { name: "flashsv2", label: "FFmpeg", pixels: "bgr24", keyed: true, slow: true, ..TOOL };

/// Those of a graphics card. Windows has them itself; elsewhere FFmpeg knows them.
#[cfg(target_os = "linux")]
const fn nvenc(name: &'static str, args: &'static str) -> Tool {
    Tool {
        name, label: "NVIDIA NVENC", hardware: true, pixels: "nv12", args, effort: ["-preset p1", "-preset p4", "-preset p6"],
        scale: Scale::By("-rc vbr -b:v 0 -cq", 42.0, 14.0), steady: Some("-rc cbr -b:v # -maxrate # -bufsize #"), keyed: true, ..TOOL
    }
}
#[cfg(target_os = "linux")]
const fn vaapi(name: &'static str, scale: Scale) -> Tool {
    Tool {
        name, label: "AMD or Intel, VA-API", hardware: true, pixels: "vaapi", args: "-init_hw_device vaapi=card -filter_hw_device card -vf format=nv12,hwupload -bf 0",
        scale, steady: Some(ABOUT), keyed: true, ..TOOL
    }
}

/// The part of an Apple processor that encodes. Its quality without a rate needs one of these, and no Intel.
#[cfg(target_os = "macos")]
const fn videotoolbox(name: &'static str, args: &'static str) -> Tool {
    Tool { name, label: "Apple VideoToolbox", hardware: true, pixels: "nv12", args, scale: Scale::By("-q:v", 35.0, 85.0), steady: Some(ABOUT), keyed: true, ..TOOL }
}

#[cfg(windows)]
const H264: &[Tool] = &[X264];
#[cfg(target_os = "macos")]
const H264: &[Tool] = &[videotoolbox("h264_videotoolbox", "-profile:v high -bf 0"), X264];
#[cfg(target_os = "linux")]
const H264: &[Tool] = &[nvenc("h264_nvenc", "-tune hq -bf 0 -delay 0 -profile:v high"), vaapi("h264_vaapi", Scale::By("-qp", 40.0, 14.0)), X264];
#[cfg(windows)]
const HEVC: &[Tool] = &[X265];
#[cfg(target_os = "macos")]
const HEVC: &[Tool] = &[videotoolbox("hevc_videotoolbox", "-profile:v main -bf 0"), X265];
#[cfg(target_os = "linux")]
const HEVC: &[Tool] = &[nvenc("hevc_nvenc", "-tune hq -bf 0 -delay 0"), vaapi("hevc_vaapi", Scale::By("-qp", 40.0, 14.0)), X265];
// No Apple processor encodes it.
#[cfg(not(target_os = "linux"))]
const AV1: &[Tool] = &[SVT];
#[cfg(target_os = "linux")]
const AV1: &[Tool] = &[nvenc("av1_nvenc", "-tune hq -bf 0 -delay 0"), vaapi("av1_vaapi", Scale::By("-global_quality", 200.0, 40.0)), SVT];

/// What a codec is called in a stream.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Carried {
    /// A number, since Flash.
    Old(u8),
    /// Four letters, since "enhanced RTMP".
    New(&'static [u8; 4]),
}

/// A codec for streams.
pub struct Streamed {
    pub codec: Codec,
    pub family: Family,
    pub carried: Carried,
    /// Beside the encoders that the system has.
    pub tools: &'static [Tool],
}

/// Everything that RTMP can carry. There is nothing for editing, without loss or for capture in it: it has no
/// names for these, and no platform takes them.
pub const STREAMED: &[Streamed] = &[
    // Even the servers that know the four letters take it the old way.
    Streamed { codec: Codec::H264, family: Family::Primary, carried: Carried::Old(7), tools: H264 },
    Streamed { codec: Codec::Hevc, family: Family::Primary, carried: Carried::New(b"hvc1"), tools: HEVC },
    Streamed { codec: Codec::Av1, family: Family::Primary, carried: Carried::New(b"av01"), tools: AV1 },
    Streamed { codec: Codec::Vvc, family: Family::NextGen, carried: Carried::New(b"vvc1"), tools: &[VVENC] },
    Streamed { codec: Codec::Vp9, family: Family::NextGen, carried: Carried::New(b"vp09"), tools: &[VP9_QSV, VP9] },
    Streamed { codec: Codec::Vp8, family: Family::Legacy, carried: Carried::New(b"vp08"), tools: &[VP8] },
    Streamed { codec: Codec::Sorenson, family: Family::Legacy, carried: Carried::Old(2), tools: &[SORENSON] },
    Streamed { codec: Codec::ScreenVideo, family: Family::Legacy, carried: Carried::Old(3), tools: &[SCREEN] },
    Streamed { codec: Codec::ScreenVideo2, family: Family::Legacy, carried: Carried::Old(6), tools: &[SCREEN2] },
];

/// The entry of a codec in the list for streams, or why it has none.
pub fn streamed(codec: Codec) -> Result<&'static Streamed, String> {
    STREAMED.iter().find(|s| s.codec == codec).ok_or_else(|| format!("{} cannot be streamed: RTMP does not carry it. It is for recordings.", codec.name()))
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Container {
    #[default]
    Mp4,
    Mkv,
    Mov,
    Webm,
    Avi,
}

impl Container {
    pub const ALL: [Self; 5] = [Self::Mp4, Self::Mkv, Self::Mov, Self::Webm, Self::Avi];

    pub fn name(self) -> &'static str {
        match self {
            Self::Mp4 => "MPEG-4 (.mp4)",
            Self::Mkv => "Matroska (.mkv)",
            Self::Mov => "QuickTime (.mov)",
            Self::Webm => "WebM (.webm)",
            Self::Avi => "AVI (.avi)",
        }
    }

    pub fn ending(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Mkv => "mkv",
            Self::Mov => "mov",
            Self::Webm => "webm",
            Self::Avi => "avi",
        }
    }
}

/// One of the ways in which a codec for editing is used.
#[derive(PartialEq, Debug)]
pub struct Profile {
    pub name: &'static str,
    pub args: &'static str,
}

/// What a codec can do with a picture.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Its width and height have to be multiples of these.
    pub step: Size,
    pub least: Size,
    pub most: Size,
    /// How many pictures a second there can be; empty for any number.
    pub rates: &'static [u32],
}

const ANY: Limits = Limits { step: (2, 2), least: (16, 16), most: (16384, 16384), rates: &[] };

/// A codec for recordings.
pub struct Recorded {
    pub codec: Codec,
    pub family: Family,
    /// The files it fits into, the usual one first.
    pub files: &'static [Container],
    /// Beside the encoders that the system has.
    pub tools: &'static [Tool],
    pub profiles: &'static [Profile],
    pub limits: Limits,
    /// Nothing of the picture is lost.
    pub lossless: bool,
}

/// What most have.
const FILE: Recorded = Recorded { codec: Codec::Raw, family: Family::Primary, files: ANYWHERE, tools: &[], profiles: &[], limits: ANY, lossless: false };
const ANYWHERE: &[Container] = &[Container::Mkv, Container::Mov, Container::Avi];
const EDITED: &[Container] = &[Container::Mov, Container::Mkv, Container::Avi];
const MPEG: &[Container] = &[Container::Mp4, Container::Mkv, Container::Mov, Container::Avi];
/// What MPEG-1 and MPEG-2 have a name for.
const MPEG_RATES: &[u32] = &[24, 25, 30, 50, 60];
/// By a number from 31 to 1.
const Q: Scale = Scale::By("-q:v", 24.0, 1.0);

/// Everything that can be recorded.
pub const RECORDED: &[Recorded] = &[
    Recorded { codec: Codec::H264, files: MPEG, tools: H264, ..FILE },
    Recorded { codec: Codec::Hevc, files: &[Container::Mp4, Container::Mkv, Container::Mov], tools: HEVC, ..FILE },
    Recorded { codec: Codec::Av1, files: &[Container::Mp4, Container::Mkv, Container::Webm], tools: AV1, ..FILE },
    // FFmpeg 9 loses the picture of a short recording at a steady rate.
    Recorded { codec: Codec::Vvc, family: Family::NextGen, files: &[Container::Mp4], tools: &[Tool { steady: None, ..VVENC }], ..FILE },
    Recorded { codec: Codec::Vp9, family: Family::NextGen, files: &[Container::Webm, Container::Mkv, Container::Mp4], tools: &[VP9_QSV, VP9], ..FILE },
    Recorded {
        codec: Codec::Evc, family: Family::NextGen, files: &[Container::Mp4],
        tools: &[Tool { name: "libxeve", label: "XEVE", args: "-tune zerolatency", effort: ["-preset fast"; 3], scale: Scale::By("-rc_mode CRF -crf", 46.0, 14.0), keyed: true, slow: true, ..TOOL }], ..FILE
    },
    Recorded {
        codec: Codec::ProRes, family: Family::Editing, files: EDITED,
        tools: &[Tool { name: "prores_ks", label: "FFmpeg", args: "-vendor apl0", ..TOOL }],
        profiles: &[
            Profile { name: "422 Proxy", args: "-profile:v proxy -pix_fmt yuv422p10le" },
            Profile { name: "422 LT", args: "-profile:v lt -pix_fmt yuv422p10le" },
            Profile { name: "422", args: "-profile:v standard -pix_fmt yuv422p10le" },
            Profile { name: "422 HQ", args: "-profile:v hq -pix_fmt yuv422p10le" },
            Profile { name: "4444", args: "-profile:v 4444 -pix_fmt yuv444p10le" },
            Profile { name: "4444 XQ", args: "-profile:v 4444xq -pix_fmt yuv444p10le" },
        ], ..FILE
    },
    Recorded {
        codec: Codec::DnxHr, family: Family::Editing, files: EDITED,
        tools: &[Tool { name: "dnxhd", label: "FFmpeg", ..TOOL }],
        profiles: &[
            Profile { name: "LB", args: "-profile:v dnxhr_lb -pix_fmt yuv422p" },
            Profile { name: "SQ", args: "-profile:v dnxhr_sq -pix_fmt yuv422p" },
            Profile { name: "HQ", args: "-profile:v dnxhr_hq -pix_fmt yuv422p" },
            Profile { name: "HQX", args: "-profile:v dnxhr_hqx -pix_fmt yuv422p10le" },
            Profile { name: "444", args: "-profile:v dnxhr_444 -pix_fmt yuv444p10le" },
        ],
        limits: Limits { least: (256, 120), ..ANY }, ..FILE
    },
    Recorded { codec: Codec::CineForm, family: Family::Editing, files: EDITED, tools: &[Tool { name: "cfhd", label: "FFmpeg", pixels: "yuv422p10le", scale: Scale::By("-quality", 12.0, 0.0), ..TOOL }], limits: Limits { step: (16, 2), ..ANY }, ..FILE },
    Recorded {
        codec: Codec::Apv, family: Family::Editing, files: &[Container::Mkv],
        tools: &[Tool { name: "liboapv", label: "OpenAPV", pixels: "yuv422p10le", effort: ["-preset fastest", "-preset fast", "-preset medium"], scale: Scale::By("-qp", 48.0, 12.0), ..TOOL }], ..FILE
    },
    Recorded { codec: Codec::Jpeg2000, family: Family::Editing, files: &[Container::Mov, Container::Mkv, Container::Mp4, Container::Avi], tools: &[Tool { name: "jpeg2000", label: "FFmpeg", pixels: "yuv422p", scale: Q, slow: true, ..TOOL }], ..FILE },
    Recorded { codec: Codec::Vc2, family: Family::Editing, files: EDITED, tools: &[Tool { name: "vc2", label: "FFmpeg", pixels: "yuv422p10le", scale: Scale::Bits(1.5, 7.0), ..TOOL }], ..FILE },
    Recorded { codec: Codec::SpeedHq, family: Family::Editing, files: EDITED, tools: &[Tool { name: "speedhq", label: "FFmpeg", pixels: "yuv422p", scale: Q, ..TOOL }], limits: Limits { step: (16, 2), ..ANY }, ..FILE },
    Recorded { codec: Codec::V210, family: Family::Editing, files: EDITED, tools: &[Tool { name: "v210", label: "FFmpeg", pixels: "yuv422p10le", ..TOOL }], lossless: true, ..FILE },
    Recorded { codec: Codec::Ffv1, family: Family::Lossless, tools: &[Tool { name: "ffv1", label: "FFmpeg", args: "-level 3 -coder 1 -context 0 -g 1 -slices 16 -slicecrc 1", ..TOOL }], lossless: true, ..FILE },
    Recorded {
        codec: Codec::H264Lossless, family: Family::Lossless, files: &[Container::Mkv, Container::Mp4, Container::Mov],
        tools: &[
            Tool { name: "h264_nvenc", label: "NVIDIA NVENC", hardware: true, pixels: "nv12", args: "-preset p1 -tune lossless -bf 0", keyed: true, ..TOOL },
            Tool { name: "libx264", label: "x264", args: "-preset ultrafast -qp 0", keyed: true, ..TOOL },
        ],
        lossless: true, ..FILE
    },
    Recorded {
        codec: Codec::HevcLossless, family: Family::Lossless, files: &[Container::Mkv, Container::Mp4, Container::Mov],
        tools: &[
            Tool { name: "hevc_nvenc", label: "NVIDIA NVENC", hardware: true, pixels: "nv12", args: "-preset p1 -tune lossless -bf 0", keyed: true, ..TOOL },
            Tool { name: "libx265", label: "x265", args: "-preset ultrafast -x265-params lossless=1:log-level=error", keyed: true, ..TOOL },
        ],
        lossless: true, ..FILE
    },
    Recorded {
        codec: Codec::Vp9Lossless, family: Family::Lossless, files: &[Container::Webm, Container::Mkv, Container::Mp4],
        tools: &[Tool { name: "libvpx-vp9", label: "libvpx", args: "-lossless 1 -deadline realtime -cpu-used 8 -row-mt 1 -tile-columns 2 -lag-in-frames 0", keyed: true, ..TOOL }], lossless: true, ..FILE
    },
    Recorded { codec: Codec::JpegLs, family: Family::Lossless, tools: &[Tool { name: "jpegls", label: "FFmpeg", pixels: "bgr24", ..TOOL }], lossless: true, ..FILE },
    Recorded { codec: Codec::LosslessJpeg, family: Family::Lossless, tools: &[Tool { name: "ljpeg", label: "FFmpeg", args: "-strict -1", ..TOOL }], lossless: true, ..FILE },
    Recorded { codec: Codec::Png, family: Family::Lossless, tools: &[Tool { name: "png", label: "FFmpeg", args: "-compression_level 1", pixels: "rgb24", ..TOOL }], lossless: true, ..FILE },
    Recorded { codec: Codec::Animation, family: Family::Lossless, files: &[Container::Mov], tools: &[Tool { name: "qtrle", label: "FFmpeg", pixels: "rgb24", keyed: true, ..TOOL }], lossless: true, ..FILE },
    Recorded { codec: Codec::Raw, family: Family::Lossless, files: &[Container::Mkv, Container::Avi], tools: &[Tool { name: "rawvideo", label: "FFmpeg", pixels: "nv12", ..TOOL }], lossless: true, ..FILE },
    Recorded { codec: Codec::UtVideo, family: Family::Capture, files: &[Container::Avi, Container::Mkv, Container::Mov], tools: &[Tool { name: "utvideo", label: "FFmpeg", args: "-pred left", ..TOOL }], lossless: true, ..FILE },
    Recorded { codec: Codec::MagicYuv, family: Family::Capture, files: &[Container::Avi, Container::Mkv, Container::Mov], tools: &[Tool { name: "magicyuv", label: "FFmpeg", args: "-pred left", ..TOOL }], lossless: true, ..FILE },
    Recorded { codec: Codec::FfvHuff, family: Family::Capture, tools: &[Tool { name: "ffvhuff", label: "FFmpeg", ..TOOL }], lossless: true, ..FILE },
    Recorded { codec: Codec::HuffYuv, family: Family::Capture, files: &[Container::Avi, Container::Mkv, Container::Mov], tools: &[Tool { name: "huffyuv", label: "FFmpeg", pixels: "yuv422p", ..TOOL }], lossless: true, ..FILE },
    Recorded {
        codec: Codec::Mjpeg, family: Family::Capture, files: &[Container::Avi, Container::Mkv, Container::Mov, Container::Mp4],
        tools: &[
            Tool { name: "mjpeg_qsv", label: "Intel QuickSync", hardware: true, pixels: "nv12", scale: Scale::By("-global_quality", 20.0, 100.0), ..TOOL },
            Tool { name: "mjpeg", label: "FFmpeg", pixels: "yuvj420p", scale: Q, ..TOOL },
        ], ..FILE
    },
    Recorded {
        codec: Codec::Hap, family: Family::Capture, files: EDITED, tools: &[Tool { name: "hap", label: "FFmpeg", args: "-chunks 8", ..TOOL }],
        profiles: &[Profile { name: "HAP", args: "-format hap -pix_fmt rgba" }, Profile { name: "HAP Q", args: "-format hap_q -pix_fmt rgba" }, Profile { name: "HAP Alpha", args: "-format hap_alpha -pix_fmt rgba" }],
        limits: Limits { step: (4, 4), ..ANY }, ..FILE
    },
    Recorded { codec: Codec::Dxv, family: Family::Capture, files: &[Container::Mov, Container::Mkv], tools: &[Tool { name: "dxv", label: "FFmpeg", pixels: "rgba", ..TOOL }], ..FILE },
    Recorded { codec: Codec::Zmbv, family: Family::Capture, files: &[Container::Avi, Container::Mkv, Container::Mov], tools: &[Tool { name: "zmbv", label: "FFmpeg", pixels: "bgr0", keyed: true, slow: true, ..TOOL }], lossless: true, ..FILE },
    Recorded {
        codec: Codec::Mpeg4, family: Family::Legacy, files: &[Container::Avi, Container::Mp4, Container::Mkv, Container::Mov],
        tools: &[Tool { name: "libxvid", label: "Xvid", scale: Q, steady: Some(STEADY), keyed: true, ..TOOL }, Tool { name: "mpeg4", label: "FFmpeg", args: "-vtag XVID", scale: Q, steady: Some(STEADY), keyed: true, ..TOOL }], ..FILE
    },
    Recorded {
        codec: Codec::Mpeg2, family: Family::Legacy, files: &[Container::Mkv, Container::Mp4, Container::Mov],
        tools: &[Tool { name: "mpeg2_qsv", label: "Intel QuickSync", hardware: true, pixels: "nv12", scale: Scale::By("-global_quality", 40.0, 2.0), steady: Some(STEADY), keyed: true, ..TOOL }, Tool { name: "mpeg2video", label: "FFmpeg", scale: Q, steady: Some(STEADY), keyed: true, ..TOOL }],
        limits: Limits { rates: MPEG_RATES, ..ANY }, ..FILE
    },
    Recorded { codec: Codec::Mpeg1, family: Family::Legacy, files: &[Container::Mkv, Container::Mov], tools: &[Tool { name: "mpeg1video", label: "FFmpeg", scale: Q, steady: Some(STEADY), keyed: true, ..TOOL }], limits: Limits { rates: MPEG_RATES, most: (4095, 4095), ..ANY }, ..FILE },
    Recorded { codec: Codec::H263, family: Family::Legacy, tools: &[Tool { name: "h263p", label: "FFmpeg", scale: Q, steady: Some(STEADY), keyed: true, ..TOOL }], limits: Limits { step: (4, 4), most: (2048, 1152), ..ANY }, ..FILE },
    Recorded { codec: Codec::Vp8, family: Family::Legacy, files: &[Container::Webm, Container::Mkv, Container::Avi], tools: &[VP8], ..FILE },
    Recorded { codec: Codec::Theora, family: Family::Legacy, tools: &[Tool { name: "libtheora", label: "libtheora", scale: Scale::By("-q:v", 2.0, 10.0), steady: Some(STEADY), keyed: true, slow: true, ..TOOL }], ..FILE },
    Recorded { codec: Codec::Wmv8, family: Family::Legacy, files: &[Container::Avi, Container::Mkv, Container::Mov], tools: &[Tool { name: "wmv2", label: "FFmpeg", scale: Q, steady: Some(ABOUT), keyed: true, ..TOOL }], ..FILE },
    Recorded { codec: Codec::Wmv7, family: Family::Legacy, files: &[Container::Avi, Container::Mkv, Container::Mov], tools: &[Tool { name: "wmv1", label: "FFmpeg", scale: Q, steady: Some(ABOUT), keyed: true, ..TOOL }], ..FILE },
    Recorded { codec: Codec::MsMpeg4, family: Family::Legacy, files: &[Container::Avi, Container::Mkv, Container::Mov], tools: &[Tool { name: "msmpeg4", label: "FFmpeg", scale: Q, steady: Some(ABOUT), keyed: true, ..TOOL }], ..FILE },
    // There is one size and one rate of it, so FFmpeg makes that out of what it gets.
    Recorded { codec: Codec::Dv, family: Family::Legacy, files: &[Container::Avi, Container::Mov, Container::Mkv], tools: &[Tool { name: "dvvideo", label: "FFmpeg", args: "-vf fps=25,scale=720:576:out_color_matrix=bt601 -colorspace smpte170m -aspect 16:9", ..TOOL }], ..FILE },
    Recorded { codec: Codec::Sorenson, family: Family::Legacy, tools: &[SORENSON], ..FILE },
];

/// The encoders of FFmpeg for a codec.
pub fn tools(codec: Codec) -> &'static [Tool] {
    recorded(codec).map(|r| r.tools).or_else(|_| streamed(codec).map(|s| s.tools)).unwrap_or_default()
}

/// The entry of a codec in the list for recordings, or why it has none.
pub fn recorded(codec: Codec) -> Result<&'static Recorded, String> {
    RECORDED.iter().find(|r| r.codec == codec).ok_or_else(|| format!("{} cannot be recorded: no file takes it. It is for streams.", codec.name()))
}

impl Recorded {
    /// Whether its colours have to be those of standard television (BT.601), and not those of HD: some
    /// codecs know no others, and in AVI nothing says which they are, so programs go by the size.
    pub fn old_colours(&self, file: Container, size: Size) -> bool {
        let small = size.0 < 1280 && size.1 <= 576;
        let says_it_itself = matches!(self.codec, Codec::Dv | Codec::DnxHr | Codec::Vc2);
        matches!(self.codec, Codec::Mjpeg | Codec::LosslessJpeg | Codec::SpeedHq) || file == Container::Avi && small && !says_it_itself
    }

    /// Whether such a file can be made, or why not.
    pub fn check(&self, file: Container, size: Size, fps: u32) -> Result<(), String> {
        let (name, Limits { step, least, most, rates }) = (self.codec.name(), self.limits);
        if !self.files.contains(&file) {
            let names: Vec<&str> = self.files.iter().map(|f| f.name()).collect();
            return Err(format!("{name} does not fit into {}. It can be in {}.", file.name(), names.join(", ")));
        }
        if size.0 < least.0 || size.1 < least.1 || size.0 > most.0 || size.1 > most.1 {
            return Err(format!("{name} takes pictures from {}x{} to {}x{}, and this one has {}x{}. Choose another size for the recording.", least.0, least.1, most.0, most.1, size.0, size.1));
        }
        if !size.0.is_multiple_of(step.0) || !size.1.is_multiple_of(step.1) {
            return Err(format!("{name} needs a width that {} divides and a height that {} divides, and this picture has {}x{}. Choose another size for the recording.", step.0, step.1, size.0, size.1));
        }
        if !rates.is_empty() && !rates.contains(&fps) {
            let list: Vec<String> = rates.iter().map(u32::to_string).collect();
            return Err(format!("{name} has {} pictures a second, not {fps}.", list.join(", ")));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    const WISH: Wish = Wish { size: (1920, 1080), fps: 60, quality: Quality::Picture(65), key: 2, effort: Effort::Normal, profile: "" };

    #[test]
    fn the_lists_are_whole_and_apart() {
        let (streams, files): (HashSet<Codec>, HashSet<Codec>) = (STREAMED.iter().map(|s| s.codec).collect(), RECORDED.iter().map(|r| r.codec).collect());
        assert_eq!((streams.len(), files.len()), (STREAMED.len(), RECORDED.len()), "nothing is in one twice");
        for family in Family::ALL {
            assert!(RECORDED.iter().any(|r| r.family == family), "nothing to record for {}", family.name());
        }
        let of = |family| STREAMED.iter().filter(|s| s.family == family).count();
        assert_eq!(Family::ALL.map(of), [3, 2, 0, 0, 0, 4], "RTMP has nothing for editing, without loss, or for capture");
        assert!(streams.difference(&files).all(|c| matches!(c, Codec::ScreenVideo | Codec::ScreenVideo2)));
        let names: HashSet<&str> = files.union(&streams).map(|c| c.name()).collect();
        assert_eq!(names.len(), files.union(&streams).count());
    }

    #[test]
    fn what_is_in_the_wrong_list_says_why() {
        assert!(streamed(Codec::ProRes).err().unwrap().contains("cannot be streamed"));
        assert!(streamed(Codec::Ffv1).is_err() && streamed(Codec::UtVideo).is_err() && streamed(Codec::Mpeg2).is_err());
        assert!(recorded(Codec::ScreenVideo).err().unwrap().contains("cannot be recorded"));
        assert_eq!((Codec::H264.carried(), Codec::Av1.carried(), Codec::ProRes.carried()), (Some(Carried::Old(7)), Some(Carried::New(b"av01")), None));
    }

    #[test]
    fn a_recording_is_only_made_if_it_can_be() {
        let check = |codec, file, size, fps| recorded(codec).unwrap().check(file, size, fps);
        assert_eq!(check(Codec::ProRes, Container::Mov, (1920, 1080), 60), Ok(()));
        assert!(check(Codec::ProRes, Container::Mp4, (1920, 1080), 60).unwrap_err().contains("QuickTime (.mov)"), "it says where it fits");
        assert!(check(Codec::Mpeg2, Container::Mkv, (1920, 1080), 120).unwrap_err().contains("not 120"));
        assert!(check(Codec::H263, Container::Mkv, (3840, 2160), 60).unwrap_err().contains("2048x1152"));
        assert!(check(Codec::Hap, Container::Mov, (1366, 768), 60).unwrap_err().contains("4 divides"));
        assert!(check(Codec::DnxHr, Container::Mov, (160, 90), 60).is_err() && check(Codec::CineForm, Container::Mov, (1920, 1080), 60).is_ok());
        for one in RECORDED {
            assert!(!one.files.is_empty() && !one.tools.is_empty(), "{}", one.codec.name());
        }
    }

    #[test]
    fn ffmpeg_is_told_what_was_chosen() {
        let told = |tool: &Tool, wish: Wish, profiles: &[Profile]| tool.arguments(&wish, profiles).join(" ");
        assert_eq!(told(&X264, Wish { quality: Quality::Picture(100), ..WISH }, &[]), "-c:v libx264 -bf 0 -preset veryfast -g 120 -crf 12 -pix_fmt yuv420p");
        assert_eq!(told(&X264, Wish { quality: Quality::Steady(6_000_000), effort: Effort::Low, ..WISH }, &[]), "-c:v libx264 -bf 0 -preset ultrafast -g 120 -b:v 6000000 -minrate 6000000 -maxrate 6000000 -bufsize 6000000 -pix_fmt yuv420p");
        let prores = recorded(Codec::ProRes).unwrap();
        assert_eq!(told(&prores.tools[0], Wish { profile: "422 Proxy", ..WISH }, prores.profiles), "-c:v prores_ks -vendor apl0 -profile:v proxy -pix_fmt yuv422p10le");
        assert!(told(&prores.tools[0], Wish { profile: "what?", ..WISH }, prores.profiles).contains("-profile:v hq"), "one that is not there becomes the usual one");
        // One bit for each dot would be 124 416 kbps.
        assert!(told(&recorded(Codec::Vc2).unwrap().tools[0], Wish { quality: Quality::Picture(0), ..WISH }, &[]).contains("-b:v 186624k"));
    }
}

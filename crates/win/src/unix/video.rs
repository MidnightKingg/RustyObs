//! The pictures and the sound of files, one after another: films and songs through FFmpeg, animated GIF, and slides.

use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use image::codecs::gif::GifDecoder;
use image::{AnimationDecoder, Frames};
use umbercast_core::RATE;
use umbercast_core::mix::Frame;
use umbercast_core::project::Size;
use wgpu::TextureFormat;

use crate::clock::SECOND;
use crate::ffmpeg::{self, Run};
use crate::gpu::{Gpu, Picture};
use crate::pool::Pool;
use crate::slide::{Shown, Slide, Tools};
use crate::{Error, Result, say, wrong};

/// There is nothing in a file that could be played.
pub(crate) fn not_known() -> Error {
    wrong("FFmpeg cannot read this kind of file")
}

/// Why a file cannot be played.
pub(crate) fn explain(file: &Path, e: &Error) -> String {
    format!("{}: {}.", file.file_name().unwrap_or(file.as_os_str()).to_string_lossy(), say(e))
}

/// The pictures in a file.
#[derive(Clone, Debug, PartialEq)]
struct Track {
    index: u32,
    size: Size,
    /// So many pictures in so many seconds.
    rate: (i64, i64),
    see_through: bool,
    /// The decoder that knows of see-through ones, where that is not the usual one.
    decoder: Option<&'static str>,
    matrix: &'static str,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct About {
    long: i64,
    pictures: Option<Track>,
    sound: bool,
}

impl About {
    /// Asked once for as long as the file stays as it is: for its pictures and its sound, and each time it begins again.
    fn of(file: &Path) -> Result<Self> {
        static KNOWN: Mutex<VecDeque<(PathBuf, Option<SystemTime>, About)>> = Mutex::new(VecDeque::new());
        let changed = file.metadata().ok().filter(|m| m.is_file()).ok_or_else(|| wrong("it is not there"))?.modified().ok();
        if let Some((.., about)) = KNOWN.lock().unwrap().iter().find(|(name, at, _)| name == file && *at == changed && at.is_some()) {
            return Ok(about.clone());
        }
        let what = "stream=index,codec_type,codec_name,width,height,r_frame_rate,avg_frame_rate,color_space,pix_fmt:stream_disposition=attached_pic:stream_tags=alpha_mode:stream_side_data=rotation:format=duration";
        let about = Self::read(&ffmpeg::get().ok_or_else(ffmpeg::missing)?.about(file, what)?.ok_or_else(not_known)?);
        let mut known = KNOWN.lock().unwrap();
        known.retain(|(name, ..)| name != file);
        known.push_front((file.to_owned(), changed, about.clone()));
        known.truncate(100);
        Ok(about)
    }

    fn read(said: &str) -> Self {
        let (mut this, mut part) = (Self::default(), HashMap::new());
        for line in said.lines() {
            match line.trim() {
                "[STREAM]" | "[FORMAT]" => part.clear(),
                "[/STREAM]" if part.get("codec_type") == Some(&"audio") => this.sound = true,
                "[/STREAM]" if this.pictures.is_none() => this.pictures = track(&part),
                "[/FORMAT]" => this.long = part.get("duration").and_then(|d| d.parse::<f64>().ok()).map_or(0, |d| (d * SECOND as f64) as i64),
                line => _ = line.split_once('=').map(|(name, value)| part.insert(name, value)),
            }
        }
        this
    }
}

fn track(about: &HashMap<&str, &str>) -> Option<Track> {
    let number = |name: &str| about.get(name)?.parse::<i32>().ok();
    // The cover of a song is no film.
    if about.get("codec_type") != Some(&"video") || number("DISPOSITION:attached_pic") == Some(1) {
        return None;
    }
    let (wide, high) = (number("width").filter(|w| *w > 0)? as u32, number("height").filter(|h| *h > 0)? as u32);
    let rate = |name: &str, most: i64| {
        let (count, seconds) = about.get(name)?.split_once('/')?;
        let (count, seconds) = (count.parse::<i64>().ok()?, seconds.parse::<i64>().ok()?);
        (count > 0 && seconds > 0 && count <= most * seconds).then_some((count, seconds))
    };
    let solid = about.get("TAG:alpha_mode").is_some_and(|a| *a != "0");
    let format = about.get("pix_fmt").copied().unwrap_or_default();
    Some(Track {
        index: number("index")? as u32,
        // FFmpeg turns them the right way up.
        size: if number("rotation").is_some_and(|r| r % 180 != 0) { (high, wide) } else { (wide, high) },
        // The first is what times are counted in: with pictures at any time, that can be thousands.
        rate: rate("r_frame_rate", 120).or_else(|| rate("avg_frame_rate", 240)).unwrap_or((30, 1)),
        see_through: solid || ["yuva", "gbrap", "rgba", "bgra", "argb", "abgr", "ya8", "ya16"].iter().any(|a| format.starts_with(a)),
        decoder: match about.get("codec_name") {
            Some(&"vp8") if solid => Some("libvpx"),
            Some(&"vp9") if solid => Some("libvpx-vp9"),
            _ => None,
        },
        // One that does not say is taken for what nearly all are.
        matrix: match about.get("color_space") {
            Some(&"smpte170m" | &"bt470bg") => "bt601",
            Some(&"bt2020nc" | &"bt2020c") => "bt2020",
            _ => "bt709",
        },
    })
}

/// Starts to read `file` at this second of it. Nothing but the file itself is opened, whatever it says.
fn read(file: &Path, from: f64, before: &[&str], after: &[String]) -> Result<Run> {
    let ffmpeg = ffmpeg::get().ok_or_else(ffmpeg::missing)?;
    let mut args: Vec<String> = ["-nostdin", "-protocol_whitelist", "file,pipe"].iter().chain(before).map(|a| (*a).to_owned()).collect();
    if from > 0.0 {
        args.extend(["-ss".to_owned(), format!("{from:.6}")]);
    }
    args.extend(["-i".to_owned(), format!("file:{}", file.display())]);
    args.extend_from_slice(after);
    args.push("pipe:1".into());
    Ok(ffmpeg.run(&args, true)?)
}

/// How long it may take to end after its last picture.
const PATIENCE: Duration = Duration::from_secs(2);

fn is_gif(file: &Path) -> bool {
    let mut head = [0; 6];
    File::open(file).and_then(|mut f| f.read_exact(&mut head)).is_ok() && matches!(&head, b"GIF87a" | b"GIF89a")
}

/// How large the pictures of a file are, without making any. Nothing if it has none.
pub(crate) fn size(file: &Path) -> Result<Option<Size>> {
    if is_gif(file) { Gif::open(file).map(|gif| Some(gif.size)) } else { Ok(About::of(file)?.pictures.map(|p| p.size)) }
}

/// The pictures of a file.
pub(crate) enum Film {
    Read(Box<Reader>),
    Gif(Gif),
    Slide(Slide),
}

impl Film {
    /// Nothing if there are no pictures in the file.
    pub fn open(tools: &Tools, _: &mut Pool, file: &Path) -> Result<Option<Self>> {
        if is_gif(file) {
            return Gif::open(file).map(|gif| Some(Self::Gif(gif)));
        }
        let about = About::of(file)?;
        about.pictures.map(|track| Reader::new(&tools.gpu, file, track, about.long).map(|r| Self::Read(Box::new(r)))).transpose()
    }

    /// How long the file says it is; 0 if it does not.
    pub fn long(&self) -> i64 {
        match self {
            Self::Read(reader) => reader.long,
            Self::Gif(gif) => gif.long,
            Self::Slide(slide) => slide.every,
        }
    }

    pub fn next(&mut self, tools: &Tools, pool: &mut Pool) -> Result<Option<Shown>> {
        match self {
            Self::Read(reader) => reader.next(tools, pool),
            Self::Gif(gif) => gif.next(&tools.gpu),
            Self::Slide(slide) => slide.next(tools, pool),
        }
    }

    /// The next picture is the one at `to` or one before it.
    pub fn seek(&mut self, to: i64) -> Result<()> {
        match self {
            Self::Read(reader) => {
                (reader.run, reader.over) = (None, false);
                reader.first = to.max(0) * reader.track.rate.0 / reader.track.rate.1 / SECOND;
                reader.n = reader.first;
            }
            Self::Gif(gif) => *gif = Gif::open(&gif.file)?,
            Self::Slide(slide) => slide.n = 0,
        }
        Ok(())
    }
}

/// FFmpeg, as it gives one picture after another.
/// shortcut: decoded by the processor, and at one rate for all of a file. Let the graphics card do it once somebody's
/// films are too large for that.
pub(crate) struct Reader {
    file: PathBuf,
    track: Track,
    long: i64,
    /// Started when the first picture is asked for.
    run: Option<Run>,
    over: bool,
    /// The number of the next picture, and of the first since the last start.
    n: i64,
    first: i64,
    planes: Planes,
}

/// A picture as FFmpeg gives it, on its way to the graphics card.
pub(crate) struct Planes {
    size: Size,
    see_through: bool,
    bytes: Vec<u8>,
    tint: Vec<u8>,
    /// How bright it is, its colours for two by two pixels, and how opaque it is.
    parts: [Picture; 3],
}

impl Planes {
    pub fn new(gpu: &Gpu, size: Size, see_through: bool) -> Result<Self> {
        let half = (size.0.div_ceil(2), size.1.div_ceil(2));
        let plane = |size, format| -> Result<Picture> { Ok(Picture::of(gpu.texture(size, format)?, size, true)) };
        let solid = if see_through { size } else { (1, 1) };
        let parts = [plane(size, TextureFormat::R8Unorm)?, plane(half, TextureFormat::Rg8Unorm)?, plane(solid, TextureFormat::R8Unorm)?];
        let (whole, tint) = (size.0 as usize * size.1 as usize, half.0 as usize * half.1 as usize * 2);
        Ok(Self { size, see_through, bytes: vec![0; whole + tint + if see_through { whole } else { 0 }], tint: Vec::new(), parts })
    }

    /// Takes the next one, if there is one.
    pub fn read(&mut self, from: &mut impl Read) -> bool {
        from.read_exact(&mut self.bytes).is_ok()
    }

    /// Makes a picture of what was read.
    pub fn join(&mut self, tools: &Tools, pool: &mut Pool) -> Result<Picture> {
        let (gpu, size) = (&tools.gpu, self.size);
        let whole = size.0 as usize * size.1 as usize;
        let tints = self.bytes.len() - if self.see_through { whole } else { 0 };
        let (light, tint) = self.bytes[..tints].split_at(whole);
        gpu.fill(&self.parts[0].view, light, size.0);
        if self.see_through {
            let (blue, red) = tint.split_at(tint.len() / 2);
            self.tint.clear();
            self.tint.extend(blue.iter().zip(red).flat_map(|(b, r)| [*b, *r]));
            gpu.fill(&self.parts[1].view, &self.tint, size.0.div_ceil(2) * 2);
            gpu.fill(&self.parts[2].view, &self.bytes[tints..], size.0);
        } else {
            gpu.fill(&self.parts[1].view, tint, size.0.div_ceil(2) * 2);
        }
        let canvas = pool.canvas(gpu, size, !self.see_through)?;
        let [light, tint, solid] = &self.parts;
        tools.composer.join(&light.view, &tint.view, self.see_through.then_some(&solid.view), &canvas)?;
        Ok(canvas.picture)
    }
}

impl Reader {
    fn new(gpu: &Gpu, file: &Path, track: Track, long: i64) -> Result<Self> {
        let planes = Planes::new(gpu, track.size, track.see_through)?;
        Ok(Self { file: file.to_owned(), long, run: None, over: false, n: 0, first: 0, planes, track })
    }

    fn start(&self) -> Result<Run> {
        let Track { index, size: (wide, high), rate: (count, seconds), see_through, decoder, matrix } = &self.track;
        // A little before it, so that rounding does not leave it out, and by less than would make two of it.
        let from = (self.n as f64 - 0.25) * *seconds as f64 / *count as f64;
        let format = if *see_through { "yuva420p" } else { "nv12" };
        let filter = format!("scale={wide}:{high}:in_color_matrix={matrix}:out_color_matrix=bt709:out_range=tv,fps={count}/{seconds}:start_time=0,format={format}");
        let before = decoder.map(|d| ["-c:v", d]);
        read(&self.file, from, before.as_ref().map_or(&[], |b| &b[..]), &["-map".into(), format!("0:{index}"), "-vf".into(), filter, "-f".into(), "rawvideo".into()])
    }

    fn next(&mut self, tools: &Tools, pool: &mut Pool) -> Result<Option<Shown>> {
        if self.over {
            return Ok(None);
        }
        if self.run.is_none() {
            self.run = Some(self.start()?);
        }
        let there = self.run.as_mut().and_then(|r| r.output.as_mut()).is_some_and(|from| self.planes.read(from));
        if !there {
            self.over = true;
            let ended = self.run.take().map_or(Ok(()), |r| r.finish(PATIENCE));
            // What is damaged later on ends where it is.
            return if self.n == self.first { ended.map(|()| None).map_err(wrong) } else { Ok(None) };
        }
        let picture = self.planes.join(tools, pool)?;
        let time = |n: i64| (i128::from(n) * i128::from(SECOND) * i128::from(self.track.rate.1) / i128::from(self.track.rate.0)) as i64;
        self.n += 1;
        Ok(Some(Shown { at: time(self.n - 1), long: time(self.n) - time(self.n - 1), picture }))
    }
}

/// The sound of a file.
pub(crate) struct Voice {
    file: PathBuf,
    long: i64,
    /// Samples a second of the file.
    rate: i64,
    run: Option<Run>,
    /// The sample that comes next.
    n: i64,
    /// What came since the beginning, while that is not much: what is short and goes round is not read again each time.
    kept: Vec<Frame>,
    /// That is all of it.
    whole: bool,
}

/// How many samples are kept, and how many come at once.
const KEPT: i64 = RATE as i64 * 20;
const PIECE: i64 = 1024;

impl Voice {
    /// Nothing if there is no sound in it. `speed` is in percent: if it is not 100, there are fewer or more
    /// samples than `RATE` for each second of the file.
    pub fn open(file: &Path, speed: u32) -> Result<Option<Self>> {
        let about = About::of(file)?;
        Ok(about.sound.then(|| Self { file: file.to_owned(), long: about.long, rate: i64::from(RATE * 100 / speed.max(1)), run: None, n: 0, kept: Vec::new(), whole: false }))
    }

    pub fn long(&self) -> i64 {
        self.long
    }

    /// The next piece, and when it is heard.
    pub fn next(&mut self) -> Result<Option<(i64, Vec<Frame>)>> {
        let piece = if self.whole {
            let from = self.n.min(self.kept.len() as i64) as usize;
            self.kept[from..].iter().take(PIECE as usize).copied().collect()
        } else {
            if self.run.is_none() {
                let sound = format!("-map 0:a:0 -af aresample=async=1:first_pts=0 -ac 2 -ar {} -f f32le", self.rate);
                self.run = Some(read(&self.file, self.n as f64 / self.rate as f64, &[], &sound.split(' ').map(str::to_owned).collect::<Vec<_>>())?);
            }
            let mut bytes = Vec::new();
            if let Some(from) = self.run.as_mut().and_then(|r| r.output.as_mut()) {
                from.take(PIECE as u64 * 8).read_to_end(&mut bytes)?;
            }
            let piece: Vec<Frame> = bytes.as_chunks::<4>().0.as_chunks::<2>().0.iter().map(|side| side.map(f32::from_le_bytes)).collect();
            if self.kept.len() as i64 == self.n && self.n < KEPT {
                self.whole = piece.is_empty();
                self.kept.extend(&piece);
            }
            piece
        };
        let at = (i128::from(self.n) * i128::from(SECOND) / i128::from(self.rate)) as i64;
        self.n += piece.len() as i64;
        Ok((!piece.is_empty()).then_some((at, piece)))
    }

    pub fn seek(&mut self, to: i64) -> Result<()> {
        (self.run, self.n) = (None, (i128::from(to.max(0)) * i128::from(self.rate) / i128::from(SECOND)) as i64);
        Ok(())
    }
}

/// An animated GIF. Each of its pictures changes a part of the one before.
pub(crate) struct Gif {
    file: PathBuf,
    frames: Frames<'static>,
    at: i64,
    long: i64,
    size: Size,
}

/// The largest that is taken for one.
const LARGE: u16 = 8192;

/// How long a picture is shown that says so many milliseconds.
fn stays(millis: i64) -> i64 {
    // Who writes none, or next to none, means what browsers make of it.
    if millis > 10 { millis * SECOND / 1000 } else { SECOND / 10 }
}

impl Gif {
    fn open(file: &Path) -> Result<Self> {
        let damaged = || wrong("it is damaged");
        let mut options = gif::DecodeOptions::new();
        options.skip_frame_decoding(true);
        let mut about = options.read_info(BufReader::new(File::open(file)?)).map_err(|_| damaged())?;
        let (size, mut long) = ((about.width(), about.height()), 0);
        // One that ends too soon is shown as far as it goes.
        while let Ok(Some(frame)) = about.next_frame_info() {
            if frame.width.max(frame.height) > LARGE {
                return Err(damaged());
            }
            long += stays(i64::from(frame.delay) * 10);
        }
        if size.0.min(size.1) == 0 || size.0.max(size.1) > LARGE || long == 0 {
            return Err(damaged());
        }
        let frames = GifDecoder::new(BufReader::new(File::open(file)?)).map_err(|_| damaged())?.into_frames();
        Ok(Self { file: file.to_owned(), frames, at: 0, long, size: (size.0.into(), size.1.into()) })
    }

    fn next(&mut self, gpu: &Gpu) -> Result<Option<Shown>> {
        let Some(frame) = self.frames.next() else { return Ok(None) };
        let frame = frame.map_err(|_| wrong("it is damaged"))?;
        let (count, of) = frame.delay().numer_denom_ms();
        let (at, long) = (self.at, stays(i64::from(count) / i64::from(of.max(1))));
        self.at += long;
        let mut pixels = frame.into_buffer().into_raw();
        // A pixel is there or not: nothing is half see-through.
        pixels.as_chunks_mut::<4>().0.iter_mut().for_each(|p| if p[3] == 0 { *p = [0; 4] } else { p.swap(0, 2) });
        Ok(Some(Shown { at, long, picture: Picture::from_pixels(gpu, self.size, &pixels, false)? }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gif_with_a_picture_as_large_as_the_memory_is_refused() {
        let file = std::env::temp_dir().join(format!("umbercast-win-{}-large.gif", std::process::id()));
        // One of 20000 x 20000 in one of 1 x 1.
        let mut gif = b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff,\0\0\0\0".to_vec();
        gif.extend([0x20, 0x4E, 0x20, 0x4E, 0, 2, 2, 0x44, 0x01, 0, 0x3B]);
        std::fs::write(&file, gif).unwrap();
        let why = Gif::open(&file).err().unwrap();
        assert!(say(&why).contains("damaged"), "{why:?}");
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn it_is_known_what_is_in_a_file() {
        let phone = "[STREAM]\nindex=0\ncodec_name=hevc\ncodec_type=video\nwidth=1920\nheight=1080\npix_fmt=yuv420p\ncolor_space=smpte170m\nr_frame_rate=90000/1\navg_frame_rate=2997/100\nDISPOSITION:attached_pic=0\n[SIDE_DATA]\nrotation=-90\n[/SIDE_DATA]\n[/STREAM]\n[STREAM]\nindex=1\ncodec_type=audio\n[/STREAM]\n[FORMAT]\nduration=2.5\n[/FORMAT]\n";
        let track = Track { index: 0, size: (1080, 1920), rate: (2997, 100), see_through: false, decoder: None, matrix: "bt601" };
        assert_eq!(About::read(phone), About { long: SECOND * 5 / 2, pictures: Some(track), sound: true });
        let song = "[STREAM]\nindex=0\ncodec_type=audio\n[/STREAM]\n[STREAM]\nindex=1\ncodec_type=video\nwidth=500\nheight=500\nDISPOSITION:attached_pic=1\n[/STREAM]\n[FORMAT]\nduration=N/A\n[/FORMAT]\n";
        assert_eq!(About::read(song), About { long: 0, pictures: None, sound: true });
        let clear = About::read("[STREAM]\nindex=2\ncodec_name=vp9\ncodec_type=video\nwidth=64\nheight=64\npix_fmt=yuv420p\nr_frame_rate=30/1\nTAG:alpha_mode=1\n[/STREAM]\n").pictures.unwrap();
        assert_eq!((clear.see_through, clear.decoder, clear.rate, clear.index), (true, Some("libvpx-vp9"), (30, 1), 2));
    }
}

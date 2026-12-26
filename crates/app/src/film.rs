//! The file of a recording. Umbercast writes it itself where it can; else FFmpeg does, which gets the
//! pictures and the sound through a pipe.

use std::fs::File;
use std::io::{self, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::ChildStdin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use umbercast_core::mkv::Mkv;
use umbercast_core::mp4::{Mp4, Track};
use umbercast_core::{AudioFormat, Codec, Container, Packet, VideoFormat};
use umbercast_win::encode::Settings as Encoding;
use umbercast_win::ffmpeg::{Ffmpeg, Run};

use crate::settings::{Naming, Split};

/// How long FFmpeg may take for what it still has when the recording ends.
const PATIENCE: Duration = Duration::from_secs(60);

/// How a recording is made.
#[derive(Clone)]
pub struct Take {
    pub encoding: Encoding,
    pub file: Container,
    /// Who writes the file if not Umbercast, and what it is told about the pictures.
    pub through: Option<(Arc<Ffmpeg>, Vec<String>)>,
    /// A bit for each track of sound that is in it.
    pub tracks: u8,
    pub naming: Naming,
    pub split: Split,
}

impl Default for Take {
    fn default() -> Self {
        Self { encoding: Encoding::default(), file: Container::default(), through: None, tracks: 1, naming: Naming::default(), split: Split::default() }
    }
}

impl Take {
    /// What a file that begins now is called, without its ending.
    pub fn name(&self, before: &str, after: &str) -> String {
        self.naming.name(before, after, self.encoding.fps, self.encoding.size)
    }
}

/// A file that is on the disk, and not only on its way there, after each piece: it has to be there after a
/// power cut too.
pub struct Lasting(File);

impl Write for Lasting {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.write(data)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.sync_data()
    }
}

impl Seek for Lasting {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.0.seek(to)
    }
}

pub enum Film {
    Mp4(Mp4<Lasting>),
    Mkv(Mkv<Lasting>),
    Ffmpeg(Piped),
}

pub struct Piped {
    to: Mkv<ChildStdin>,
    run: Run,
    file: PathBuf,
    /// How large the file was, and when that was looked up.
    size: (Instant, u64),
}

impl Film {
    /// Whether Umbercast can write such a file itself.
    pub fn takes(codec: Codec, file: Container) -> bool {
        match file {
            Container::Mp4 => Mp4::<File>::takes(codec),
            Container::Mkv => Self::travels(codec),
            _ => false,
        }
    }

    /// Whether what an encoder made of a picture can be put into a file as it is.
    pub fn travels(codec: Codec) -> bool {
        codec != Codec::Raw && Mkv::<File>::takes(codec)
    }

    /// `new`: the empty file that is at `path`.
    pub fn begin(take: &Take, new: File, path: &Path, video: &VideoFormat, audio: &[AudioFormat]) -> io::Result<Self> {
        let Some((ffmpeg, picture)) = &take.through else {
            return Ok(match take.file {
                Container::Mp4 => Self::Mp4(Mp4::new(Lasting(new), std::iter::once(Track::Video(video.clone())).chain(audio.iter().cloned().map(Track::Audio)).collect())?),
                _ => Self::Mkv(Mkv::new(Lasting(new), video, audio)?),
            });
        };
        drop(new);
        let sound = match take.file {
            // It has no usual way for AAC, and no times: so the sound has to begin with the picture.
            Container::Avi => "-c:a pcm_s16le -af aresample=async=1:first_pts=0",
            Container::Webm => "-c:a libopus -b:a 160k",
            _ => "-c:a copy",
        };
        let more = match take.file {
            // Can be played even if nobody ends it, and is a usual one if somebody does. The list says when the
            // sound begins, which is a little after the picture.
            Container::Mp4 | Container::Mov if ffmpeg.lasting => "-movflags +hybrid_fragmented -use_editlist 1",
            _ => "",
        };
        let words = |text: &str| text.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
        let mut args = words("-f matroska -i pipe:0 -map 0:v -map 0:a");
        args.extend(picture.iter().cloned());
        args.extend(words(sound));
        args.extend(words(more));
        args.push(format!("file:{}", path.display()));
        let mut run = ffmpeg.run(&args, false)?;
        let to = run.input.take().ok_or_else(|| io::Error::other("FFmpeg cannot be talked with"))?;
        Ok(Self::Ffmpeg(Piped { to: Mkv::new(to, video, audio)?, run, file: path.to_owned(), size: (Instant::now(), 0) }))
    }

    /// Track 0 has the pictures, those after it the sounds.
    pub fn push(&mut self, track: usize, packet: Packet) -> io::Result<()> {
        match self {
            Self::Mp4(film) => film.push(track, packet),
            Self::Mkv(film) => film.push(track, packet),
            Self::Ffmpeg(film) => film.to.push(track, packet),
        }
    }

    /// Marks in it, if it can have some: when in milliseconds, and their names.
    pub fn chapters(&mut self) -> Option<&mut Vec<(i64, String)>> {
        match self {
            Self::Mp4(film) => Some(&mut film.chapters),
            Self::Mkv(film) => Some(&mut film.chapters),
            Self::Ffmpeg(_) => None,
        }
    }

    /// How large the file is so far.
    pub fn size(&mut self) -> u64 {
        match self {
            Self::Mp4(film) => film.size(),
            Self::Mkv(film) => film.size(),
            Self::Ffmpeg(Piped { file, size, .. }) => {
                if size.0.elapsed() > Duration::from_millis(500) {
                    *size = (Instant::now(), std::fs::metadata(file).map_or(size.1, |m| m.len()));
                }
                size.1
            }
        }
    }

    /// Ends it, even after an error: what is there is worth its index.
    pub fn finish(self) -> Result<(), String> {
        let cannot = |e: io::Error| format!("The recording cannot be written: {e}");
        match self {
            Self::Mp4(film) => film.finish().map(drop).map_err(cannot),
            Self::Mkv(film) => film.finish_file().map(drop).map_err(cannot),
            Self::Ffmpeg(Piped { to, run, .. }) => {
                // Dropped, the pipe says that there is no more.
                let given = to.finish().map(drop).map_err(cannot);
                // If it ended by itself, that is what has to be said, and not that the pipe is gone.
                run.finish(PATIENCE).map_err(|why| format!("The recording cannot be written. {why}")).and(given)
            }
        }
    }
}

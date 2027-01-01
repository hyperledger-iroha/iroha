//! ASCII prologue and the playback handle retained for the whole monitor session.
use crate::{ascii::AsciiAnimator, etenraku};
use eyre::{Context as _, Result};
use ratatui::{buffer::Buffer, layout::Rect, style::Color, text::Span, widgets::Widget as _};
use std::io::Write;
use tokio::{
    process::Child,
    time::{Duration, sleep},
};

#[cfg(any(
    target_os = "macos",
    target_os = "windows",
    all(target_os = "linux", feature = "linux-builtin-synth")
))]
use maudio::device::DeviceOps as _;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MusicStatus {
    On,
    Off,
    Unavailable,
}

pub enum ThemePlayback {
    Silent,
    Unavailable,
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", feature = "linux-builtin-synth")
    ))]
    Ensemble(maudio::device::Device<f32>),
    /// An external player and the built-in score it reads, if it plays that one.
    Midi(Child, Option<etenraku::DemoMidiFile>),
}
#[derive(Default)]
pub struct ThemeOptions {
    pub animate: bool,
    pub audio: bool,
    pub midi_player: Option<String>,
    pub midi_file: Option<String>,
}
impl ThemeOptions {
    #[allow(clippy::future_not_send)]
    pub async fn play(&self) -> Result<ThemePlayback> {
        self.play_with(start_ensemble).await
    }
    async fn play_with(
        &self,
        start: impl FnOnce() -> Result<ThemePlayback>,
    ) -> Result<ThemePlayback> {
        let playback = if self.audio {
            self.start_audio(start)?
        } else {
            ThemePlayback::Silent
        };
        if self.animate {
            render_ascii_intro(std::io::stdout()).await?;
        }
        Ok(playback)
    }
    fn start_audio(&self, start: impl FnOnce() -> Result<ThemePlayback>) -> Result<ThemePlayback> {
        if let Some(player) = &self.midi_player {
            let mut command = tokio::process::Command::new(player);
            let score = if let Some(path) = &self.midi_file {
                command.arg(path);
                None
            } else {
                let score = etenraku::write_demo_midi_file().wrap_err("write theme midi")?;
                command.arg(score.path());
                Some(score)
            };
            let child = command
                .kill_on_drop(true)
                .spawn()
                .wrap_err("spawn midi player")?;
            Ok(ThemePlayback::Midi(child, score))
        } else {
            // Keep monitoring usable without a device. The footer offers a retry.
            Ok(start().unwrap_or(ThemePlayback::Unavailable))
        }
    }
}
impl ThemePlayback {
    pub fn status(&mut self) -> MusicStatus {
        match self {
            Self::Silent => MusicStatus::Off,
            Self::Unavailable => MusicStatus::Unavailable,
            #[cfg(any(
                target_os = "macos",
                target_os = "windows",
                all(target_os = "linux", feature = "linux-builtin-synth")
            ))]
            Self::Ensemble(device) => {
                if device.is_started() {
                    MusicStatus::On
                } else {
                    MusicStatus::Off
                }
            }
            Self::Midi(child, _) => match child.try_wait() {
                Ok(None) => MusicStatus::On,
                Ok(Some(_)) => MusicStatus::Off,
                Err(_) => MusicStatus::Unavailable,
            },
        }
    }

    pub async fn toggle(&mut self, options: &ThemeOptions) {
        // Pause the callback in place so the score and room tails resume together.
        #[cfg(any(
            target_os = "macos",
            target_os = "windows",
            all(target_os = "linux", feature = "linux-builtin-synth")
        ))]
        if let Self::Ensemble(device) = self {
            let result = if device.is_started() {
                device.device_stop()
            } else {
                device.device_start()
            };
            if result.is_err() {
                *self = Self::Unavailable;
            }
            return;
        }
        if self.status() == MusicStatus::On {
            self.stop().await;
        } else {
            *self = options
                .start_audio(start_ensemble)
                .unwrap_or(Self::Unavailable);
        }
    }

    #[allow(clippy::future_not_send)]
    pub async fn stop(&mut self) {
        match std::mem::replace(self, Self::Silent) {
            Self::Silent | Self::Unavailable => {}
            #[cfg(any(
                target_os = "macos",
                target_os = "windows",
                all(target_os = "linux", feature = "linux-builtin-synth")
            ))]
            Self::Ensemble(mut device) => {
                let _ = device.device_stop();
            }
            Self::Midi(mut child, _score) => {
                let _ = child.kill().await;
            }
        }
    }
}

#[cfg(any(
    target_os = "macos",
    target_os = "windows",
    all(target_os = "linux", feature = "linux-builtin-synth")
))]
fn start_ensemble() -> Result<ThemePlayback> {
    Ok(ThemePlayback::Ensemble(crate::synth::start_output(None)?))
}
#[cfg(not(any(
    target_os = "macos",
    target_os = "windows",
    all(target_os = "linux", feature = "linux-builtin-synth")
)))]
fn start_ensemble() -> Result<ThemePlayback> {
    Err(eyre::eyre!("built-in audio is unavailable in this build"))
}
/// The scene as colored text. Raw mode needs a carriage return after each row.
fn ansi_rows(scene: &Buffer) -> String {
    use std::fmt::Write as _;
    let mut text = String::new();
    for row in scene.content().chunks(usize::from(scene.area.width.max(1))) {
        let mut ink = Color::Reset;
        let mut cells = row.iter();
        while let Some(cell) = cells.next() {
            if cell.fg != ink
                && let Color::Rgb(red, green, blue) = cell.fg
            {
                let _ = write!(text, "\x1b[38;2;{red};{green};{blue}m");
                ink = cell.fg;
            }
            text.push_str(cell.symbol());
            // A wide glyph owns the following blank cell.
            for _ in 1..Span::raw(cell.symbol()).width() {
                cells.next();
            }
        }
        text.push_str("\x1b[0m\r\n");
    }
    text
}
async fn render_ascii_intro(mut output: impl Write + Send) -> Result<()> {
    let mut anim = AsciiAnimator::default();
    for _ in 0..6 {
        let mut scene = Buffer::empty(Rect::new(0, 0, 72, 20));
        anim.render(scene.area, &mut scene);
        writeln!(
            output,
            "\x1b[2J\x1b[H{}\r\n   ♪  Etenraku  ·  越天楽  ♪   \r",
            ansi_rows(&scene)
        )
        .wrap_err("write intro")?;
        output.flush().wrap_err("flush intro")?;
        sleep(Duration::from_millis(140)).await;
        anim.advance();
    }
    sleep(Duration::from_millis(220)).await;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intro_rows_carry_color_and_skip_wide_glyph_cells() {
        let mut scene = Buffer::empty(Rect::new(0, 0, 4, 2));
        scene.set_string(0, 0, "祭ab", Color::Rgb(1, 2, 3));
        assert_eq!(
            ansi_rows(&scene),
            "\x1b[38;2;1;2;3m祭ab\x1b[0m\r\n    \x1b[0m\r\n"
        );
    }

    #[tokio::test]
    async fn intro_reports_a_broken_output_pipe() {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let error = render_ascii_intro(writer).await.unwrap_err();
        assert_eq!(
            error.downcast_ref::<std::io::Error>().unwrap().kind(),
            std::io::ErrorKind::BrokenPipe
        );
    }

    #[tokio::test]
    async fn intro_renders_without_audio() {
        let playback = ThemeOptions {
            animate: true,
            ..ThemeOptions::default()
        }
        .play_with(|| panic!("a muted intro must not open a device"))
        .await
        .expect("play intro");
        assert!(matches!(playback, ThemePlayback::Silent));
    }

    #[tokio::test]
    async fn intro_survives_synth_start_failure() {
        let mut playback = ThemeOptions {
            animate: true,
            audio: true,
            ..ThemeOptions::default()
        }
        .play_with(|| Err(eyre::eyre!("no device")))
        .await
        .expect("intro should ignore soft-synth failure");
        assert_eq!(playback.status(), MusicStatus::Unavailable);
    }

    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", feature = "linux-builtin-synth")
    ))]
    #[tokio::test]
    async fn background_music_pauses_and_resumes_the_same_device() {
        use maudio::{backend::Backend, context::ContextBuilder, device::DeviceOps as _};
        let context = ContextBuilder::new()
            .preferred_backends([Backend::Null])
            .build()
            .unwrap();
        let options = ThemeOptions {
            audio: true,
            ..ThemeOptions::default()
        };
        let mut playback = options
            .play_with(|| {
                Ok(ThemePlayback::Ensemble(crate::synth::start_output(Some(
                    &context,
                ))?))
            })
            .await
            .unwrap();
        assert_eq!(playback.status(), MusicStatus::On);
        let ThemePlayback::Ensemble(device) = &playback else {
            panic!("expected live output");
        };
        assert!(device.is_started());
        let progress = device.get_callback_notifier();
        tokio::time::timeout(Duration::from_secs(5), async {
            while !progress.peek() {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the callback should stream PCM");
        assert!(!device.data_callback_panicked());
        playback.toggle(&options).await;
        assert_eq!(playback.status(), MusicStatus::Off);
        progress.clear();
        sleep(Duration::from_millis(70)).await;
        assert!(!progress.peek());
        playback.toggle(&options).await;
        assert_eq!(playback.status(), MusicStatus::On);
        tokio::time::timeout(Duration::from_secs(5), async {
            while !progress.peek() {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the same callback should resume");
        playback.stop().await;
        assert!(matches!(playback, ThemePlayback::Silent));
        progress.clear();
        sleep(Duration::from_millis(70)).await;
        assert!(!progress.peek());
    }
}

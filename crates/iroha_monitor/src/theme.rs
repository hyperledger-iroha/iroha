//! ASCII prologue and the playback handle retained for the whole monitor session.
use crate::{ascii::AsciiAnimator, etenraku};
use eyre::{Context as _, Result};
use std::io::Write as _;
use tokio::{
    process::Child,
    time::{Duration, sleep},
};

pub struct ThemeIntro;
pub enum ThemePlayback {
    Silent,
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", feature = "linux-builtin-synth")
    ))]
    Ensemble(maudio::device::Device<f32>),
    Midi(Child),
}
#[derive(Default, Clone)]
pub struct ThemeOptions {
    pub animate: bool,
    pub audio: bool,
    pub midi_player: Option<String>,
    pub midi_file: Option<String>,
}
impl ThemeIntro {
    pub fn new() -> Self {
        Self
    }
    #[allow(clippy::future_not_send)]
    pub async fn play(&self, options: ThemeOptions) -> Result<ThemePlayback> {
        Self::play_with(options, start_ensemble).await
    }
    async fn play_with(
        options: ThemeOptions,
        start: impl FnOnce() -> Result<ThemePlayback>,
    ) -> Result<ThemePlayback> {
        let playback = if !options.audio {
            ThemePlayback::Silent
        } else if let Some(player) = options.midi_player {
            let path = match options.midi_file {
                Some(path) => path,
                None => etenraku::write_demo_midi_file().wrap_err("write theme midi")?,
            };
            ThemePlayback::Midi(
                tokio::process::Command::new(player)
                    .arg(path)
                    .kill_on_drop(true)
                    .spawn()
                    .wrap_err("spawn midi player")?,
            )
        } else {
            start().unwrap_or_else(|err| {
                eprintln!("iroha_monitor: theme audio disabled ({err:?})");
                ThemePlayback::Silent
            })
        };
        if options.animate {
            render_ascii_intro().await?;
        }
        Ok(playback)
    }
}
impl ThemePlayback {
    #[allow(clippy::future_not_send)]
    pub async fn stop(&mut self) {
        match std::mem::replace(self, Self::Silent) {
            Self::Silent => {}
            #[cfg(any(
                target_os = "macos",
                target_os = "windows",
                all(target_os = "linux", feature = "linux-builtin-synth")
            ))]
            Self::Ensemble(mut device) => {
                let _ = device.device_stop();
            }
            Self::Midi(mut child) => {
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
async fn render_ascii_intro() -> Result<()> {
    let mut anim = AsciiAnimator::new();
    let mut stdout = std::io::stdout();
    for _ in 0..6 {
        print!("\x1b[2J\x1b[H");
        let frame = anim.frame(72);
        for line in frame {
            println!("{line}");
        }
        println!("\n   ♪  Etenraku  ·  越天楽  ♪   ");
        stdout.flush().wrap_err("flush intro")?;
        sleep(Duration::from_millis(140)).await;
        anim.advance();
    }
    sleep(Duration::from_millis(220)).await;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn intro_renders_without_audio() {
        let playback = ThemeIntro::play_with(
            ThemeOptions {
                animate: true,
                ..ThemeOptions::default()
            },
            || panic!("a muted intro must not open a device"),
        )
        .await
        .expect("play intro");
        assert!(matches!(playback, ThemePlayback::Silent));
    }

    #[tokio::test]
    async fn intro_survives_synth_start_failure() {
        let playback = ThemeIntro::play_with(
            ThemeOptions {
                animate: true,
                audio: true,
                ..ThemeOptions::default()
            },
            || Err(eyre::eyre!("no device")),
        )
        .await
        .expect("intro should ignore soft-synth failure");
        assert!(matches!(playback, ThemePlayback::Silent));
    }

    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", feature = "linux-builtin-synth")
    ))]
    #[tokio::test]
    async fn background_music_drives_a_device_without_a_player_and_stops() {
        use maudio::{backend::Backend, context::ContextBuilder, device::DeviceOps as _};
        let context = ContextBuilder::new()
            .preferred_backends([Backend::Null])
            .build()
            .unwrap();
        let mut playback = ThemeIntro::play_with(
            ThemeOptions {
                audio: true,
                ..ThemeOptions::default()
            },
            || {
                Ok(ThemePlayback::Ensemble(crate::synth::start_output(Some(
                    &context,
                ))?))
            },
        )
        .await
        .unwrap();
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
        playback.stop().await;
        assert!(matches!(playback, ThemePlayback::Silent));
        progress.clear();
        sleep(Duration::from_millis(70)).await;
        assert!(!progress.peek());
    }
}

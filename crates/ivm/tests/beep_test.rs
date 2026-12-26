#[cfg(feature = "beep")]
use ivm::IVM;
#[cfg(feature = "beep")]
#[test]
#[ignore = "plays the whole startup tune on the default audio device; needs --features beep"]
fn beep_music_runs() {
    IVM::beep_music();
}

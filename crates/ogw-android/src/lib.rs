pub mod audio;
pub mod gamepad;
pub mod gesture;
pub mod movie;
pub mod session;

#[cfg(target_os = "android")]
mod android_shell;

pub use audio::{AndroidAudioBridge, AndroidAudioMixer};
pub use gamepad::{map_android_raw_keycode, AndroidGamepadState};
pub use gesture::{TouchGesture, TouchGestureRecognizer, TouchPhase};
pub use movie::{
    format_usm_handoff_message, prepare_android_movie, prepare_android_movie_outcome,
    prepare_from_demuxer, prepare_from_usm_demuxer, usm_has_alpha_stream, AndroidMovieOutcome,
    AndroidVideoCodec, PreparedAndroidMovie, OGWV_CODEC_H264, OGWV_CODEC_MPEG1, OGWV_CODEC_MPEG2,
    OGWV_CODEC_VP9, OGWV_MAGIC,
};
pub use session::{AndroidLaunchConfig, AndroidPlayerState, AndroidSession, AndroidSessionConfig};

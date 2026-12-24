pub mod acb;
pub mod adx;
pub mod afs;
pub mod ahx;
pub mod awb;
pub mod error;
pub mod hca;
mod hca_tables;
pub mod pcm;

pub use acb::{build_synthetic_acb, AcbCue, AcbCueTable};
pub use adx::{build_synthetic_adx, decode_adx, is_adx, parse_adx_header, AdxHeader};
pub use afs::{build_synthetic_afs, AfsEntry, AfsReader};
pub use ahx::{
    decode_ahx, decode_yakusoku_voice_dat, is_ahx, is_yakusoku_voice_dat, parse_ahx_header,
    parse_yakusoku_voice_dat, AhxHeader, YakusokuVoiceDat,
};
pub use awb::{build_synthetic_afs2, AwbContainerKind, AwbEntry, AwbHeader, AwbReader};
pub use error::{AudioError, Result};
pub use hca::{
    build_synthetic_hca, decode_hca, decode_hca_with_key, hca_crc16, is_hca, parse_hca_header,
    HcaHeader,
};
pub use pcm::{AudioCodec, AudioInfo, DecodedAudio, LoopPoints, VolEnvelope};

/// Inspects a raw CRI audio stream (`ADX`, `AHX`, Gen 1.0 voice `.dat`, or `HCA`) by magic bytes without decoding PCM.
pub fn inspect_audio(data: &[u8]) -> Result<AudioInfo> {
    if is_hca(data) {
        Ok(parse_hca_header(data)?.to_audio_info())
    } else if is_adx(data) {
        Ok(parse_adx_header(data)?.to_audio_info())
    } else if is_ahx(data) {
        Ok(parse_ahx_header(data)?.to_audio_info())
    } else if is_yakusoku_voice_dat(data) {
        Ok(parse_yakusoku_voice_dat(data)?.ahx_header.to_audio_info())
    } else {
        Err(AudioError::Unsupported(format!(
            "unrecognized CRI audio magic {:02X?}",
            &data[..data.len().min(8)]
        )))
    }
}

/// Decodes a raw CRI audio stream (`ADX`, `AHX`, Gen 1.0 voice `.dat`, or `HCA`) by magic bytes into interleaved PCM16.
pub fn decode_audio(data: &[u8]) -> Result<DecodedAudio> {
    if is_hca(data) {
        decode_hca(data)
    } else if is_adx(data) {
        decode_adx(data)
    } else if is_ahx(data) {
        decode_ahx(data)
    } else if is_yakusoku_voice_dat(data) {
        Ok(decode_yakusoku_voice_dat(data)?.0)
    } else {
        Err(AudioError::Unsupported(format!(
            "unrecognized CRI audio magic {:02X?}",
            &data[..data.len().min(8)]
        )))
    }
}

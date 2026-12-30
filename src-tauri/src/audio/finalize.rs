use crate::audio::codec;
use crate::storage::{Database, available_space};
use anyhow::Result;
use std::path::Path;

/// Records WAV-only metadata for recordings stopped by low disk space.
pub(super) fn mark_interrupted_wavs(
    data_root: &Path,
    meeting_id: &str,
    sources: [(&str, &Path); 2],
) {
    let Ok(db) = Database::open(data_root) else {
        return;
    };
    for (source, path) in sources {
        if let Ok(metadata) = std::fs::metadata(path) {
            let _ = db.finalize_recording_source(
                meeting_id,
                source,
                path,
                "wav",
                metadata.len(),
                Some(metadata.len()),
                None,
            );
        }
    }
}

/// Compresses each `(source, wav, flac)` triple to FLAC and records the result, keeping the WAV on failure.
pub(super) fn compress_recordings(
    data_root: &Path,
    meeting_id: &str,
    recording_directory: &Path,
    stop_bytes: u64,
    sources: [(&str, &Path, &Path); 2],
) -> Result<()> {
    let Ok(db) = Database::open(data_root) else {
        tracing::warn!("failed to open database for post-recording compression update");
        return Ok(());
    };
    for (source, wav_path, flac_path) in sources {
        if !wav_path.is_file() {
            continue;
        }
        let wav_size = std::fs::metadata(wav_path)?.len();
        let compression = if available_space(recording_directory)
            .is_ok_and(|free| free >= stop_bytes.saturating_add(wav_size))
        {
            codec::compress_wav_to_flac(wav_path, flac_path)
        } else {
            Err(anyhow::anyhow!(
                "insufficient free space for a safe derived FLAC copy"
            ))
        };
        match compression {
            Ok(info) => {
                if let Err(error) = db.finalize_recording_source(
                    meeting_id,
                    source,
                    flac_path,
                    info.codec,
                    info.compressed_size_bytes,
                    Some(info.original_size_bytes),
                    Some(&info.checksum),
                ) {
                    tracing::error!(
                        error = %error,
                        source,
                        "failed to update compressed recording source in database; keeping WAV"
                    );
                } else if let Err(error) = std::fs::remove_file(wav_path) {
                    tracing::warn!(
                        error = %error,
                        path = %wav_path.display(),
                        "failed to remove temporary WAV after verified FLAC compression"
                    );
                } else {
                    tracing::info!(
                        source,
                        original_bytes = info.original_size_bytes,
                        compressed_bytes = info.compressed_size_bytes,
                        "recording compressed to FLAC"
                    );
                }
            }
            Err(error) => {
                tracing::warn!(
                    error = %error,
                    source,
                    "FLAC compression failed; keeping original WAV"
                );

                let checksum = codec::sha256_file(wav_path).ok();
                let _ = db.finalize_recording_source(
                    meeting_id,
                    source,
                    wav_path,
                    "wav",
                    wav_size,
                    Some(wav_size),
                    checksum.as_deref(),
                );
            }
        }
    }
    Ok(())
}

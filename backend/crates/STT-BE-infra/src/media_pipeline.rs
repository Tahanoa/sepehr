// Author: ahura
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::AsyncReadExt;
use tokio::process::Command;

use stt_be_domain::media_fsm::{VideoRendition, select_rendition_ladder};

use crate::error::InfraError;

pub const AUDIO_ONLY_LABEL: &str = "audio_only";

#[derive(Debug, Clone, PartialEq)]
pub struct MediaInspectionReport {
    pub size_bytes: u64,
    pub sha256_hex: String,
    pub container_format: String,
    pub video_codec: String,
    pub audio_codec: Option<String>,
    pub width: u32,
    pub height: u32,
    pub duration_secs: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PublishedHlsBundle {
    pub master_playlist_rel: String,
    pub hashes_json_rel: String,
    pub renditions: Vec<String>,
    pub segment_hashes: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct FfprobeOutput {
    format: Option<FfprobeFormat>,
    streams: Option<Vec<FfprobeStream>>,
}

#[derive(Deserialize)]
struct FfprobeFormat {
    format_name: Option<String>,
    duration: Option<String>,
}

#[derive(Deserialize)]
struct FfprobeStream {
    codec_type: Option<String>,
    codec_name: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
}

pub async fn sha256_file(path: &Path) -> Result<(u64, String), InfraError> {
    let mut file = tokio::fs::File::open(path).await?;
    let mut hasher = Sha256::new();
    let mut total_bytes = 0u64;
    let mut buf = vec![0u8; 64 * 1024];

    loop {
        let read = file.read(&mut buf).await?;
        if read == 0 {
            break;
        }
        total_bytes = total_bytes.saturating_add(read as u64);
        hasher.update(&buf[..read]);
    }

    Ok((total_bytes, hex::encode(hasher.finalize())))
}

pub async fn inspect_media(
    file_path: &Path,
    expected_sha256_hex: Option<&str>,
    max_bytes: u64,
    max_duration_secs: f64,
) -> Result<MediaInspectionReport, InfraError> {
    let (size_bytes, actual_sha256) = sha256_file(file_path).await?;
    if size_bytes == 0 || size_bytes > max_bytes {
        return Err(InfraError::MediaQuarantined {
            code: "MEDIA_SIZE_INVALID".into(),
            reason: format!("file size {size_bytes} outside allowed range"),
        });
    }

    if let Some(expected) = expected_sha256_hex
        && !expected.eq_ignore_ascii_case(&actual_sha256)
    {
        return Err(InfraError::MediaQuarantined {
            code: "MEDIA_CHECKSUM_MISMATCH".into(),
            reason: "uploaded object checksum does not match declaration".into(),
        });
    }

    let output = tokio::time::timeout(
        Duration::from_secs(30),
        Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-protocol_whitelist",
                "file,pipe",
                "-show_format",
                "-show_streams",
                "-of",
                "json",
            ])
            .arg(file_path)
            .output(),
    )
    .await
    .map_err(|_| InfraError::MediaProcessingFailed {
        code: "FFPROBE_TIMEOUT".into(),
        reason: "ffprobe timed out".into(),
        retryable: true,
    })??;

    if !output.status.success() {
        return Err(InfraError::MediaQuarantined {
            code: "MEDIA_PROBE_FAILED".into(),
            reason: "ffprobe could not parse container".into(),
        });
    }

    let probe: FfprobeOutput =
        serde_json::from_slice(&output.stdout).map_err(|_| InfraError::MediaQuarantined {
            code: "MEDIA_PROBE_PARSE_ERROR".into(),
            reason: "ffprobe output was not valid JSON".into(),
        })?;

    let format = probe.format.ok_or_else(|| InfraError::MediaQuarantined {
        code: "MEDIA_NO_FORMAT".into(),
        reason: "container format metadata missing".into(),
    })?;
    let format_name = format.format_name.unwrap_or_default();
    let allowed_container = format_name
        .split(',')
        .any(|f| matches!(f.trim(), "mp4" | "mov" | "m4a" | "matroska" | "webm"));
    if !allowed_container {
        return Err(InfraError::MediaQuarantined {
            code: "MEDIA_CONTAINER_DISALLOWED".into(),
            reason: format!("container '{format_name}' not permitted"),
        });
    }

    let duration_secs = format
        .duration
        .as_deref()
        .and_then(|d| d.parse::<f64>().ok())
        .unwrap_or(0.0);
    if !(duration_secs > 0.0 && duration_secs <= max_duration_secs) {
        return Err(InfraError::MediaQuarantined {
            code: "MEDIA_DURATION_INVALID".into(),
            reason: format!("duration {duration_secs:.2}s outside allowed limits"),
        });
    }

    let streams = probe.streams.unwrap_or_default();
    let video = streams
        .iter()
        .find(|s| s.codec_type.as_deref() == Some("video"))
        .ok_or_else(|| InfraError::MediaQuarantined {
            code: "MEDIA_NO_VIDEO_STREAM".into(),
            reason: "no video stream detected".into(),
        })?;

    let video_codec = video.codec_name.clone().unwrap_or_default();
    if !matches!(video_codec.as_str(), "h264" | "hevc" | "vp9" | "av1") {
        return Err(InfraError::MediaQuarantined {
            code: "MEDIA_VIDEO_CODEC_DISALLOWED".into(),
            reason: format!("video codec '{video_codec}' not permitted"),
        });
    }

    let width = video.width.unwrap_or(0);
    let height = video.height.unwrap_or(0);
    if width < 256 || height < 144 {
        return Err(InfraError::MediaQuarantined {
            code: "MEDIA_RESOLUTION_TOO_LOW".into(),
            reason: format!("resolution {width}x{height} below 256x144"),
        });
    }

    let audio_codec = streams
        .iter()
        .find(|s| s.codec_type.as_deref() == Some("audio"))
        .and_then(|s| s.codec_name.clone());
    if let Some(ref ac) = audio_codec
        && !matches!(ac.as_str(), "aac" | "mp3" | "opus")
    {
        return Err(InfraError::MediaQuarantined {
            code: "MEDIA_AUDIO_CODEC_DISALLOWED".into(),
            reason: format!("audio codec '{ac}' not permitted"),
        });
    }

    Ok(MediaInspectionReport {
        size_bytes,
        sha256_hex: actual_sha256,
        container_format: format_name,
        video_codec,
        audio_codec,
        width,
        height,
        duration_secs,
    })
}

pub async fn transcode_cmaf_hls(
    input_path: &Path,
    staging_dir: &Path,
    publish_dir: &Path,
    report: &MediaInspectionReport,
    org_max_height: u32,
) -> Result<PublishedHlsBundle, InfraError> {
    let ladder = select_rendition_ladder(report.width, report.height, org_max_height)?;
    if staging_dir.exists() {
        tokio::fs::remove_dir_all(staging_dir).await?;
    }
    tokio::fs::create_dir_all(staging_dir).await?;

    let abs_input = tokio::fs::canonicalize(input_path).await?;
    let mut segment_hashes = BTreeMap::new();
    let mut master_lines = vec![
        "#EXTM3U".to_owned(),
        "#EXT-X-VERSION:7".to_owned(),
        "#EXT-X-INDEPENDENT-SEGMENTS".to_owned(),
    ];
    let mut labels = Vec::with_capacity(ladder.len() + 1);

    // Generate 48 kbps mono AAC-LC audio-only survival stream for severely degraded links.
    if report.audio_codec.is_some() {
        let audio_dir = staging_dir.join(AUDIO_ONLY_LABEL);
        tokio::fs::create_dir_all(&audio_dir).await?;
        run_ffmpeg_audio_survival(&abs_input, &audio_dir).await?;
        collect_rendition_hashes(&audio_dir, AUDIO_ONLY_LABEL, &mut segment_hashes).await?;
        master_lines.push(
            "#EXT-X-STREAM-INF:BANDWIDTH=48000,AVERAGE-BANDWIDTH=48000,CODECS=\"mp4a.40.2\""
                .to_owned(),
        );
        master_lines.push(format!("{AUDIO_ONLY_LABEL}/playlist.m3u8"));
        labels.push(AUDIO_ONLY_LABEL.to_owned());
    }

    for rendition in &ladder {
        let label = rendition.label();
        let rendition_dir = staging_dir.join(label);
        tokio::fs::create_dir_all(&rendition_dir).await?;

        run_ffmpeg_cmaf(
            &abs_input,
            &rendition_dir,
            *rendition,
            report.audio_codec.is_some(),
        )
        .await?;
        collect_rendition_hashes(&rendition_dir, label, &mut segment_hashes).await?;

        let avg_bw = (rendition.target_video_bitrate_kbps()
            + if report.audio_codec.is_some() {
                rendition.target_audio_bitrate_kbps()
            } else {
                0
            })
            * 1000;
        let peak_bw = avg_bw + (avg_bw / 10);
        let scaled_width = even_scaled_width(report.width, report.height, rendition.height());
        master_lines.push(format!(
            "#EXT-X-STREAM-INF:BANDWIDTH={peak_bw},AVERAGE-BANDWIDTH={avg_bw},RESOLUTION={scaled_width}x{},FRAME-RATE={}.000,CODECS=\"avc1.4d401f,mp4a.40.2\"",
            rendition.height(),
            rendition.target_fps()
        ));
        master_lines.push(format!("{label}/playlist.m3u8"));
        labels.push(label.to_owned());
    }

    let master_path = staging_dir.join("master.m3u8");
    tokio::fs::write(&master_path, master_lines.join("\n") + "\n").await?;

    let hashes_path = staging_dir.join("hashes.json");
    let hashes_bytes = serde_json::to_vec_pretty(&segment_hashes)?;
    tokio::fs::write(&hashes_path, hashes_bytes).await?;

    verify_staged_bundle(staging_dir, &labels, &segment_hashes).await?;

    if let Some(parent) = publish_dir.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    if publish_dir.exists() {
        tokio::fs::remove_dir_all(publish_dir).await?;
    }
    tokio::fs::rename(staging_dir, publish_dir).await?;

    Ok(PublishedHlsBundle {
        master_playlist_rel: "master.m3u8".to_owned(),
        hashes_json_rel: "hashes.json".to_owned(),
        renditions: labels,
        segment_hashes,
    })
}

async fn run_ffmpeg_audio_survival(abs_input: &Path, audio_dir: &Path) -> Result<(), InfraError> {
    let mut cmd = Command::new("ffmpeg");
    cmd.current_dir(audio_dir)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-protocol_whitelist",
            "file,pipe",
            "-i",
        ])
        .arg(abs_input)
        .args([
            "-vn",
            "-c:a",
            "aac",
            "-b:a",
            "48k",
            "-ac",
            "1",
            "-ar",
            "44100",
            "-f",
            "hls",
            "-hls_time",
            "2",
            "-hls_playlist_type",
            "vod",
            "-hls_flags",
            "independent_segments",
            "-hls_segment_type",
            "fmp4",
            "-hls_fmp4_init_filename",
            "init.mp4",
            "-hls_segment_filename",
            "seg_%04d.m4s",
            "playlist.m3u8",
        ]);

    let output = tokio::time::timeout(Duration::from_secs(300), cmd.output())
        .await
        .map_err(|_| InfraError::MediaProcessingFailed {
            code: "FFMPEG_AUDIO_TIMEOUT".into(),
            reason: "ffmpeg audio survival transcode timed out".into(),
            retryable: true,
        })??;

    if !output.status.success() {
        return Err(InfraError::MediaProcessingFailed {
            code: "FFMPEG_AUDIO_TRANSCODE_ERROR".into(),
            reason: "ffmpeg audio survival exited with non-zero status".into(),
            retryable: true,
        });
    }
    Ok(())
}

async fn run_ffmpeg_cmaf(
    abs_input: &Path,
    rendition_dir: &Path,
    rendition: VideoRendition,
    has_audio: bool,
) -> Result<(), InfraError> {
    let height = rendition.height();
    let fps = rendition.target_fps();
    let gop = fps * 2;
    let v_kbps = rendition.target_video_bitrate_kbps();
    // Tight 1.1x maxrate and 1.5x VBV buffer prevents burst stalls on high-packet-loss links.
    let v_max = v_kbps + (v_kbps / 10).max(12);
    let v_buf = v_kbps + (v_kbps / 2).max(32);
    let a_kbps = rendition.target_audio_bitrate_kbps();
    let audio_channels = if matches!(rendition, VideoRendition::P144 | VideoRendition::P240) {
        "1"
    } else {
        "2"
    };

    let mut cmd = Command::new("ffmpeg");
    cmd.current_dir(rendition_dir)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-protocol_whitelist",
            "file,pipe",
            "-i",
        ])
        .arg(abs_input)
        .args([
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
            "-profile:v",
            "main",
            "-pix_fmt",
            "yuv420p",
            "-r",
            &fps.to_string(),
            "-vf",
            &format!("scale=-2:{height}"),
            "-b:v",
            &format!("{v_kbps}k"),
            "-maxrate",
            &format!("{v_max}k"),
            "-bufsize",
            &format!("{v_buf}k"),
            "-g",
            &gop.to_string(),
            "-keyint_min",
            &gop.to_string(),
            "-sc_threshold",
            "0",
            "-force_key_frames",
            "expr:gte(t,n_forced*2)",
        ]);

    if has_audio {
        cmd.args([
            "-c:a",
            "aac",
            "-b:a",
            &format!("{a_kbps}k"),
            "-ac",
            audio_channels,
        ]);
    } else {
        cmd.arg("-an");
    }

    cmd.args([
        "-f",
        "hls",
        "-hls_time",
        "2",
        "-hls_playlist_type",
        "vod",
        "-hls_flags",
        "independent_segments",
        "-hls_segment_type",
        "fmp4",
        "-hls_fmp4_init_filename",
        "init.mp4",
        "-hls_segment_filename",
        "seg_%04d.m4s",
        "playlist.m3u8",
    ]);

    let output = tokio::time::timeout(Duration::from_secs(600), cmd.output())
        .await
        .map_err(|_| InfraError::MediaProcessingFailed {
            code: "FFMPEG_TIMEOUT".into(),
            reason: "ffmpeg transcode timed out".into(),
            retryable: true,
        })??;

    if !output.status.success() {
        return Err(InfraError::MediaProcessingFailed {
            code: "FFMPEG_TRANSCODE_ERROR".into(),
            reason: "ffmpeg exited with non-zero status".into(),
            retryable: true,
        });
    }
    Ok(())
}

async fn collect_rendition_hashes(
    rendition_dir: &Path,
    label: &str,
    hashes: &mut BTreeMap<String, String>,
) -> Result<(), InfraError> {
    let mut entries = tokio::fs::read_dir(rendition_dir).await?;
    let mut files: Vec<PathBuf> = Vec::new();
    while let Some(entry) = entries.next_entry().await? {
        let path = entry.path();
        if let Some(name) = path.file_name().and_then(|n| n.to_str())
            && (name == "init.mp4" || name.ends_with(".m4s"))
        {
            files.push(path);
        }
    }
    files.sort();

    for path in files {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        let (_, digest) = sha256_file(&path).await?;
        hashes.insert(format!("{label}/{name}"), digest);
    }
    Ok(())
}

async fn verify_staged_bundle(
    staging_dir: &Path,
    labels: &[String],
    hashes: &BTreeMap<String, String>,
) -> Result<(), InfraError> {
    let master = tokio::fs::metadata(staging_dir.join("master.m3u8")).await?;
    if master.len() == 0 {
        return Err(InfraError::MediaProcessingFailed {
            code: "EMPTY_MASTER_PLAYLIST".into(),
            reason: "generated master.m3u8 is empty".into(),
            retryable: true,
        });
    }

    for label in labels {
        let playlist_path = staging_dir.join(label).join("playlist.m3u8");
        let meta = tokio::fs::metadata(&playlist_path).await?;
        if meta.len() == 0 {
            return Err(InfraError::MediaProcessingFailed {
                code: "EMPTY_RENDITION_PLAYLIST".into(),
                reason: format!("{label}/playlist.m3u8 is empty"),
                retryable: true,
            });
        }
        let init_key = format!("{label}/init.mp4");
        if !hashes.contains_key(&init_key) {
            return Err(InfraError::MediaProcessingFailed {
                code: "MISSING_CMAF_INIT".into(),
                reason: format!("missing {init_key}"),
                retryable: true,
            });
        }
    }

    if hashes.is_empty() {
        return Err(InfraError::MediaProcessingFailed {
            code: "NO_SEGMENTS_PRODUCED".into(),
            reason: "transcode produced zero segments".into(),
            retryable: true,
        });
    }
    Ok(())
}

#[must_use]
fn even_scaled_width(src_w: u32, src_h: u32, target_h: u32) -> u32 {
    let raw = (u64::from(src_w) * u64::from(target_h)) / u64::from(src_h.max(1));
    let even = (raw as u32) & !1;
    even.max(2)
}

// Author: ahura
use serde::{Deserialize, Serialize};

use crate::error::DomainError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AssetState {
    Created,
    Uploading,
    Inspecting,
    Queued,
    Processing,
    Ready,
    Failed,
    Rejected,
    Deleted,
}

impl AssetState {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Uploading => "uploading",
            Self::Inspecting => "inspecting",
            Self::Queued => "queued",
            Self::Processing => "processing",
            Self::Ready => "ready",
            Self::Failed => "failed",
            Self::Rejected => "rejected",
            Self::Deleted => "deleted",
        }
    }

    #[must_use]
    pub const fn can_transition_to(self, next: Self) -> bool {
        matches!(
            (self, next),
            (Self::Created, Self::Uploading | Self::Deleted)
                | (
                    Self::Uploading,
                    Self::Inspecting | Self::Failed | Self::Rejected | Self::Deleted
                )
                | (
                    Self::Inspecting,
                    Self::Queued | Self::Rejected | Self::Failed
                )
                | (
                    Self::Queued,
                    Self::Processing | Self::Failed | Self::Rejected
                )
                | (
                    Self::Processing,
                    Self::Ready | Self::Failed | Self::Rejected
                )
                | (Self::Failed, Self::Queued | Self::Deleted)
                | (Self::Ready | Self::Rejected, Self::Deleted)
        )
    }

    pub fn transition(self, next: Self) -> Result<Self, DomainError> {
        if self.can_transition_to(next) {
            return Ok(next);
        }
        Err(DomainError::InvalidTransition {
            from: self.as_str(),
            to: next.as_str(),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VideoRendition {
    P144,
    P240,
    P360,
    P480,
    P720,
    P1080,
}

impl VideoRendition {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::P144 => "144p",
            Self::P240 => "240p",
            Self::P360 => "360p",
            Self::P480 => "480p",
            Self::P720 => "720p",
            Self::P1080 => "1080p",
        }
    }

    #[must_use]
    pub const fn height(self) -> u32 {
        match self {
            Self::P144 => 144,
            Self::P240 => 240,
            Self::P360 => 360,
            Self::P480 => 480,
            Self::P720 => 720,
            Self::P1080 => 1080,
        }
    }

    #[must_use]
    pub const fn target_video_bitrate_kbps(self) -> u32 {
        match self {
            Self::P144 => 110,
            Self::P240 => 220,
            Self::P360 => 550,
            Self::P480 => 1_050,
            Self::P720 => 2_400,
            Self::P1080 => 4_600,
        }
    }

    #[must_use]
    pub const fn target_audio_bitrate_kbps(self) -> u32 {
        match self {
            Self::P144 | Self::P240 => 48,
            Self::P360 => 64,
            Self::P480 | Self::P720 => 128,
            Self::P1080 => 192,
        }
    }

    #[must_use]
    pub const fn target_fps(self) -> u32 {
        match self {
            Self::P144 => 15,
            Self::P240 | Self::P360 | Self::P480 | Self::P720 | Self::P1080 => 30,
        }
    }
}

/// Builds a non-upscaling HLS rendition ladder with ultra-low-bandwidth survival tiers.
pub fn select_rendition_ladder(
    input_width: u32,
    input_height: u32,
    org_max_height: u32,
) -> Result<Vec<VideoRendition>, DomainError> {
    if input_width < 256 || input_height < 144 || org_max_height < 144 {
        return Err(DomainError::InvalidInput(
            "video dimensions below minimum supported 256x144".into(),
        ));
    }

    let ceiling = input_height.min(org_max_height);
    let mut ladder = vec![VideoRendition::P144];
    if ceiling >= 240 {
        ladder.push(VideoRendition::P240);
    }
    if ceiling >= 360 && ceiling < 480 {
        ladder.push(VideoRendition::P360);
    }
    if ceiling >= 480 {
        ladder.push(VideoRendition::P480);
    }
    if ceiling >= 720 {
        ladder.push(VideoRendition::P720);
    }
    if ceiling >= 1080 {
        ladder.push(VideoRendition::P1080);
    }
    Ok(ladder)
}

pub fn reserve_quota(
    used_bytes: i64,
    limit_bytes: i64,
    requested_bytes: i64,
) -> Result<i64, DomainError> {
    if requested_bytes < 0 {
        return Err(DomainError::InvalidInput(
            "requested quota bytes cannot be negative".into(),
        ));
    }
    let next = used_bytes
        .checked_add(requested_bytes)
        .ok_or(DomainError::QuotaExceeded)?;
    if next > limit_bytes {
        return Err(DomainError::QuotaExceeded);
    }
    Ok(next)
}

#[must_use]
pub const fn release_quota(used_bytes: i64, reserved_bytes: i64) -> i64 {
    if reserved_bytes <= 0 {
        return used_bytes;
    }
    let released = used_bytes.saturating_sub(reserved_bytes);
    if released < 0 { 0 } else { released }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asset_fsm_allows_valid_and_blocks_illegal_transitions() {
        let state = AssetState::Created
            .transition(AssetState::Uploading)
            .and_then(|s| s.transition(AssetState::Inspecting))
            .and_then(|s| s.transition(AssetState::Queued))
            .and_then(|s| s.transition(AssetState::Processing))
            .and_then(|s| s.transition(AssetState::Ready))
            .and_then(|s| s.transition(AssetState::Deleted));
        assert_eq!(state, Ok(AssetState::Deleted));

        assert!(matches!(
            AssetState::Uploading.transition(AssetState::Ready),
            Err(DomainError::InvalidTransition { .. })
        ));
        assert!(matches!(
            AssetState::Rejected.transition(AssetState::Queued),
            Err(DomainError::InvalidTransition { .. })
        ));
    }

    #[test]
    fn rendition_ladder_never_upscales() {
        assert_eq!(
            select_rendition_ladder(256, 144, 1080),
            Ok(vec![VideoRendition::P144])
        );
        assert_eq!(
            select_rendition_ladder(1280, 720, 1080),
            Ok(vec![
                VideoRendition::P144,
                VideoRendition::P240,
                VideoRendition::P480,
                VideoRendition::P720
            ])
        );
        assert_eq!(
            select_rendition_ladder(1920, 1080, 1080),
            Ok(vec![
                VideoRendition::P144,
                VideoRendition::P240,
                VideoRendition::P480,
                VideoRendition::P720,
                VideoRendition::P1080
            ])
        );
        assert_eq!(
            select_rendition_ladder(1920, 1080, 720),
            Ok(vec![
                VideoRendition::P144,
                VideoRendition::P240,
                VideoRendition::P480,
                VideoRendition::P720
            ])
        );
        assert!(select_rendition_ladder(160, 120, 1080).is_err());
    }

    #[test]
    fn quota_checks_overflow_and_bounds() {
        assert_eq!(reserve_quota(100, 500, 400), Ok(500));
        assert_eq!(
            reserve_quota(100, 500, 401),
            Err(DomainError::QuotaExceeded)
        );
        assert_eq!(
            reserve_quota(i64::MAX, i64::MAX, 1),
            Err(DomainError::QuotaExceeded)
        );
        assert_eq!(release_quota(300, 500), 0);
    }
}

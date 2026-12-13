//! The signed-in user's picture. Only a thumbnail is kept with the local account identity.

use std::io::Cursor;

use anyhow::{Result, ensure};
use image::{ImageFormat, ImageReader, Limits, imageops::FilterType};
use serde::Deserialize;

use super::{QubitVault, UserId, store};
use crate::proto::{API_PREFIX, b64d, b64e};

const MAX_BYTES: usize = 512 * 1024;
const EDGE: u32 = 96;

#[derive(Deserialize)]
struct Profile {
    user_id: UserId,
    avatar_url: Option<String>,
}

impl QubitVault {
    /// A cached PNG for the top bar and unlock screen, available offline.
    pub fn avatar_png(&self) -> Option<Vec<u8>> {
        let g = self.inner.lock().unwrap();
        b64d(&g.header.as_ref()?.avatar.as_ref()?.png).ok()
    }

    /// Refresh independently of vault sync so an unavailable or invalid photo never blocks it.
    pub async fn refresh_avatar(&self) -> Result<()> {
        let (user, server, cached) =
            self.read(|h, _| (h.user_id, h.server_url.clone(), h.avatar.as_ref().map(|a| a.version)))?;
        let Some(server) = server else { return Ok(()) };
        let client = self.client()?;
        let profile: Profile = client.get("/account").await?;
        ensure!(profile.user_id == user, "account changed while refreshing picture");

        // Use the server-provided URL only for its version. Always send the authenticated
        // request to this account's own endpoint on the configured server.
        let path = format!("/users/{user}/avatar?v=");
        let version = profile
            .avatar_url
            .as_deref()
            .map(|url| {
                let v = url
                    .strip_prefix(&format!("{API_PREFIX}{path}"))
                    .ok_or_else(|| anyhow::anyhow!("invalid picture URL"))?;
                v.parse::<u64>().map_err(anyhow::Error::from)
            })
            .transpose()?;
        if version == cached {
            return Ok(());
        }
        let next = if let Some(version) = version {
            let bytes = client.get_picture(&format!("{path}{version}"), MAX_BYTES).await?;
            Some(store::Avatar {
                version,
                png: b64e(thumbnail(&bytes)?),
            })
        } else {
            None
        };
        self.mutate(|h, _| {
            ensure!(
                h.user_id == user && h.server_url.as_ref() == Some(&server),
                "account changed while refreshing picture"
            );
            ensure!(
                h.avatar.as_ref().map(|a| a.version) == cached,
                "picture already refreshed"
            );
            h.avatar = next;
            Ok(())
        })?;
        self.bump();
        Ok(())
    }
}

fn thumbnail(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    ensure!(
        matches!(
            reader.format(),
            Some(ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP)
        ),
        "unsupported picture format"
    );
    let mut limits = Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let picture = reader.decode()?;
    let side = picture.width().min(picture.height());
    let square = picture.crop_imm((picture.width() - side) / 2, (picture.height() - side) / 2, side, side);
    let mut png = Cursor::new(Vec::new());
    square
        .resize_exact(EDGE, EDGE, FilterType::Triangle)
        .to_rgba8()
        .write_to(&mut png, ImageFormat::Png)?;
    Ok(png.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage};

    #[test]
    fn every_supported_format_is_center_cropped_to_a_small_png() {
        let picture = RgbImage::from_fn(300, 100, |x, _| {
            if (100..200).contains(&x) {
                Rgb([12, 80, 210])
            } else {
                Rgb([255, 0, 0])
            }
        });
        for format in [ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::WebP] {
            let mut encoded = Cursor::new(Vec::new());
            picture.write_to(&mut encoded, format).unwrap();
            let png = thumbnail(encoded.get_ref()).unwrap();
            let thumb = image::load_from_memory_with_format(&png, ImageFormat::Png)
                .unwrap()
                .to_rgb8();
            assert_eq!(thumb.dimensions(), (EDGE, EDGE));
            assert!(thumb.pixels().all(|p| p[2] > p[0]));
        }
    }

    #[test]
    fn reject_invalid_or_oversized_images() {
        assert!(thumbnail(b"not an image").is_err());
        let mut encoded = Cursor::new(Vec::new());
        RgbImage::new(4097, 1).write_to(&mut encoded, ImageFormat::Png).unwrap();
        assert!(thumbnail(encoded.get_ref()).is_err());
    }
}

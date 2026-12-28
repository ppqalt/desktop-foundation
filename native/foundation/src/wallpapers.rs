//! One-shot discovery and cached previews; no polling or resident image process.
use crate::{Result, backdrop, state, theme_render, theme_runtime};
use image::{DynamicImage, ImageFormat, ImageReader, imageops::FilterType};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs,
    io::Cursor,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WallpaperSettings {
    directory: String,
}

fn user_path(value: &str, home: &Path) -> Result<PathBuf> {
    let path = if value == "~" || value == "$HOME" {
        home.to_owned()
    } else if let Some(relative) = value
        .strip_prefix("~/")
        .or_else(|| value.strip_prefix("$HOME/"))
    {
        home.join(relative)
    } else {
        PathBuf::from(value)
    };
    if !path.is_absolute() || value.contains('\0') {
        return Err(crate::invalid(
            "Wallpaper directory must be absolute or start with ~/",
        ));
    }
    Ok(path)
}

fn wallpaper_directory(home: &Path, config: &Path) -> Result<PathBuf> {
    let path = config.join("desktop-foundation/wallpapers.toml");
    match fs::read_to_string(&path) {
        Ok(text) => {
            let settings: WallpaperSettings = toml::from_str(&text)
                .map_err(|e| crate::invalid(format!("Invalid wallpaper settings: {e}")))?;
            return user_path(&settings.directory, home);
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    // user-dirs.dirs is shell-shaped data. Never execute or expand it as shell.
    let pictures = fs::read_to_string(config.join("user-dirs.dirs"))
        .ok()
        .and_then(|text| {
            text.lines().find_map(|line| {
                let value = line.trim().strip_prefix("XDG_PICTURES_DIR=")?.trim();
                let value = value.strip_prefix('"')?.strip_suffix('"')?;
                if value.contains(['\\', '"', '`']) {
                    return None;
                }
                user_path(value, home).ok()
            })
        })
        .unwrap_or_else(|| home.join("Pictures"));
    let preferred = pictures.join("wallpapers");
    let legacy = pictures.join("Wallpapers");
    if !preferred.exists() && legacy.is_dir() {
        return Ok(legacy);
    }
    Ok(preferred)
}

/// Seed the picker on first install without replacing a user's same-named file.
pub(crate) fn install_default(source: &Path) -> Result<PathBuf> {
    let directory =
        wallpaper_directory(&state::home()?, &state::xdg("XDG_CONFIG_HOME", ".config")?)?;
    fs::create_dir_all(&directory)?;
    let target = directory.join(
        source
            .file_name()
            .ok_or_else(|| crate::invalid("Missing wallpaper name"))?,
    );
    let mut input = fs::File::open(source)?;
    match fs::File::create_new(&target) {
        Ok(mut output) => {
            if let Err(error) =
                std::io::copy(&mut input, &mut output).and_then(|_| output.sync_all())
            {
                let _ = fs::remove_file(&target);
                return Err(error.into());
            }
            Ok(target)
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(source.to_owned()),
        Err(error) => Err(error.into()),
    }
}

fn preview_path(path: &Path, cache: &Path) -> Result<PathBuf> {
    let meta = fs::metadata(path)?;
    let mut digest = Sha256::new();
    digest.update(path.as_os_str().as_bytes());
    digest.update(format!(
        "{}:{}:{}:{}:{}:480x288-rounded-v1",
        meta.dev(),
        meta.ino(),
        meta.len(),
        meta.mtime(),
        meta.mtime_nsec()
    ));
    Ok(cache.join(format!("{:x}.png", digest.finalize())))
}

fn blood_preview(path: &Path) -> Option<DynamicImage> {
    let helper = crate::media::blood_wallpaper_helper()?;
    let supported_still = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ["png", "jpg", "jpeg"]
                .iter()
                .any(|supported| ext.eq_ignore_ascii_case(supported))
        });
    if !path.is_absolute() || !(supported_still || crate::media::is_video(path)) {
        return None;
    }
    let frame = crate::process::checked_capture(
        &[
            helper.to_str()?.into(),
            "preview-frame".into(),
            path.to_str()?.into(),
        ],
        std::time::Duration::from_secs(14),
        1024 * 1024,
    )
    .ok()?;
    let reader = || ImageReader::with_format(Cursor::new(&frame.stdout), ImageFormat::Png);
    if reader().into_dimensions().ok()? != (480, 288) {
        return None;
    }
    reader().decode().ok()
}

fn preview(path: &Path, cache: &Path) -> Result<PathBuf> {
    let output = preview_path(path, cache)?;
    if output.is_symlink() {
        return Err(crate::invalid("Preview cache must not be a symlink"));
    }
    if output.is_file() && ImageReader::open(&output)?.into_dimensions().is_ok() {
        return Ok(output);
    }
    let mut image = match blood_preview(path) {
        Some(frame) => frame,
        None => backdrop::decode(path)?.resize_to_fill(480, 288, FilterType::Triangle),
    }
    .to_rgba8();
    // Bake the rounded alpha edge once. QML can render an ordinary Image, which
    // also works on software renderers and needs no per-tile effect/layer.
    let radius = 26.0_f32;
    for y in 0..image.height() {
        for x in 0..image.width() {
            let dx =
                (radius - (x as f32 + 0.5).min(image.width() as f32 - x as f32 - 0.5)).max(0.0);
            let dy =
                (radius - (y as f32 + 0.5).min(image.height() as f32 - y as f32 - 0.5)).max(0.0);
            if dx > 0.0 && dy > 0.0 {
                let alpha = (radius - (dx * dx + dy * dy).sqrt() + 0.5).clamp(0.0, 1.0);
                image.get_pixel_mut(x, y).0[3] =
                    (image.get_pixel(x, y).0[3] as f32 * alpha).round() as u8;
            }
        }
    }
    let mut bytes = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(image)
        .write_to(&mut bytes, ImageFormat::Png)
        .map_err(|e| crate::invalid(e.to_string()))?;
    state::atomic(&output, &bytes.into_inner(), 0o644)?;
    Ok(output)
}
fn blood_catalog(directory: &Path) -> Option<Vec<PathBuf>> {
    let helper = crate::media::blood_wallpaper_helper()?;
    let output = crate::process::checked_capture(
        &[
            helper.to_str()?.into(),
            "catalog".into(),
            directory.to_str()?.into(),
        ],
        std::time::Duration::from_secs(2),
        1024 * 1024,
    )
    .ok()?;
    let names: Vec<String> = serde_json::from_slice(&output.stdout).ok()?;
    let mut paths = Vec::with_capacity(names.len());
    let mut seen = HashSet::new();
    for name in names {
        if name.is_empty()
            || name == "."
            || name == ".."
            || name.contains(['/', '\0'])
            || !seen.insert(name.clone())
        {
            return None;
        }
        paths.push(directory.join(name));
    }
    Some(paths)
}

pub fn catalog(directory: &Path, active: Option<&Path>) -> Result<Value> {
    catalog_with_previews(directory, active, None)
}
pub fn catalog_with_previews(
    directory: &Path,
    active: Option<&Path>,
    cache: Option<&Path>,
) -> Result<Value> {
    let entries = if let Some(entries) = blood_catalog(directory) {
        entries
    } else {
        match fs::read_dir(directory) {
            Ok(entries) => entries
                .map(|entry| entry.map(|entry| entry.path()))
                .collect::<std::io::Result<Vec<_>>>()?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(
                    json!({"directory":directory,"available":false,"current":active,"images":[]}),
                );
            }
            Err(e) => return Err(e.into()),
        }
    };
    if let Some(cache) = cache {
        state::private_directory(cache)?;
    }
    let mut images = Vec::new();
    let mut retained = HashSet::new();
    for path in entries {
        if !path.is_file() {
            continue;
        }
        let extension = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if ![
            "png", "jpg", "jpeg", "webp", "gif", "bmp", "tif", "tiff", "avif", "tga", "qoi", "pnm",
            "pbm", "pgm", "ppm", "pam", "ico", "hdr", "exr", "ff", "jxl", "heic", "heif",
        ]
        .contains(&extension.as_str())
            && !crate::media::is_video(&path)
        {
            continue;
        }
        let Some(name) = path
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_owned)
        else {
            continue;
        };
        let video = crate::media::is_video(&path);
        let dimensions = if video {
            // Inventory stays cheap; the existing visible-tile job decodes previews.
            Some((0, 0))
        } else {
            ImageReader::open(&path)
                .and_then(|r| r.with_guessed_format())
                .ok()
                .and_then(|r| r.into_dimensions().ok())
                .or_else(|| {
                    ["jxl", "heic", "heif"]
                        .contains(&extension.as_str())
                        .then(|| {
                            backdrop::decode(&path)
                                .ok()
                                .map(|image| (image.width(), image.height()))
                        })
                        .flatten()
                })
        };
        let Some((width, height)) = dimensions else {
            continue;
        };
        let resolved = match path.canonicalize() {
            Ok(path) => path,
            Err(_) => continue,
        };
        let image = if let Some(cache) = cache {
            match preview(&resolved, cache) {
                Ok(path) => {
                    retained.insert(path.clone());
                    path
                }
                Err(_) => continue,
            }
        } else {
            resolved.clone()
        };
        images.push(json!({"name":name,"path":resolved,"url":if video && cache.is_none() { String::new() } else { state::file_uri(&image)? },"width":width,"height":height,"video":crate::media::is_video(&resolved),"selected":active.is_some_and(|active|active==resolved)}));
    }
    // Reproducible previews for replaced/deleted images need not accumulate.
    // Unknown files and symlinks are never cleanup candidates.
    if let Some(cache) = cache {
        for entry in fs::read_dir(cache)? {
            let entry = entry?;
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.len() == 68
                && name.ends_with(".png")
                && name.as_bytes()[..64].iter().all(|c| c.is_ascii_hexdigit())
                && entry.file_type()?.is_file()
                && entry.metadata()?.uid() == unsafe { libc::getuid() }
                && !retained.contains(&path)
            {
                fs::remove_file(path)?;
            }
        }
    }
    images.sort_by(|a, b| {
        a["name"]
            .as_str()
            .unwrap_or("")
            .to_lowercase()
            .cmp(&b["name"].as_str().unwrap_or("").to_lowercase())
            .then_with(|| a["name"].as_str().cmp(&b["name"].as_str()))
    });
    Ok(json!({"directory":directory,"available":true,"current":active,"images":images}))
}
pub fn list(root: &Path) -> Result<Value> {
    let home = theme_runtime::directory()?;
    let mut selected = None;
    if let Some(revision) = theme_runtime::current(&home)?
        && theme_runtime::config(root, &home)?.mode != "none"
    {
        selected = theme_render::read(&revision.join("metadata.json"))?["input"]
            .as_str()
            .and_then(|input| Path::new(input).canonicalize().ok())
            .filter(|path| !path.starts_with(home.join("revisions")));
        let p = theme_render::read(&revision.join("semantic.json"))?;
        if selected.is_none()
            && let Some(source) = p["source"].as_str()
        {
            let source = PathBuf::from(source);
            selected = if source.is_absolute() {
                source
            } else {
                root.join(source)
            }
            .canonicalize()
            .ok();
        }
    }
    let directory =
        wallpaper_directory(&state::home()?, &state::xdg("XDG_CONFIG_HOME", ".config")?)?;
    let mut list = catalog(&directory, selected.as_deref())?;
    let cache =
        state::xdg("XDG_CACHE_HOME", ".cache")?.join("desktop-foundation/wallpaper-previews");
    if let Some(images) = list["images"].as_array_mut() {
        for image in images {
            if let Some(path) = image["path"].as_str()
                && let Ok(preview) = preview_path(Path::new(path), &cache)
                && preview.is_file()
                && !preview.is_symlink()
            {
                image["previewUrl"] = json!(state::file_uri(&preview)?);
            }
        }
    }
    Ok(list)
}

/// Generate a single preview only for an image in the configured catalogue.
pub fn preview_for(path: &Path, directory: &Path, cache: &Path) -> Result<Value> {
    let resolved = path.canonicalize()?;
    let belongs = fs::read_dir(directory)?
        .filter_map(|entry| entry.ok())
        .any(|entry| {
            entry
                .path()
                .canonicalize()
                .is_ok_and(|candidate| candidate == resolved)
        });
    if !belongs || !resolved.is_file() {
        return Err(crate::invalid(
            "Wallpaper is outside the configured directory",
        ));
    }
    state::private_directory(cache)?;
    let image = preview(&resolved, cache)?;
    Ok(json!({"path": resolved, "url": state::file_uri(&image)?}))
}

fn prune_blood_previews(cache: &Path, allowed: &HashSet<PathBuf>) -> Option<()> {
    let helper = crate::media::blood_wallpaper_helper()?;
    // Keep the command line bounded for large collections.
    if allowed.len() > 1024 {
        return None;
    }
    let retained: HashSet<_> = allowed
        .iter()
        .filter_map(|path| {
            let path = preview_path(path, cache).ok()?;
            Some(path.file_name()?.to_str()?.to_owned())
        })
        .collect();
    let mut args = vec![
        helper.to_str()?.into(),
        "stale-previews".into(),
        cache.to_str()?.into(),
    ];
    args.extend(retained.iter().cloned());
    let output =
        crate::process::checked_capture(&args, std::time::Duration::from_secs(2), 128 * 1024)
            .ok()?;
    let stale: Vec<String> = serde_json::from_slice(&output.stdout).ok()?;
    for name in stale {
        if retained.contains(&name)
            || name.len() != 68
            || !name.ends_with(".png")
            || !name.as_bytes()[..64].iter().all(u8::is_ascii_hexdigit)
        {
            continue;
        }
        let path = cache.join(name);
        if let Ok(metadata) = fs::symlink_metadata(&path)
            && metadata.is_file()
            && metadata.uid() == unsafe { libc::getuid() }
            && metadata
                .modified()
                .ok()
                .and_then(|time| time.elapsed().ok())
                .is_some_and(|age| age >= std::time::Duration::from_secs(86400))
        {
            let _ = fs::remove_file(path);
        }
    }
    Some(())
}

pub fn preview_batch(paths: &[String]) -> Result<Value> {
    if !(1..=4).contains(&paths.len()) {
        return Err(crate::invalid("Expected one to four wallpaper paths"));
    }
    let directory =
        wallpaper_directory(&state::home()?, &state::xdg("XDG_CONFIG_HOME", ".config")?)?;
    let cache =
        state::xdg("XDG_CACHE_HOME", ".cache")?.join("desktop-foundation/wallpaper-previews");
    state::private_directory(&cache)?;
    let allowed: HashSet<_> = fs::read_dir(directory)?
        .filter_map(|entry| entry.ok()?.path().canonicalize().ok())
        .collect();
    let previews: Vec<_> = paths
        .iter()
        .map(|path| {
            let result = (|| -> Result<String> {
                let resolved = Path::new(path).canonicalize()?;
                if !allowed.contains(&resolved) || !resolved.is_file() {
                    return Err(crate::invalid(
                        "Wallpaper is outside the configured directory",
                    ));
                }
                state::file_uri(&preview(&resolved, &cache)?)
            })();
            match result {
                Ok(url) => json!({"path": path, "url": url}),
                Err(_) => json!({"path": path}),
            }
        })
        .collect();
    prune_blood_previews(&cache, &allowed);
    Ok(json!({"previews": previews}))
}

pub fn preview_selected(path: &Path) -> Result<Value> {
    let directory =
        wallpaper_directory(&state::home()?, &state::xdg("XDG_CONFIG_HOME", ".config")?)?;
    let cache =
        state::xdg("XDG_CACHE_HOME", ".cache")?.join("desktop-foundation/wallpaper-previews");
    preview_for(path, &directory, &cache)
}

#[cfg(test)]
mod directory_tests {
    use super::*;

    #[test]
    fn honors_override_then_xdg_pictures_then_default() {
        let base =
            std::env::temp_dir().join(format!("foundation-wallpaper-path-{}", std::process::id()));
        fs::create_dir_all(base.join("desktop-foundation")).unwrap();
        let home = Path::new("/home/example");
        assert_eq!(
            wallpaper_directory(home, &base).unwrap(),
            home.join("Pictures/wallpapers")
        );
        fs::write(
            base.join("user-dirs.dirs"),
            "XDG_PICTURES_DIR=\"$HOME/My Pictures\"\n",
        )
        .unwrap();
        assert_eq!(
            wallpaper_directory(home, &base).unwrap(),
            home.join("My Pictures/wallpapers")
        );
        let settings = base.join("desktop-foundation/wallpapers.toml");
        fs::write(&settings, "directory = '~/Art'\n").unwrap();
        assert_eq!(wallpaper_directory(home, &base).unwrap(), home.join("Art"));
        fs::write(&settings, "directory = 'relative'\n").unwrap();
        assert!(wallpaper_directory(home, &base).is_err());
        fs::remove_dir_all(base).unwrap();
    }
}

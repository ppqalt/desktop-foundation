//! Bounded, on-demand media inspection and first-frame decoding.
use crate::{Result, invalid, process};
use serde_json::Value;
use std::{path::Path, time::Duration};

/// Shared per-user opt-in for the picker and either wallpaper service.
pub(crate) fn blood_wallpaper_helper() -> Option<std::path::PathBuf> {
    use std::io::Read;
    let helper = if let Some(value) = std::env::var_os("DF_BLOOD_WALLPAPER_CLASSIFIER") {
        value.into()
    } else {
        let config = crate::state::xdg("XDG_CONFIG_HOME", ".config")
            .ok()?
            .join("desktop-foundation/blood-wallpaper-helper");
        use std::os::unix::fs::OpenOptionsExt;
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
            .open(config)
            .ok()?;
        if !file.metadata().ok()?.is_file() {
            return None;
        }
        let mut path = String::new();
        file.take(4097).read_to_string(&mut path).ok()?;
        if path.len() > 4096 {
            return None;
        }
        std::path::PathBuf::from(path.trim_end_matches('\n'))
    };
    (helper.is_absolute() && helper.is_file()).then_some(helper)
}

fn local_file(path: &Path) -> Result<String> {
    let path = path.canonicalize()?;
    if !path.is_file() {
        return Err(invalid("Wallpaper media must be a regular file"));
    }
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| invalid("Wallpaper media path is not valid UTF-8"))
}

/// Inspect actual streams, independently of the file extension.
pub fn probe(path: &Path) -> Result<Value> {
    let file = local_file(path)?;
    if let Some(helper) = blood_wallpaper_helper()
        && let Some(helper) = helper.to_str()
        && let Ok(output) = process::checked_capture(
            &[helper.into(), "probe".into(), file.clone()],
            Duration::from_secs(10),
            1024 * 1024,
        )
        && let Ok(result) = probe_result(&output.stdout)
    {
        return Ok(result);
    }
    let args = [
        "ffprobe",
        "-v",
        "error",
        "-protocol_whitelist",
        "file,pipe",
        "-show_entries",
        "stream=codec_type,codec_name,width,height:format=format_name,duration",
        "-of",
        "json",
        "-i",
        &file,
    ]
    .map(str::to_owned);
    let output = process::checked_capture(&args, Duration::from_secs(10), 1024 * 1024)?;
    probe_result(&output.stdout)
}

fn probe_result(stdout: &[u8]) -> Result<Value> {
    let value: Value = serde_json::from_slice(stdout)?;
    let streams = value["streams"]
        .as_array()
        .ok_or_else(|| invalid("Media probe did not return streams"))?;
    Ok(
        serde_json::json!({"streams":streams,"format":value["format"],"hasAudio":streams.iter().any(|s|s["codec_type"] == "audio"),"hasVideo":streams.iter().any(|s|s["codec_type"] == "video")}),
    )
}

/// Decode a single frame without creating a persistent player or audio stream.
pub(crate) fn first_frame_png(path: &Path) -> Result<Vec<u8>> {
    let file = local_file(path)?;
    if is_video(Path::new(&file))
        && let Some(helper) = blood_wallpaper_helper()
        && let Some(helper) = helper.to_str()
        && let Ok(output) = process::checked_capture(
            &[helper.into(), "video-poster".into(), file.clone()],
            Duration::from_secs(14),
            16 * 1024 * 1024,
        )
        && image::ImageReader::with_format(
            std::io::Cursor::new(&output.stdout),
            image::ImageFormat::Png,
        )
        .into_dimensions()
        .is_ok()
    {
        return Ok(output.stdout);
    }
    let args = [
        "ffmpeg",
        "-v",
        "error",
        "-nostdin",
        "-protocol_whitelist",
        "file,pipe",
        "-i",
        &file,
        "-map",
        "0:v:0",
        "-frames:v",
        "1",
        "-an",
        "-f",
        "image2pipe",
        "-vcodec",
        "png",
        "pipe:1",
    ]
    .map(str::to_owned);
    let output = process::checked_image(&args, Duration::from_secs(20))?;
    Ok(output.stdout)
}

pub fn first_frame(path: &Path) -> Result<image::DynamicImage> {
    image::load_from_memory_with_format(&first_frame_png(path)?, image::ImageFormat::Png)
        .map_err(|e| invalid(format!("Media frame decode failed: {e}")))
}

pub fn is_video(path: &Path) -> bool {
    path.extension().and_then(|v| v.to_str()).is_some_and(|v| {
        [
            "mp4", "m4v", "mkv", "webm", "mov", "avi", "mpeg", "mpg", "ogv", "ts", "mts", "m2ts",
            "vob", "wmv", "flv", "3gp", "3g2", "mxf",
        ]
        .contains(&v.to_ascii_lowercase().as_str())
    })
}

/// One content-addressed image feeds Matugen, picker previews and the overview.
pub fn video_frame(path: &Path) -> Result<std::path::PathBuf> {
    use std::io::Cursor;
    let digest = crate::theme::wallpaper_hash(&path.canonicalize()?)?;
    let cache =
        crate::state::xdg("XDG_CACHE_HOME", ".cache")?.join("desktop-foundation/video-frames");
    crate::state::private_directory(&cache)?;
    let output = cache.join(format!("{digest}-representative-v1.png"));
    if output.is_symlink() {
        return Err(invalid("Video frame cache must not be a symlink"));
    }
    if output.is_file() && image::ImageReader::open(&output)?.into_dimensions().is_ok() {
        return Ok(output);
    }
    let info = probe(path)?;
    if info["hasVideo"] != true {
        return Err(invalid("Wallpaper media contains no video stream"));
    }
    let seconds = info["format"]["duration"]
        .as_str()
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v > 0.0)
        .map(|v| (v * 0.1).min(5.0))
        .unwrap_or(0.0);
    let file = local_file(path)?;
    let args = vec![
        "ffmpeg".into(),
        "-v".into(),
        "error".into(),
        "-nostdin".into(),
        "-protocol_whitelist".into(),
        "file,pipe".into(),
        "-ss".into(),
        seconds.to_string(),
        "-i".into(),
        file,
        "-map".into(),
        "0:v:0".into(),
        "-frames:v".into(),
        "1".into(),
        "-an".into(),
        "-vf".into(),
        "scale=1280:-2".into(),
        "-f".into(),
        "image2pipe".into(),
        "-vcodec".into(),
        "png".into(),
        "pipe:1".into(),
    ];
    let result = process::checked_image(&args, Duration::from_secs(20))?;
    let frame = image::load_from_memory_with_format(&result.stdout, image::ImageFormat::Png)
        .map_err(|e| invalid(format!("Video wallpaper frame decode failed: {e}")))?;
    if crate::theme::wallpaper_hash(&path.canonicalize()?)? != digest {
        return Err(invalid("Video wallpaper changed during frame extraction"));
    }
    let mut bytes = Cursor::new(Vec::new());
    frame
        .write_to(&mut bytes, image::ImageFormat::Png)
        .map_err(|e| invalid(e.to_string()))?;
    crate::state::atomic(&output, &bytes.into_inner(), 0o600)?;
    Ok(output)
}

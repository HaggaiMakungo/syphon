//! The folders ordinary downloads are sorted into (`DownloadCategories`).

use std::path::Path;

pub const CATEGORIES: [&str; 7] = ["Videos", "Music", "Images", "Documents", "Programs", "Compressed", "Misc"];

/// Whether a download is sorted as it is added. Video and audio stay where they are; a GIF is a picture.
pub fn sorts_by_type(media_format: Option<&str>) -> bool {
    matches!(media_format, None | Some("gif"))
}

/// The folder for a file, by the media format it will become or else its extension.
pub fn category(filename: &str, media_format: Option<&str>) -> &'static str {
    let extension = media_format.or_else(|| filename.rsplit_once('.').map(|(_, e)| e)).unwrap_or_default().to_ascii_lowercase();
    match extension.as_str() {
        "mp4" | "mkv" | "webm" | "avi" | "mov" | "wmv" | "flv" | "m4v" | "mpg" | "mpeg" | "ts" | "m2ts" | "3gp" | "m3u8" | "mpd" => "Videos",
        "mp3" | "m4a" | "aac" | "flac" | "wav" | "ogg" | "opus" | "wma" | "aiff" | "alac" => "Music",
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "avif" | "heic" | "heif" | "bmp" | "tif" | "tiff" | "svg" | "ico" | "jxl" | "raw" | "dng" => "Images",
        "zip" | "7z" | "rar" | "tar" | "gz" | "gzip" | "bz2" | "bzip2" | "xz" | "zst" | "tgz" | "tbz" | "tbz2" | "txz" | "cab" => "Compressed",
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "rtf" | "csv" | "odt" | "ods" | "odp" | "epub" | "md" | "srt" | "vtt" => "Documents",
        "exe" | "msi" | "msix" | "msixbundle" | "appx" | "appxbundle" | "msp" | "com" => "Programs",
        _ => "Misc",
    }
}

pub fn ensure_category_folders(root: &Path) -> std::io::Result<()> {
    CATEGORIES.iter().try_for_each(|name| std::fs::create_dir_all(root.join(name)))
}

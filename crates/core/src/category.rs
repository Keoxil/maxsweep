/// Storage categories shown in the legend, the block map and the treemap.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Category {
    Video,
    Images,
    AppData,
    Development,
    AiModels,
    Apps,
    Downloads,
    Documents,
    System,
    Other,
}

impl Category {
    pub const ALL: [Category; 10] = [
        Category::Video,
        Category::Images,
        Category::AppData,
        Category::Development,
        Category::AiModels,
        Category::Apps,
        Category::Downloads,
        Category::Documents,
        Category::System,
        Category::Other,
    ];

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn label(self) -> &'static str {
        match self {
            Category::Video => "Video & Audio",
            Category::Images => "Images",
            Category::AppData => "App Data",
            Category::Development => "Development",
            Category::AiModels => "AI Models",
            Category::Apps => "Apps",
            Category::Downloads => "Downloads",
            Category::Documents => "Documents",
            Category::System => "System",
            Category::Other => "Other",
        }
    }

    /// RGB colour, matching the mockup palette.
    pub fn rgb(self) -> (u8, u8, u8) {
        match self {
            Category::Video => (0x8B, 0x3D, 0xFF),
            Category::Images => (0xFF, 0x2E, 0x88),
            Category::AppData => (0x2F, 0x6B, 0xFF),
            Category::Development => (0x3D, 0xD6, 0x5A),
            Category::AiModels => (0xFF, 0x9A, 0x1F),
            Category::Apps => (0x22, 0xC7, 0xE0),
            Category::Downloads => (0xFF, 0xD6, 0x2E),
            Category::Documents => (0xFF, 0xE8, 0x7A),
            Category::System => (0x6E, 0x86, 0xA8), // slate blue, not grey: grey means "not scanned"
            Category::Other => (0xC8, 0xA2, 0x7A),  // sand
        }
    }
}

/// Lower-cased extension of a file name, without the dot.
pub fn extension(name: &str) -> Option<String> {
    let dot = name.rfind('.')?;
    if dot == 0 || dot == name.len() - 1 {
        return None;
    }
    Some(name[dot + 1..].to_ascii_lowercase())
}

/// Category implied by a file's extension alone, if any.
pub fn category_for_extension(ext: &str) -> Option<Category> {
    Some(match ext {
        "mp4" | "mov" | "m4v" | "mkv" | "avi" | "webm" | "wmv" | "flv" | "mts" | "m2ts" | "braw"
        | "r3d" | "prores" | "mxf" | "scc" | "mp3" | "wav" | "aiff" | "aif" | "flac" | "m4a"
        | "aac" | "ogg" | "opus" | "caf" => Category::Video,
        "jpg" | "jpeg" | "png" | "heic" | "heif" | "gif" | "tif" | "tiff" | "raw" | "cr2"
        | "cr3" | "nef" | "arw" | "dng" | "raf" | "orf" | "psd" | "webp" | "bmp" | "svg"
        | "exr" => Category::Images,
        "gguf" | "ggml" | "safetensors" | "ckpt" | "pt" | "pth" | "onnx" | "mlmodel"
        | "mlpackage" | "tflite" | "h5" | "npz" => Category::AiModels,
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "pages" | "numbers" | "key"
        | "txt" | "md" | "rtf" | "csv" | "epub" | "odt" => Category::Documents,
        _ => return None,
    })
}

/// Human label for the type tag shown next to a file name.
pub fn kind_label(name: &str, is_dir: bool) -> &'static str {
    let ext = extension(name).unwrap_or_default();
    match ext.as_str() {
        "photoslibrary" | "photolibrary" | "musiclibrary" | "tvlibrary" | "imovielibrary"
        | "lrlibrary" | "fcpbundle" => "Library",
        "screenflow" | "logicx" | "band" | "prproj" | "aep" | "drp" => "Project",
        "app" => "App",
        "dmg" | "iso" | "sparseimage" | "sparsebundle" | "img" => "Disk Image",
        "zip" | "tar" | "gz" | "tgz" | "xz" | "7z" | "rar" | "bz2" | "zst" | "xip" | "pkg" => {
            "Archive"
        }
        "pvm" | "vmwarevm" | "utm" | "vdi" | "vmdk" | "qcow2" | "vhdx" => "Virtual Machine",
        "xcarchive" => "Xcode Archive",
        _ => match category_for_extension(&ext) {
            Some(Category::Video) => {
                if matches!(
                    ext.as_str(),
                    "mp3" | "wav" | "aiff" | "aif" | "flac" | "m4a" | "aac" | "ogg" | "opus" | "caf"
                ) {
                    "Audio"
                } else {
                    "Video"
                }
            }
            Some(Category::Images) => "Image",
            Some(Category::AiModels) => "AI Model",
            Some(Category::Documents) => "Document",
            _ => {
                if is_dir {
                    "Folder"
                } else {
                    "File"
                }
            }
        },
    }
}

/// Directories with these extensions are macOS "packages": shown as a single item.
pub fn is_package_dir(name: &str) -> bool {
    matches!(
        extension(name).as_deref(),
        Some(
            "app"
                | "photoslibrary"
                | "photolibrary"
                | "musiclibrary"
                | "tvlibrary"
                | "imovielibrary"
                | "lrlibrary"
                | "fcpbundle"
                | "screenflow"
                | "logicx"
                | "band"
                | "sparsebundle"
                | "pvm"
                | "vmwarevm"
                | "utm"
                | "xcarchive"
                | "mlpackage"
                | "pages"
                | "numbers"
                | "key"
                | "rtfd"
        )
    )
}

/// Category a package forces on everything inside it (e.g. a ScreenFlow project is video).
pub fn package_category(name: &str) -> Option<Category> {
    match extension(name).as_deref()? {
        "app" => Some(Category::Apps),
        "screenflow" | "fcpbundle" | "imovielibrary" | "tvlibrary" | "musiclibrary" | "logicx"
        | "band" => Some(Category::Video),
        "photoslibrary" | "photolibrary" | "lrlibrary" => Some(Category::Images),
        "xcarchive" => Some(Category::Development),
        "mlpackage" => Some(Category::AiModels),
        "pages" | "numbers" | "key" | "rtfd" => Some(Category::Documents),
        _ => None,
    }
}

/// Folder names that always mean developer junk / tooling.
pub fn is_dev_dir_name(name: &str) -> bool {
    matches!(
        name,
        "node_modules"
            | "DerivedData"
            | ".git"
            | ".cargo"
            | ".rustup"
            | ".npm"
            | ".pnpm-store"
            | ".yarn"
            | ".gradle"
            | ".m2"
            | ".cocoapods"
            | "Pods"
            | "CoreSimulator"
            | ".venv"
            | "venv"
            | "__pycache__"
            | ".expo"
            | ".next"
            | ".turbo"
    )
}

/// Folder names that mean local AI model stores.
pub fn is_ai_dir_name(name: &str) -> bool {
    matches!(name, ".ollama" | ".lmstudio" | "huggingface" | "lm-studio")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions() {
        assert_eq!(extension("a.MP4").as_deref(), Some("mp4"));
        assert_eq!(extension(".zshrc"), None);
        assert_eq!(extension("noext"), None);
        assert_eq!(kind_label("x.gguf", false), "AI Model");
        assert_eq!(kind_label("Photos Library.photoslibrary", true), "Library");
        assert!(is_package_dir("Docker.app"));
    }
}

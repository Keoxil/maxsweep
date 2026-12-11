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

    /// RGB colour (same palette as the treemap tiles).
    pub fn rgb(self) -> (u8, u8, u8) {
        PALETTE[self.index()]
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

/// Vivid colours for treemap tiles. Index 0..9 match `Category::ALL`; the rest
/// are extra file families so the map stays colourful. No browns.
pub const PALETTE: [(u8, u8, u8); 16] = [
    // One lightness and saturation for every hue, so no colour shouts.
    (0x9A, 0x7B, 0xFF), // 0 video & audio  violet
    (0xF2, 0x7B, 0xA6), // 1 images         soft rose
    (0x4C, 0x8D, 0xF6), // 2 app data       azure
    (0x5B, 0xCB, 0x6E), // 3 development    green
    (0xF2, 0xA5, 0x41), // 4 AI models      amber
    (0x2B, 0xB5, 0xA0), // 5 apps           teal-green (clearly not azure)
    (0xF2, 0x77, 0x5F), // 6 downloads      coral
    (0xE9, 0xCF, 0x5B), // 7 documents      yellow
    (0x7D, 0x8A, 0xA3), // 8 system         grey-blue
    (0xA9, 0xB1, 0xC2), // 9 other          light grey
    (0x45, 0xC4, 0xE0), // 10 archives & disk images  sky cyan
    (0xB5, 0xD8, 0x5A), // 11 source code   lime
    (0x7C, 0x83, 0xE8), // 12 caches & logs indigo
    (0xC7, 0x7D, 0xDB), // 13 databases     orchid
    (0x94, 0xA3, 0xB8), // 14 libraries     slate
    (0xD6, 0xE0, 0x7A), // 15 fonts & misc  pale lime
];

/// Palette index for a file: its family when we know it, else its category.
/// Files of unknown type get a stable colour picked from their extension.
pub fn leaf_color(name: &str, cat: Category) -> u8 {
    let ext = extension(name).unwrap_or_default();
    let family = match ext.as_str() {
        "zip" | "tar" | "gz" | "tgz" | "xz" | "7z" | "rar" | "bz2" | "zst" | "xip" | "pkg" | "dmg"
        | "iso" | "img" | "sparseimage" | "vmdk" | "qcow2" | "vdi" => Some(10),
        "rs" | "js" | "ts" | "tsx" | "jsx" | "py" | "swift" | "c" | "h" | "cpp" | "hpp" | "go" | "java"
        | "kt" | "rb" | "php" | "cs" | "m" | "mm" | "html" | "css" | "scss" | "json" | "yaml" | "yml"
        | "toml" | "xml" | "sh" | "lua" | "dart" | "vue" | "svelte" => Some(11),
        "log" | "cache" | "tmp" | "temp" | "crash" | "ips" | "diag" => Some(12),
        "db" | "sqlite" | "sqlite3" | "realm" | "sqlite-wal" | "db-wal" | "ldb" | "parquet" => Some(13),
        "dylib" | "so" | "a" | "o" | "framework" | "node" | "wasm" | "dll" | "lib" | "bin" | "car" => Some(14),
        "ttf" | "otf" | "ttc" | "woff" | "woff2" => Some(15),
        _ => None,
    };
    if let Some(f) = family {
        return f;
    }
    if cat != Category::Other {
        return cat.index() as u8;
    }
    // Unknown type: a stable vivid colour from the extension (never grey).
    let h = ext.bytes().fold(0u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
    const VIVID: [u8; 6] = [10, 11, 12, 13, 6, 0];
    VIVID[(h as usize) % VIVID.len()]
}

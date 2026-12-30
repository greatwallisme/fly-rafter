// Rust guideline compliant 2026-12-30
//! The `fr-tool-document` row configuration (dsh `tool-document` Config
//! 1:1, keys projected to kebab-case).

use serde_json::Value;

/// Default activation skills (dsh `['office']`).
pub const DEFAULT_ACTIVATION_SKILLS: &[&str] = &["office"];
/// Default render image count limit.
pub const DEFAULT_MAX_IMAGES: u64 = 20;
/// Default per-image pixel limit.
pub const DEFAULT_MAX_IMAGE_PIXELS: u64 = 8_388_608;
/// Default per-image dimension limit.
pub const DEFAULT_MAX_IMAGE_DIMENSION: u64 = 8192;
/// Default total PNG byte limit.
pub const DEFAULT_MAX_IMAGE_BYTES: u64 = 33_554_432;

/// The validated configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Skill names whose successful loading admits all three tools.
    pub activation_skills: Vec<String>,
    /// Maximum images one render returns.
    pub max_images: u64,
    /// Maximum pixels of each image.
    pub max_image_pixels: u64,
    /// Maximum width and height of each image.
    pub max_image_dimension: u64,
    /// Maximum PNG bytes across all images of one render.
    pub max_image_bytes: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            activation_skills: DEFAULT_ACTIVATION_SKILLS
                .iter()
                .map(|name| (*name).to_owned())
                .collect(),
            max_images: DEFAULT_MAX_IMAGES,
            max_image_pixels: DEFAULT_MAX_IMAGE_PIXELS,
            max_image_dimension: DEFAULT_MAX_IMAGE_DIMENSION,
            max_image_bytes: DEFAULT_MAX_IMAGE_BYTES,
        }
    }
}

fn integer(
    value: Option<&Value>,
    key: &str,
    default: u64,
    min: u64,
    max: u64,
) -> Result<u64, String> {
    match value {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Number(number)) => {
            let Some(value) = number.as_u64() else {
                return Err(format!(
                    "tool-document: {key} must be a non-negative integer"
                ));
            };
            if value < min || value > max {
                return Err(format!(
                    "tool-document: {key} must be between {min} and {max}"
                ));
            }
            Ok(value)
        }
        Some(_) => Err(format!(
            "tool-document: {key} must be a non-negative integer"
        )),
    }
}

/// Whether a string is a kebab-case skill name (the dsh pattern).
fn is_kebab_name(name: &str) -> bool {
    let mut segments = name.split('-');
    let first = segments.next().unwrap_or_default();
    if first.is_empty()
        || !first
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
    {
        return false;
    }
    segments.all(|segment| {
        !segment.is_empty()
            && segment
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
    })
}

/// Parses and validates one row configuration (dsh `Config`).
///
/// # Errors
///
/// The dsh validation texts.
pub fn resolve_config(config: &Value) -> Result<Config, String> {
    let mut resolved = Config::default();
    if let Some(value) = config
        .get("activation-skills")
        .filter(|value| !value.is_null())
    {
        let Some(items) = value.as_array() else {
            return Err("tool-document: activation-skills must be an array".to_owned());
        };
        if items.is_empty() {
            return Err(
                "tool-document: activation-skills must contain at least one skill name".to_owned(),
            );
        }
        let mut skills = Vec::with_capacity(items.len());
        for item in items {
            let Some(name) = item.as_str() else {
                return Err("tool-document: activation-skills entries must be strings".to_owned());
            };
            if !is_kebab_name(name) {
                return Err(format!(
                    "tool-document: activation-skills entry {name:?} must be a kebab-case skill name"
                ));
            }
            skills.push(name.to_owned());
        }
        resolved.activation_skills = skills;
    }
    resolved.max_images = integer(
        config.get("max-images"),
        "max-images",
        DEFAULT_MAX_IMAGES,
        1,
        10_000,
    )?;
    resolved.max_image_pixels = integer(
        config.get("max-image-pixels"),
        "max-image-pixels",
        DEFAULT_MAX_IMAGE_PIXELS,
        1,
        16_777_216,
    )?;
    resolved.max_image_dimension = integer(
        config.get("max-image-dimension"),
        "max-image-dimension",
        DEFAULT_MAX_IMAGE_DIMENSION,
        1,
        16_777_216,
    )?;
    resolved.max_image_bytes = integer(
        config.get("max-image-bytes"),
        "max-image-bytes",
        DEFAULT_MAX_IMAGE_BYTES,
        1,
        9_007_199_254_740_991,
    )?;
    Ok(resolved)
}

//! A saved path, whatever its bytes (#1720, boundary 9). Each path is
//! written as its string field, the one a 3.0 spyc reads: its text, with
//! U+FFFD for any byte that isn't UTF-8. A path that isn't UTF-8 also has its
//! exact bytes written beside it, as `<field>_bytes`, an array of numbers,
//! which a reader takes over the text; a 3.0 spyc ignores it. So no path
//! fails a save, and none costs the session the tabs beside it. A field takes
//! this with `#[serde(flatten, with = "saved_path::<kind>::<field>")]`.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// `path` as its string field shows it.
fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// `path`'s exact bytes, when its text can't hold them.
fn exact(path: &Path) -> Option<Vec<u8>> {
    path.to_str()
        .is_none()
        .then(|| path.as_os_str().as_bytes().to_vec())
}

/// A path read back: its bytes when they were saved for its text, else its
/// text. Bytes that don't read as the text are another path's (a text edited
/// by hand), and the text wins.
fn read(text: String, bytes: Option<Vec<u8>>) -> PathBuf {
    match bytes {
        Some(b) if String::from_utf8_lossy(&b) == text => PathBuf::from(OsStr::from_bytes(&b)),
        _ => PathBuf::from(text),
    }
}

/// A field that always holds a path.
macro_rules! one {
    ($module:ident, $field:ident, $bytes:literal) => {
        pub mod $module {
            use serde::{Deserialize, Deserializer, Serialize, Serializer};
            use std::path::PathBuf;

            #[derive(Serialize, Deserialize)]
            struct Saved {
                $field: String,
                #[serde(rename = $bytes, default, skip_serializing_if = "Option::is_none")]
                bytes: Option<Vec<u8>>,
            }

            #[allow(clippy::ptr_arg, reason = "serde's `with` hands the field as it is")]
            pub fn serialize<S: Serializer>(path: &PathBuf, s: S) -> Result<S::Ok, S::Error> {
                Saved {
                    $field: super::super::text(path),
                    bytes: super::super::exact(path),
                }
                .serialize(s)
            }

            pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<PathBuf, D::Error> {
                let saved = Saved::deserialize(d)?;
                Ok(super::super::read(saved.$field, saved.bytes))
            }
        }
    };
}

/// A field that may hold a path.
macro_rules! opt {
    ($module:ident, $field:ident, $bytes:literal) => {
        pub mod $module {
            use serde::{Deserialize, Deserializer, Serialize, Serializer};
            use std::path::PathBuf;

            #[derive(Serialize, Deserialize)]
            struct Saved {
                #[serde(default, skip_serializing_if = "Option::is_none")]
                $field: Option<String>,
                #[serde(rename = $bytes, default, skip_serializing_if = "Option::is_none")]
                bytes: Option<Vec<u8>>,
            }

            #[allow(clippy::ref_option, reason = "serde's `with` hands the field as it is")]
            pub fn serialize<S: Serializer>(
                path: &Option<PathBuf>,
                s: S,
            ) -> Result<S::Ok, S::Error> {
                Saved {
                    $field: path.as_deref().map(super::super::text),
                    bytes: path.as_deref().and_then(super::super::exact),
                }
                .serialize(s)
            }

            pub fn deserialize<'de, D: Deserializer<'de>>(
                d: D,
            ) -> Result<Option<PathBuf>, D::Error> {
                let saved = Saved::deserialize(d)?;
                Ok(match (saved.$field, saved.bytes) {
                    (None, None) => None,
                    (text, bytes) => Some(super::super::read(text.unwrap_or_default(), bytes)),
                })
            }
        }
    };
}

/// A field that holds a list of paths: their bytes, when any path's text
/// can't hold them, one entry each, `null` for a path whose text can.
macro_rules! list {
    ($module:ident, $field:ident, $bytes:literal) => {
        pub mod $module {
            use serde::{Deserialize, Deserializer, Serialize, Serializer};
            use std::path::PathBuf;

            #[derive(Serialize, Deserialize)]
            struct Saved {
                #[serde(default, skip_serializing_if = "Vec::is_empty")]
                $field: Vec<String>,
                #[serde(rename = $bytes, default, skip_serializing_if = "Option::is_none")]
                bytes: Option<Vec<Option<Vec<u8>>>>,
            }

            #[allow(clippy::ptr_arg, reason = "serde's `with` hands the field as it is")]
            pub fn serialize<S: Serializer>(paths: &Vec<PathBuf>, s: S) -> Result<S::Ok, S::Error> {
                let exact: Vec<Option<Vec<u8>>> =
                    paths.iter().map(|p| super::super::exact(p)).collect();
                Saved {
                    $field: paths.iter().map(|p| super::super::text(p)).collect(),
                    bytes: exact.iter().any(Option::is_some).then_some(exact),
                }
                .serialize(s)
            }

            pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<PathBuf>, D::Error> {
                let saved = Saved::deserialize(d)?;
                let mut bytes = saved.bytes.unwrap_or_default().into_iter();
                Ok(saved
                    .$field
                    .into_iter()
                    .map(|text| super::super::read(text, bytes.next().flatten()))
                    .collect())
            }
        }
    };
}

/// Paths a saved tab, project or task always holds.
pub mod one {
    one!(cwd, cwd, "cwd_bytes");
    one!(start_dir, start_dir, "start_dir_bytes");
    one!(jar_socket, jar_socket, "jar_socket_bytes");
}

/// Paths they may hold.
pub mod opt {
    opt!(codex_home, codex_home, "codex_home_bytes");
    opt!(claude_home, claude_home, "claude_home_bytes");
    opt!(jar_socket, jar_socket, "jar_socket_bytes");
    opt!(home, home, "home_bytes");
    opt!(left_cwd, left_cwd, "left_cwd_bytes");
    opt!(preview_path, preview_path, "preview_path_bytes");
    opt!(right_cwd, right_cwd, "right_cwd_bytes");
    opt!(cursor, cursor, "cursor_bytes");
}

/// Lists of paths.
pub mod list {
    list!(picks, picks, "picks_bytes");
}

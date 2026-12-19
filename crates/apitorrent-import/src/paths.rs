//! Another client's paths, which may be from another kind of machine than this one.

/// Absolute on the machine it ran on, which may not be this one's kind.
pub(crate) fn is_absolute(path: &str) -> bool {
    path.starts_with(['/', '\\']) || has_drive(path)
}

/// Whether this is `C:\…`, which says it is a Windows path.
pub(crate) fn has_drive(path: &str) -> bool {
    matches!(path.as_bytes(), [d, b':', b'/' | b'\\', ..] if d.is_ascii_alphabetic())
}

/// A path's folder, and the name in it. A `\` is part of a name where `/` separates.
pub(crate) fn split(path: &str) -> (&str, &str) {
    let separators: &[char] = if path.starts_with('/') {
        &['/']
    } else {
        &['/', '\\']
    };
    let path = path.trim_end_matches(separators);
    let Some(at) = path.rfind(separators) else {
        return ("", path);
    };
    let (folder, name) = (&path[..at], &path[at + 1..]);
    // The top of a drive, or of everything, keeps its separator.
    if folder.is_empty() || folder.ends_with(':') {
        (&path[..=at], name)
    } else {
        (folder, name)
    }
}

/// `path` from `folder` on, with `/` separators, when it is in there.
pub(crate) fn under(folder: &str, path: &str) -> Option<String> {
    let (folder, path) = (folder.replace('\\', "/"), path.replace('\\', "/"));
    let start = path.get(..folder.len())?;
    let same = if has_drive(&path) {
        start.eq_ignore_ascii_case(&folder)
    } else {
        start == folder
    };
    let rest = &path[folder.len()..];
    (same && (folder.ends_with('/') || rest.starts_with('/')))
        .then(|| rest.trim_start_matches('/').to_owned())
        .filter(|r| !r.is_empty())
}

pub(crate) fn same_path(a: &str, b: &str) -> bool {
    let plain = |p: &str| p.replace('\\', "/").trim_end_matches('/').to_owned();
    let (a, b) = (plain(a), plain(b));
    a == b || (has_drive(&a) && a.eq_ignore_ascii_case(&b))
}

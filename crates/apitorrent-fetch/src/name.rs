//! What to call a file from a link.

use apitorrent_metainfo::sanitize;
use apitorrent_tracker::reqwest::header::{CONTENT_DISPOSITION, HeaderMap};
use percent_encoding::{percent_decode, percent_decode_str};
use url::Url;

/// The name of the file at `url`: the one the server gives it, else the last part of the
/// URL, else the host. Always one safe path component.
pub fn file_name(headers: &HeaderMap, url: &Url) -> String {
    let given = headers
        .get(CONTENT_DISPOSITION)
        .and_then(|v| disposition(v.as_bytes()));
    let from_url = || {
        let last = url.path_segments()?.rfind(|s| !s.is_empty())?;
        Some(percent_decode_str(last).collect::<Vec<u8>>())
    };
    let raw = given
        .filter(|n| !n.is_empty())
        .or_else(from_url)
        .unwrap_or_else(|| url.host_str().unwrap_or("download").into());
    // A server may send a whole path; the name is its last part.
    let last = raw
        .rsplit(|b| matches!(b, b'/' | b'\\'))
        .find(|p| !p.is_empty())
        .unwrap_or_default();
    sanitize::component(last)
}

/// The file name in a `Content-Disposition` header (RFC 6266). `filename*` counts before
/// `filename`.
fn disposition(value: &[u8]) -> Option<Vec<u8>> {
    let mut plain = None;
    for (name, value) in parameters(value) {
        if name.eq_ignore_ascii_case("filename*") {
            // `UTF-8'en'na%C3%AFve.txt`. In another character set, `filename` has to do.
            let mut parts = value.splitn(3, |b| *b == b'\'');
            let charset = parts.next().unwrap_or_default();
            if let (Some(_), Some(text)) = (parts.next(), parts.next())
                && charset.eq_ignore_ascii_case(b"utf-8")
            {
                return Some(percent_decode(text).collect());
            }
        } else if name.eq_ignore_ascii_case("filename") && plain.is_none() {
            plain = Some(value);
        }
    }
    plain
}

/// The parameters after the first `;`, with quotes and backslashes undone.
fn parameters(value: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut rest = value.iter().copied().skip_while(|b| *b != b';').peekable();
    // Each round starts at a `;`.
    while rest.next().is_some() {
        let mut name = Vec::new();
        while let Some(b) = rest.next_if(|b| !matches!(b, b'=' | b';')) {
            name.push(b);
        }
        let mut value = Vec::new();
        if rest.next_if_eq(&b'=').is_some() {
            while rest.next_if(u8::is_ascii_whitespace).is_some() {}
            if rest.next_if_eq(&b'"').is_some() {
                while let Some(b) = rest.next() {
                    match b {
                        b'"' => break,
                        b'\\' => value.extend(rest.next()),
                        b => value.push(b),
                    }
                }
                while rest.next_if(|b| *b != b';').is_some() {}
            } else {
                while let Some(b) = rest.next_if(|b| *b != b';') {
                    value.push(b);
                }
                value.truncate(value.trim_ascii_end().len());
            }
        }
        let name = String::from_utf8_lossy(name.trim_ascii()).into_owned();
        out.push((name, value));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use apitorrent_tracker::reqwest::header::HeaderValue;

    fn name(url: &str, header: Option<&[u8]>) -> String {
        let mut headers = HeaderMap::new();
        if let Some(h) = header {
            headers.insert(CONTENT_DISPOSITION, HeaderValue::from_bytes(h).unwrap());
        }
        file_name(&headers, &Url::parse(url).unwrap())
    }

    #[test]
    fn from_the_url() {
        for (url, expected) in [
            (
                "https://h.example/a/My%20File.iso?token=secret",
                "My File.iso",
            ),
            ("https://h.example/dir/", "dir"),
            ("https://h.example/", "h.example"),
            ("https://h.example/a%2F..%2Fpasswd", "passwd"),
            ("https://h.example/a%2F..", "_"),
            ("https://h.example/CON", "_CON"),
        ] {
            assert_eq!(name(url, None), expected, "{url}");
        }
    }

    #[test]
    fn from_the_server() {
        let cases: &[(&[u8], &str)] = &[
            (b"attachment; filename=plain.zip", "plain.zip"),
            (b"attachment; filename = \"a; b.zip\" ; size=3", "a; b.zip"),
            (b"attachment; filename=\"q\\\"x\\\".zip\"", "q_x_.zip"),
            (
                b"attachment; filename=\"x.txt\"; filename*=UTF-8''na%C3%AFve.txt",
                "na\u{ef}ve.txt",
            ),
            (
                b"attachment; filename=\"na\xc3\xafve.txt\"",
                "na\u{ef}ve.txt",
            ),
            (b"attachment; filename=\"/etc/cron.d/job\"", "job"),
            (b"attachment; filename=\"C:\\\\Windows\\\\x.dll\"", "x.dll"),
            (b"attachment; filename=\"..\"", "_"),
            // Nothing to go by: the URL's.
            (b"attachment", "u.bin"),
            (b"attachment; filename=\"\"", "u.bin"),
            (b"inline; filename*=broken", "u.bin"),
        ];
        for (header, expected) in cases {
            let got = name("https://h.example/u.bin", Some(header));
            assert_eq!(got, *expected, "{}", String::from_utf8_lossy(header));
        }
    }
}

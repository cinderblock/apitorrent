/// Text as it goes into XML, in an element or a quoted attribute. Characters that XML 1.0 can't
/// have at all are left out.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t' | '\n' | '\r' => out.push(' '),
            '\u{0}'..='\u{1f}' | '\u{7f}'..='\u{9f}' | '\u{fffe}' | '\u{ffff}' => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn markup_is_text() {
        let title = "</dc:title><res>\"it's\" & more\u{0}\u{1b}";
        let safe = "&lt;/dc:title&gt;&lt;res&gt;&quot;it&apos;s&quot; &amp; more";
        assert_eq!(escape(title), safe);
    }

    proptest! {
        /// Whatever a title holds, it opens no element of its own.
        #[test]
        fn any_text_stays_text(text in any::<String>()) {
            let xml = format!("<a>{}</a>", escape(&text));
            let mut reader = quick_xml::Reader::from_str(&xml);
            let mut opened = 0;
            loop {
                match reader.read_event() {
                    Ok(quick_xml::events::Event::Eof) => break,
                    Ok(quick_xml::events::Event::Start(_)) => opened += 1,
                    Ok(_) => {}
                    Err(e) => return Err(TestCaseError::fail(e.to_string())),
                }
            }
            prop_assert_eq!(opened, 1);
        }
    }
}

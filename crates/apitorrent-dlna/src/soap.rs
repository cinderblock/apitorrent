//! SOAP, as UPnP control uses it: one action with text arguments in, one answer out.

use std::fmt::Write as _;

use quick_xml::Reader;
use quick_xml::escape::resolve_predefined_entity;
use quick_xml::events::{BytesStart, Event};

use crate::xml::escape;

/// More than any player sends.
const MAX_ARGUMENTS: usize = 32;

/// What a player asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Action {
    pub name: String,
    pub arguments: Vec<(String, String)>,
}

impl Action {
    fn named(name: String) -> Self {
        Self {
            name,
            arguments: Vec::new(),
        }
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.arguments
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    /// A number; one that is missing or isn't a number is a fault.
    pub fn number(&self, name: &str) -> Result<u32, Fault> {
        self.get(name)
            .and_then(|v| v.trim().parse().ok())
            .ok_or(Fault::INVALID_ARGS)
    }
}

/// A UPnP error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("{text} ({code})")]
pub struct Fault {
    pub code: u16,
    pub text: &'static str,
}

impl Fault {
    pub const INVALID_ACTION: Self = Self::new(401, "Invalid Action");
    pub const INVALID_ARGS: Self = Self::new(402, "Invalid Args");
    pub const ACTION_FAILED: Self = Self::new(501, "Action Failed");
    pub const NO_SUCH_OBJECT: Self = Self::new(701, "No such object");
    pub const INVALID_CONNECTION: Self = Self::new(706, "Invalid connection reference");
    pub const BAD_SEARCH: Self = Self::new(708, "Unsupported or invalid search criteria");
    pub const NO_SUCH_CONTAINER: Self = Self::new(710, "No such container");

    const fn new(code: u16, text: &'static str) -> Self {
        Self { code, text }
    }
}

fn local_name(e: &BytesStart<'_>) -> String {
    e.local_name().as_ref().to_owned()
}

/// Read a request's body. A document with entities of its own is refused, so it can't blow up.
pub fn parse(body: &[u8]) -> Option<Action> {
    let text = std::str::from_utf8(body).ok()?;
    let mut reader = Reader::from_str(text.trim_start_matches('\u{feff}'));
    // Envelope, Body, the action, and its arguments are one in another.
    let mut depth = 0usize;
    let mut in_body = false;
    let mut action: Option<Action> = None;
    let mut value: Option<(String, String)> = None;
    loop {
        match reader.read_event().ok()? {
            Event::Start(e) => {
                let name = local_name(&e);
                match depth {
                    0 if name != "Envelope" => return None,
                    1 => in_body = name == "Body",
                    2 if in_body && action.is_none() => action = Some(Action::named(name)),
                    3 if in_body => value = Some((name, String::new())),
                    _ => {}
                }
                depth += 1;
            }
            Event::Empty(e) => {
                let name = local_name(&e);
                match (depth, &mut action) {
                    (2, None) if in_body => action = Some(Action::named(name)),
                    (3, Some(a)) if in_body => a.arguments.push((name, String::new())),
                    _ => {}
                }
            }
            Event::End(_) => {
                depth = depth.checked_sub(1)?;
                if depth == 3
                    && let (Some(v), Some(a)) = (value.take(), &mut action)
                {
                    a.arguments.push(v);
                }
            }
            Event::Text(t) => {
                if let Some((_, v)) = &mut value {
                    v.push_str(&t.xml10_content());
                }
            }
            Event::CData(t) => {
                if let Some((_, v)) = &mut value {
                    v.push_str(&t.xml10_content());
                }
            }
            Event::GeneralRef(r) => {
                if let Some((_, v)) = &mut value {
                    if let Some(c) = r.resolve_char_ref().ok()? {
                        v.push(c);
                    } else {
                        v.push_str(resolve_predefined_entity(&r)?);
                    }
                }
            }
            Event::DocType(_) => return None,
            Event::Eof => break,
            _ => {}
        }
        if action
            .as_ref()
            .is_some_and(|a| a.arguments.len() > MAX_ARGUMENTS)
        {
            return None;
        }
    }
    action.filter(|_| depth == 0)
}

fn envelope(body: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
         s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\">\
         <s:Body>{body}</s:Body></s:Envelope>"
    )
}

/// The answer to an action.
pub fn answer(service: &str, action: &str, arguments: &[(&str, &str)]) -> String {
    let mut body = format!("<u:{action}Response xmlns:u=\"{service}\">");
    for (name, value) in arguments {
        write!(body, "<{name}>{}</{name}>", escape(value)).expect("writing to a string works");
    }
    write!(body, "</u:{action}Response>").expect("writing to a string works");
    envelope(&body)
}

/// The answer to an action that can't be done; it goes with status 500.
pub fn fault(f: Fault) -> String {
    envelope(&format!(
        "<s:Fault><faultcode>s:Client</faultcode><faultstring>UPnPError</faultstring><detail>\
         <UPnPError xmlns=\"urn:schemas-upnp-org:control-1-0\"><errorCode>{}</errorCode>\
         <errorDescription>{}</errorDescription></UPnPError></detail></s:Fault>",
        f.code,
        escape(f.text)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const BROWSE: &str = r#"<?xml version="1.0"?>
<s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/"><s:Body>
<u:Browse xmlns:u="urn:schemas-upnp-org:service:ContentDirectory:1">
<ObjectID>0</ObjectID><BrowseFlag>BrowseDirectChildren</BrowseFlag><Filter>*</Filter>
<StartingIndex>0</StartingIndex><RequestedCount>10</RequestedCount><SortCriteria/>
</u:Browse></s:Body></s:Envelope>"#;

    #[test]
    fn an_action() {
        let a = parse(BROWSE.as_bytes()).unwrap();
        assert_eq!(a.name, "Browse");
        assert_eq!(a.get("BrowseFlag"), Some("BrowseDirectChildren"));
        assert_eq!(a.number("RequestedCount"), Ok(10));
        assert_eq!(a.get("SortCriteria"), Some(""));
        assert_eq!(a.number("Nope"), Err(Fault::INVALID_ARGS));
    }

    #[test]
    fn escaped_arguments() {
        let xml = BROWSE.replace("<Filter>*", "<Filter>a &amp; &quot;b&quot; &#x41;");
        let a = parse(xml.as_bytes()).unwrap();
        assert_eq!(a.get("Filter"), Some("a & \"b\" A"));
    }

    #[test]
    fn what_isnt_an_action() {
        let bomb = BROWSE.replace("<s:Envelope", "<!DOCTYPE x [<!ENTITY a \"b\">]><s:Envelope");
        let own = BROWSE.replace("<Filter>*", "<Filter>&a;");
        let many = BROWSE.replace("<Filter>*</Filter>", &"<Filter>*</Filter>".repeat(100));
        for bad in ["", "hello", "<a/>", "<Envelope><Body>", &bomb, &own, &many] {
            assert_eq!(parse(bad.as_bytes()), None, "{bad}");
        }
        assert_eq!(parse(&[0xff, 0xfe]), None);
    }

    #[test]
    fn answers_read_back() {
        let xml = answer("urn:x", "Browse", &[("Result", "<DIDL a=\"1\"/>")]);
        assert!(xml.contains("&lt;DIDL a=&quot;1&quot;/&gt;"));
        let a = parse(xml.as_bytes()).unwrap();
        assert_eq!(a.name, "BrowseResponse");
        assert_eq!(a.get("Result"), Some("<DIDL a=\"1\"/>"));
        assert!(fault(Fault::NO_SUCH_OBJECT).contains("<errorCode>701</errorCode>"));
    }

    proptest! {
        #[test]
        fn never_panics(body in proptest::collection::vec(any::<u8>(), 0..400)) {
            let _ = parse(&body);
        }
    }
}

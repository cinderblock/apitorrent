//! What the server says it is, and what its services can do.

use std::fmt::Write as _;

use crate::xml::escape;
use crate::{CONNECTION_MANAGER, CONTENT_DIRECTORY, DEVICE};

/// The paths the description names.
pub mod path {
    pub const DEVICE: &str = "/device.xml";
    pub const ICON: &str = "/icon.png";
    pub const CONTENT_DIRECTORY: &str = "/content-directory.xml";
    pub const CONTENT_DIRECTORY_CONTROL: &str = "/content-directory/control";
    pub const CONTENT_DIRECTORY_EVENTS: &str = "/content-directory/events";
    pub const CONNECTION_MANAGER: &str = "/connection-manager.xml";
    pub const CONNECTION_MANAGER_CONTROL: &str = "/connection-manager/control";
    pub const CONNECTION_MANAGER_EVENTS: &str = "/connection-manager/events";
}

/// The picture that stands for the server, a square PNG.
pub const ICON: &[u8] = include_bytes!("icon.png");
const ICON_SIZE: u32 = 128;

/// The device's description, for a server with this name and UUID.
pub fn device(name: &str, id: &str) -> String {
    let mut services = String::new();
    for (kind, short, about, control, events) in [
        (
            CONTENT_DIRECTORY,
            "ContentDirectory",
            path::CONTENT_DIRECTORY,
            path::CONTENT_DIRECTORY_CONTROL,
            path::CONTENT_DIRECTORY_EVENTS,
        ),
        (
            CONNECTION_MANAGER,
            "ConnectionManager",
            path::CONNECTION_MANAGER,
            path::CONNECTION_MANAGER_CONTROL,
            path::CONNECTION_MANAGER_EVENTS,
        ),
    ] {
        let _ = write!(
            services,
            "<service><serviceType>{kind}</serviceType>\
             <serviceId>urn:upnp-org:serviceId:{short}</serviceId><SCPDURL>{about}</SCPDURL>\
             <controlURL>{control}</controlURL><eventSubURL>{events}</eventSubURL></service>"
        );
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <root xmlns=\"urn:schemas-upnp-org:device-1-0\" \
         xmlns:dlna=\"urn:schemas-dlna-org:device-1-0\">\
         <specVersion><major>1</major><minor>0</minor></specVersion>\
         <device><dlna:X_DLNADOC>DMS-1.50</dlna:X_DLNADOC><deviceType>{DEVICE}</deviceType>\
         <friendlyName>{}</friendlyName><manufacturer>apitorrent</manufacturer>\
         <manufacturerURL>https://github.com/cinderblock/apitorrent</manufacturerURL>\
         <modelDescription>Shared media of an apitorrent server</modelDescription>\
         <modelName>apitorrent</modelName><modelNumber>1</modelNumber>\
         <modelURL>https://github.com/cinderblock/apitorrent</modelURL>\
         <UDN>uuid:{}</UDN>\
         <iconList><icon><mimetype>image/png</mimetype><width>{ICON_SIZE}</width>\
         <height>{ICON_SIZE}</height><depth>24</depth><url>{}</url></icon></iconList>\
         <serviceList>{services}</serviceList></device></root>",
        escape(name),
        escape(id),
        path::ICON
    )
}

/// An action's arguments: the name, whether it comes in, and the variable it is about.
type Arguments = &'static [(&'static str, bool, &'static str)];
/// A state variable: its name, its type, whether it is evented, and the values it may have.
type Variable = (&'static str, &'static str, bool, &'static [&'static str]);

fn service(actions: &[(&str, Arguments)], variables: &[Variable]) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <scpd xmlns=\"urn:schemas-upnp-org:service-1-0\">\
         <specVersion><major>1</major><minor>0</minor></specVersion><actionList>",
    );
    let written = (|| {
        for (name, arguments) in actions {
            write!(out, "<action><name>{name}</name><argumentList>")?;
            for (name, comes_in, about) in *arguments {
                let direction = if *comes_in { "in" } else { "out" };
                write!(
                    out,
                    "<argument><name>{name}</name><direction>{direction}</direction>\
                     <relatedStateVariable>{about}</relatedStateVariable></argument>"
                )?;
            }
            out.push_str("</argumentList></action>");
        }
        out.push_str("</actionList><serviceStateTable>");
        for (name, kind, evented, values) in variables {
            let evented = if *evented { "yes" } else { "no" };
            write!(
                out,
                "<stateVariable sendEvents=\"{evented}\"><name>{name}</name>\
                 <dataType>{kind}</dataType>"
            )?;
            if !values.is_empty() {
                out.push_str("<allowedValueList>");
                for v in *values {
                    write!(out, "<allowedValue>{v}</allowedValue>")?;
                }
                out.push_str("</allowedValueList>");
            }
            out.push_str("</stateVariable>");
        }
        out.push_str("</serviceStateTable></scpd>");
        std::fmt::Result::Ok(())
    })();
    written.expect("writing to a string works");
    out
}

/// What `ContentDirectory` can do.
pub fn content_directory() -> String {
    const BROWSE: Arguments = &[
        ("ObjectID", true, "A_ARG_TYPE_ObjectID"),
        ("BrowseFlag", true, "A_ARG_TYPE_BrowseFlag"),
        ("Filter", true, "A_ARG_TYPE_Filter"),
        ("StartingIndex", true, "A_ARG_TYPE_Index"),
        ("RequestedCount", true, "A_ARG_TYPE_Count"),
        ("SortCriteria", true, "A_ARG_TYPE_SortCriteria"),
        ("Result", false, "A_ARG_TYPE_Result"),
        ("NumberReturned", false, "A_ARG_TYPE_Count"),
        ("TotalMatches", false, "A_ARG_TYPE_Count"),
        ("UpdateID", false, "A_ARG_TYPE_UpdateID"),
    ];
    const SEARCH: Arguments = &[
        ("ContainerID", true, "A_ARG_TYPE_ObjectID"),
        ("SearchCriteria", true, "A_ARG_TYPE_SearchCriteria"),
        ("Filter", true, "A_ARG_TYPE_Filter"),
        ("StartingIndex", true, "A_ARG_TYPE_Index"),
        ("RequestedCount", true, "A_ARG_TYPE_Count"),
        ("SortCriteria", true, "A_ARG_TYPE_SortCriteria"),
        ("Result", false, "A_ARG_TYPE_Result"),
        ("NumberReturned", false, "A_ARG_TYPE_Count"),
        ("TotalMatches", false, "A_ARG_TYPE_Count"),
        ("UpdateID", false, "A_ARG_TYPE_UpdateID"),
    ];
    service(
        &[
            (
                "GetSearchCapabilities",
                &[("SearchCaps", false, "SearchCapabilities")],
            ),
            (
                "GetSortCapabilities",
                &[("SortCaps", false, "SortCapabilities")],
            ),
            ("GetSystemUpdateID", &[("Id", false, "SystemUpdateID")]),
            ("Browse", BROWSE),
            ("Search", SEARCH),
        ],
        &[
            ("SearchCapabilities", "string", false, &[]),
            ("SortCapabilities", "string", false, &[]),
            ("SystemUpdateID", "ui4", true, &[]),
            ("A_ARG_TYPE_ObjectID", "string", false, &[]),
            ("A_ARG_TYPE_Result", "string", false, &[]),
            ("A_ARG_TYPE_SearchCriteria", "string", false, &[]),
            (
                "A_ARG_TYPE_BrowseFlag",
                "string",
                false,
                &["BrowseMetadata", "BrowseDirectChildren"],
            ),
            ("A_ARG_TYPE_Filter", "string", false, &[]),
            ("A_ARG_TYPE_SortCriteria", "string", false, &[]),
            ("A_ARG_TYPE_Index", "ui4", false, &[]),
            ("A_ARG_TYPE_Count", "ui4", false, &[]),
            ("A_ARG_TYPE_UpdateID", "ui4", false, &[]),
        ],
    )
}

/// What `ConnectionManager` can do.
pub fn connection_manager() -> String {
    const INFO: Arguments = &[
        ("ConnectionID", true, "A_ARG_TYPE_ConnectionID"),
        ("RcsID", false, "A_ARG_TYPE_RcsID"),
        ("AVTransportID", false, "A_ARG_TYPE_AVTransportID"),
        ("ProtocolInfo", false, "A_ARG_TYPE_ProtocolInfo"),
        (
            "PeerConnectionManager",
            false,
            "A_ARG_TYPE_ConnectionManager",
        ),
        ("PeerConnectionID", false, "A_ARG_TYPE_ConnectionID"),
        ("Direction", false, "A_ARG_TYPE_Direction"),
        ("Status", false, "A_ARG_TYPE_ConnectionStatus"),
    ];
    const STATUS: &[&str] = &[
        "OK",
        "ContentFormatMismatch",
        "InsufficientBandwidth",
        "UnreliableChannel",
        "Unknown",
    ];
    service(
        &[
            (
                "GetProtocolInfo",
                &[
                    ("Source", false, "SourceProtocolInfo"),
                    ("Sink", false, "SinkProtocolInfo"),
                ],
            ),
            (
                "GetCurrentConnectionIDs",
                &[("ConnectionIDs", false, "CurrentConnectionIDs")],
            ),
            ("GetCurrentConnectionInfo", INFO),
        ],
        &[
            ("SourceProtocolInfo", "string", true, &[]),
            ("SinkProtocolInfo", "string", true, &[]),
            ("CurrentConnectionIDs", "string", true, &[]),
            ("A_ARG_TYPE_ConnectionStatus", "string", false, STATUS),
            ("A_ARG_TYPE_ConnectionManager", "string", false, &[]),
            (
                "A_ARG_TYPE_Direction",
                "string",
                false,
                &["Input", "Output"],
            ),
            ("A_ARG_TYPE_ProtocolInfo", "string", false, &[]),
            ("A_ARG_TYPE_ConnectionID", "i4", false, &[]),
            ("A_ARG_TYPE_AVTransportID", "i4", false, &[]),
            ("A_ARG_TYPE_RcsID", "i4", false, &[]),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The text of every `<tag>`; every tag must be closed.
    fn texts(xml: &str, tag: &str) -> Vec<String> {
        let mut reader = quick_xml::Reader::from_str(xml);
        let (mut open, mut out) = (Vec::new(), Vec::new());
        loop {
            match reader.read_event().unwrap() {
                quick_xml::events::Event::Start(e) => {
                    open.push(e.name().as_ref().to_owned());
                }
                quick_xml::events::Event::End(_) => {
                    open.pop().unwrap();
                }
                quick_xml::events::Event::Text(t) if open.last().is_some_and(|o| o == tag) => {
                    out.push(t.xml10_content().into_owned());
                }
                quick_xml::events::Event::Eof => break,
                _ => {}
            }
        }
        assert!(open.is_empty());
        out
    }

    #[test]
    fn the_device() {
        let xml = device("Cam's <TV>", "12-34");
        assert!(xml.contains("<friendlyName>Cam&apos;s &lt;TV&gt;</friendlyName>"));
        assert_eq!(texts(&xml, "UDN"), ["uuid:12-34"]);
        assert_eq!(
            texts(&xml, "serviceType"),
            [CONTENT_DIRECTORY, CONNECTION_MANAGER]
        );
    }

    #[test]
    fn every_argument_has_its_variable() {
        for xml in [content_directory(), connection_manager()] {
            let (_, table) = xml.split_once("<serviceStateTable>").unwrap();
            for about in texts(&xml, "relatedStateVariable") {
                assert!(table.contains(&format!("<name>{about}</name>")), "{about}");
            }
        }
    }
}

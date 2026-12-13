//! The general XMP merger can synthesize a new packet if it finds no RDF.
//! That fallback is unsafe for an existing file of unknown provenance.
use anyhow::{ensure, Context, Result};
use quick_xml::{events::Event, Reader};

pub(super) fn validate(xml: &str) -> Result<()> {
    let mut reader = Reader::from_str(xml.trim_start_matches('\u{feff}'));
    let mut depth = 0usize;
    let mut has_root = false;
    let mut mergeable = false;
    loop {
        let event = reader
            .read_event()
            .context("E_INVALID: Malformed XMP sidecar")?;
        let start = matches!(&event, Event::Start(_));
        match event {
            Event::Start(tag) | Event::Empty(tag) => {
                if depth == 0 {
                    ensure!(!has_root, "E_INVALID: Multiple XMP root elements");
                    has_root = true;
                }
                for attribute in tag.attributes() {
                    attribute.context("E_INVALID: Malformed XMP attribute")?;
                }
                mergeable |= tag.name().as_ref() == b"rdf:Description"
                    || (start && tag.name().as_ref() == b"rdf:RDF");
                if start {
                    depth += 1;
                }
            }
            Event::End(_) => {
                depth = depth
                    .checked_sub(1)
                    .context("E_INVALID: Unexpected XMP closing tag")?;
            }
            Event::Text(text) if depth == 0 => {
                ensure!(
                    text.iter().all(u8::is_ascii_whitespace),
                    "E_INVALID: Unexpected text outside XMP packet"
                );
            }
            Event::DocType(_) | Event::CData(_) if depth == 0 => {
                anyhow::bail!("E_INVALID: Unsupported content outside XMP packet");
            }
            Event::Eof => break,
            _ => {}
        }
    }
    ensure!(
        depth == 0 && mergeable,
        "E_INVALID: Incomplete or unrecognized XMP packet; existing file left intact"
    );
    Ok(())
}

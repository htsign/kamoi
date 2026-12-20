//! Regenerates the icon assets from the SVG sources in ASSETS_DIR.
//!
//! Run from the repository root with `cargo run --release --locked --manifest-path tools/make_icons/Cargo.toml`.
//! (Run once without --locked to create Cargo.lock, then commit it.)
//!
//! Every .ico entry is a PNG. An image of the same size and SVG is rendered once and shared, so the 256 px entry is
//! byte-identical to WINDOW_PNG.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use resvg::{tiny_skia, usvg};

// ---- Settings: adjust these for the project. ---------------------------------------------------------------------

/// Folder of the SVG sources and the generated files, relative to this tool's Cargo.toml.
const ASSETS_DIR: &str = "../../assets";
/// Full drawing, used from 40 px up.
const FULL: &str = "icon.svg";
/// Simplified drawing for 16-32 px. Same as FULL if the project has only one drawing.
const SMALL: &str = "icon-small.svg";
/// Output file names, written into ASSETS_DIR.
const ICO_OUT: &str = "icon.ico";
const WINDOW_PNG: &str = "icon-256.png";
/// Edge length of WINDOW_PNG.
const WINDOW_PNG_SIZE: u32 = 256;

/// Entries of the .ico: edge length in px and SVG.
const ICO_JOBS: [(u32, &str); 8] =
    [(16, SMALL), (20, SMALL), (24, SMALL), (32, SMALL), (40, FULL), (48, FULL), (64, FULL), (256, FULL)];

// ---- End of settings. ----------------------------------------------------------------------------------------------

/// Renders the SVGs of the assets folder to square, transparent PNGs, each size and SVG only once.
struct Renderer {
    assets: PathBuf,
    trees: HashMap<&'static str, usvg::Tree>,
    rendered: HashMap<(u32, &'static str), Vec<u8>>,
}

impl Renderer {
    fn new(assets: &Path) -> Self {
        Self { assets: assets.to_path_buf(), trees: HashMap::new(), rendered: HashMap::new() }
    }

    /// Returns the PNG of `file` at `size` px, rendering it on first use.
    fn png(&mut self, size: u32, file: &'static str) -> Result<Vec<u8>, String> {
        if let Some(png) = self.rendered.get(&(size, file)) {
            return Ok(png.clone());
        }
        if !self.trees.contains_key(file) {
            let path = self.assets.join(file);
            let data = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let text = std::str::from_utf8(&data).map_err(|e| format!("{}: {e}", path.display()))?;
            let tree = load_tree(text).map_err(|e| format!("{}: {e}", path.display()))?;
            self.trees.insert(file, tree);
        }
        let tree = &self.trees[file];
        let mut pixmap = tiny_skia::Pixmap::new(size, size).ok_or_else(|| format!("cannot allocate {size} px pixmap"))?;
        let scale = tiny_skia::Transform::from_scale(size as f32 / tree.size().width(), size as f32 / tree.size().height());
        resvg::render(tree, scale, &mut pixmap.as_mut());
        let png = pixmap.encode_png().map_err(|e| format!("{file} at {size} px: {e}"))?;
        self.rendered.insert((size, file), png.clone());
        Ok(png)
    }
}

/// Parses the SVG, rejects elements this build cannot render, and builds the render tree from the same XML document.
fn load_tree(svg: &str) -> Result<usvg::Tree, String> {
    let doc = parse_xml(svg)?;
    reject_unsupported_elements(&doc)?;
    // usvg 0.51 added the Resolvers argument; on 0.50 and older, drop it.
    usvg::Tree::from_xmltree(&doc, &usvg::Options::default(), &usvg::Resolvers::default()).map_err(|e| e.to_string())
}

/// Parses the XML with the options usvg uses (a DOCTYPE is allowed).
fn parse_xml(svg: &str) -> Result<usvg::roxmltree::Document<'_>, String> {
    let options = usvg::roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
    usvg::roxmltree::Document::parse_with_options(svg, options).map_err(|e| format!("invalid SVG: {e}"))
}

/// Fails on SVG elements this build silently leaves out: `<text>` and `<image>` (resvg features off) and
/// `<foreignObject>`. Elements of other namespaces are left alone, since usvg ignores them anyway.
fn reject_unsupported_elements(doc: &usvg::roxmltree::Document) -> Result<(), String> {
    for node in doc.descendants().filter(|n| n.is_element()) {
        let in_svg_namespace = matches!(node.tag_name().namespace(), None | Some("http://www.w3.org/2000/svg"));
        let name = node.tag_name().name();
        if in_svg_namespace && matches!(name, "text" | "image" | "foreignObject") {
            return Err(format!(
                "<{name}> is not rendered by this build of make_icons; enable the matching resvg feature or draw it as paths"
            ));
        }
    }
    Ok(())
}

/// Converts a length or offset to the u32 the .ico header stores.
fn to_u32(n: usize, what: &str) -> Result<u32, String> {
    u32::try_from(n).map_err(|_| format!("{what} ({n}) does not fit in 32 bits"))
}

/// Packs PNG images into an .ico: ICONDIR + ICONDIRENTRY[] + image data, little-endian. A width/height byte of 0 means 256.
fn pack_ico(entries: &[(u32, Vec<u8>)]) -> Result<Vec<u8>, String> {
    let count = u16::try_from(entries.len()).map_err(|_| format!("too many .ico entries ({})", entries.len()))?;
    let mut out = Vec::new();
    out.extend_from_slice(&0u16.to_le_bytes()); // reserved
    out.extend_from_slice(&1u16.to_le_bytes()); // type: 1 = icon
    out.extend_from_slice(&count.to_le_bytes());
    let mut offset = 6 + 16 * entries.len();
    for (size, png) in entries {
        let dim = if *size >= 256 { 0 } else { u8::try_from(*size).map_err(|_| format!("bad .ico size {size}"))? };
        out.extend_from_slice(&[dim, dim, 0, 0]); // width, height, palette colours, reserved
        out.extend_from_slice(&1u16.to_le_bytes()); // colour planes
        out.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
        out.extend_from_slice(&to_u32(png.len(), "PNG length")?.to_le_bytes());
        out.extend_from_slice(&to_u32(offset, ".ico image offset")?.to_le_bytes());
        offset += png.len();
    }
    for (_, png) in entries {
        out.extend_from_slice(png);
    }
    Ok(out)
}

fn run() -> Result<(), String> {
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join(ASSETS_DIR);
    let mut renderer = Renderer::new(&assets);

    let mut ico_entries = Vec::new();
    for (size, file) in ICO_JOBS {
        ico_entries.push((size, renderer.png(size, file)?));
    }

    // Build every file before writing any, so a rendering or packing failure cannot leave the assets out of step.
    let ico = pack_ico(&ico_entries)?;
    let window_png = renderer.png(WINDOW_PNG_SIZE, FULL)?;

    let write = |name: &str, data: &[u8]| std::fs::write(assets.join(name), data).map_err(|e| format!("{name}: {e}"));
    write(ICO_OUT, &ico)?;
    write(WINDOW_PNG, &window_png)?;
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("make_icons: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(svg: &str) -> Result<(), String> {
        reject_unsupported_elements(&parse_xml(svg)?)
    }

    fn svg_with(body: &str) -> String {
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16">{body}</svg>"#)
    }

    #[test]
    fn svg_of_shapes_only_is_accepted() {
        assert_eq!(check(&svg_with(r#"<rect width="8" height="8"/>"#)), Ok(()));
    }

    #[test]
    fn svg_with_text_image_or_foreign_object_is_rejected_naming_the_element() {
        for (body, name) in [
            (r#"<text x="0" y="8">A</text>"#, "<text>"),
            (r#"<image href="a.png" width="8" height="8"/>"#, "<image>"),
            (r#"<foreignObject width="8" height="8"/>"#, "<foreignObject>"),
        ] {
            let err = check(&svg_with(body)).unwrap_err();
            assert!(err.contains(name), "{err}");
        }
    }

    #[test]
    fn malformed_svg_is_rejected() {
        assert!(check("<svg").unwrap_err().contains("invalid SVG"));
    }

    #[test]
    fn svg_with_doctype_builds_a_tree() {
        let svg = format!(
            r#"<!DOCTYPE svg PUBLIC "-//W3C//DTD SVG 1.1//EN" "http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd">{}"#,
            svg_with(r#"<rect width="8" height="8"/>"#)
        );
        assert_eq!(load_tree(&svg).unwrap().size().width(), 16.0);
    }

    #[test]
    fn element_in_a_foreign_namespace_is_accepted() {
        assert_eq!(check(&svg_with(r#"<foo:text xmlns:foo="urn:x">A</foo:text>"#)), Ok(()));
    }

    #[test]
    fn packed_ico_lists_each_entry_with_offset_and_256_as_zero() {
        let ico = pack_ico(&[(16, vec![1, 2]), (256, vec![3])]).unwrap();
        assert_eq!(&ico[..6], &[0, 0, 1, 0, 2, 0]);
        assert_eq!(ico[6], 16);
        assert_eq!(ico[6 + 16], 0, "256 px is stored as 0");
        assert_eq!(u32::from_le_bytes(ico[18..22].try_into().unwrap()), 6 + 32, "first image follows the directory");
        assert_eq!(&ico[38..], &[1, 2, 3]);
    }

}

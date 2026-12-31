//! Fetch and display a RustRadio server's registered graph snapshot.
use std::collections::BTreeSet;

use rustradio::iq_stream::proto::{ComponentType, Encoding, SampleLayout};
use serde::Deserialize;
use wasm_bindgen::prelude::*;
use web_sys::{Document, Element};

const SVG: &str = "http://www.w3.org/2000/svg";
const COLUMN: usize = 154;
const ROW: usize = 120;
const MARGIN: usize = 16;
const BOX_WIDTH: usize = 136;
const BOX_HEIGHT: usize = 44;
const MAX_GRAPH_ITEMS: usize = 4096;

#[wasm_bindgen(inline_js = "
    export async function fetch_snapshot(url) {
        const response = await fetch(url, {
            cache: 'no-store',
            signal: AbortSignal.timeout(10000),
        });
        if (response.status === 404) return null;
        if (!response.ok) throw new Error('Graph request returned HTTP ' + response.status);
        const reader = response.body.getReader();
        const decoder = new TextDecoder('utf-8', {fatal: true});
        const parts = [];
        let total = 0;
        try {
            for (;;) {
                const {done, value} = await reader.read();
                if (done) break;
                total += value.byteLength;
                if (total > 2 * 1024 * 1024) throw new Error('Graph response is too large');
                parts.push(decoder.decode(value, {stream: true}));
            }
            parts.push(decoder.decode());
            const snapshot = JSON.parse(parts.join(''));
            if (snapshot === null) throw new Error('Invalid graph snapshot');
            return snapshot;
        } catch (error) {
            void reader.cancel().catch(() => {});
            throw error;
        } finally {
            reader.releaseLock();
        }
    }
")]
extern "C" {
    #[wasm_bindgen(catch)]
    async fn fetch_snapshot(url: &str) -> Result<JsValue, JsValue>;
}

/// Blocks and directed connections in a server's registered graph.
#[derive(Deserialize)]
pub struct GraphSnapshot {
    /// Block names in server order. Connections refer to their indices.
    pub blocks: Vec<String>,
    /// Directed connections between blocks.
    pub connections: Vec<GraphConnection>,
}

/// A directed connection between two blocks in a graph snapshot.
#[derive(Deserialize)]
pub struct GraphConnection {
    /// Index of the producing block.
    pub source: u64,
    /// Index of the consuming block.
    pub target: u64,
    /// Stream metadata, when available.
    pub stream_info: Option<StreamInfo>,
}

/// Stream metadata displayed by the graph drawer.
#[derive(Deserialize)]
pub struct StreamInfo {
    /// Stream name.
    pub name: String,
    /// Sample or message rate, if known.
    pub sample_rate_hz: Option<f64>,
    /// Whether the stream carries individual messages.
    #[serde(default)]
    pub messages: bool,
    /// Component type and layout, when advertised by the server.
    pub encoding: Option<Encoding>,
}

impl StreamInfo {
    fn type_label(&self) -> String {
        let Some(encoding) = &self.encoding else {
            return if self.messages {
                "Messages"
            } else {
                "Unknown type"
            }
            .into();
        };
        let component = match encoding.component_type() {
            ComponentType::Float32 => "f32",
            ComponentType::Float64 => "f64",
            ComponentType::Int8 => "i8",
            ComponentType::Uint8 => "u8",
            ComponentType::Int16 => "i16",
            ComponentType::Uint16 => "u16",
            ComponentType::Int32 => "i32",
            ComponentType::Uint32 => "u32",
            ComponentType::Int64 => "i64",
            ComponentType::Uint64 => "u64",
            ComponentType::Utf8 => return "UTF-8 messages".into(),
            ComponentType::Unspecified => return "Unknown type".into(),
        };
        match encoding.layout() {
            SampleLayout::Complex => format!("Complex {component}"),
            SampleLayout::Real => format!("Real {component}"),
            SampleLayout::Unspecified => component.into(),
        }
    }
}

/// Fetch a snapshot from an absolute HTTP(S) graph endpoint.
/// A missing endpoint or unregistered graph returns `None`.
pub async fn fetch_graph(url: &str) -> Result<Option<GraphSnapshot>, JsValue> {
    let value = fetch_snapshot(url).await?;
    if value.is_null() {
        return Ok(None);
    }
    serde_wasm_bindgen::from_value(value)
        .map(Some)
        .map_err(|e| JsValue::from_str(&format!("Invalid graph snapshot: {e}")))
}

fn layers(graph: &GraphSnapshot) -> Result<Vec<usize>, &'static str> {
    let count = graph.blocks.len();
    if count.saturating_add(graph.connections.len()) > MAX_GRAPH_ITEMS {
        return Err("Graph is too large to draw");
    }
    let mut outgoing = vec![Vec::new(); count];
    let mut incoming = vec![0; count];
    for edge in &graph.connections {
        if edge.source >= count as u64 || edge.target >= count as u64 {
            return Err("Graph connection refers to an unknown block");
        }
        outgoing[edge.source as usize].push(edge.target as usize);
        incoming[edge.target as usize] += 1;
    }
    let mut ready: BTreeSet<_> = (0..count).filter(|&i| incoming[i] == 0).collect();
    let mut remaining: BTreeSet<_> = (0..count).collect();
    let mut layer = vec![0; count];
    while let Some(source) = ready.pop_first().or_else(|| remaining.first().copied()) {
        // If every remaining node has an incoming edge, break the cycle at
        // the first node. Edges back to placed nodes are still drawn.
        remaining.remove(&source);
        for &target in &outgoing[source] {
            if remaining.contains(&target) {
                layer[target] = layer[target].max(layer[source] + 1);
                incoming[target] -= 1;
                if incoming[target] == 0 {
                    ready.insert(target);
                }
            }
        }
    }
    Ok(layer)
}

fn svg_element(
    document: &Document,
    parent: &Element,
    name: &str,
    attrs: &[(&str, &str)],
) -> Result<Element, JsValue> {
    let element = document.create_element_ns(Some(SVG), name)?;
    for (name, value) in attrs {
        element.set_attribute(name, value)?;
    }
    parent.append_child(&element)?;
    Ok(element)
}

fn label(
    document: &Document,
    group: &Element,
    x: usize,
    y: usize,
    text: &str,
    limit: usize,
) -> Result<(), JsValue> {
    let mut short: String = text.chars().take(limit).collect();
    if short.len() < text.len() {
        short.push('…');
    }
    svg_element(
        document,
        group,
        "text",
        &[
            ("x", &x.to_string()),
            ("y", &y.to_string()),
            ("text-anchor", "middle"),
            ("fill", "currentColor"),
            ("stroke", "Canvas"),
            ("stroke-width", "3"),
            ("paint-order", "stroke"),
            ("font-size", "12"),
        ],
    )?
    .set_text_content(Some(&short));
    Ok(())
}

/// Replace the mount's contents with a diagram of a registered graph.
/// Invalid connections return an error before changing the mount.
pub fn draw_graph(mount: &Element, graph: &GraphSnapshot) -> Result<(), JsValue> {
    let layers = layers(graph).map_err(JsValue::from_str)?;
    if graph.blocks.is_empty() {
        mount.set_text_content(Some("The registered graph is empty."));
        return Ok(());
    }
    let document = mount
        .owner_document()
        .ok_or_else(|| JsValue::from_str("Missing graph document"))?;
    let mut row_sizes = vec![0; layers.iter().copied().max().unwrap_or(0) + 1];
    for &layer in &layers {
        row_sizes[layer] += 1;
    }
    let widest = row_sizes.iter().copied().max().unwrap_or(1);
    let mut columns = vec![0; row_sizes.len()];
    let positions: Vec<_> = layers
        .iter()
        .map(|&layer| {
            let offset = (widest - row_sizes[layer]) * COLUMN / 2;
            let x = MARGIN + offset + columns[layer] * COLUMN;
            columns[layer] += 1;
            (x, MARGIN + layer * ROW)
        })
        .collect();
    let right = MARGIN + (widest - 1) * COLUMN + BOX_WIDTH;
    let height = 2 * MARGIN + (row_sizes.len() - 1) * ROW + BOX_HEIGHT + 14;
    let svg = document.create_element_ns(Some(SVG), "svg")?;
    svg.set_attribute("height", &height.to_string())?;
    svg.set_attribute("role", "img")?;
    svg.set_attribute("aria-label", "Server graph topology")?;

    let mut lane = 0;
    let mut pairs = BTreeSet::new();
    for edge in &graph.connections {
        let (sx, sy) = positions[edge.source as usize];
        let (tx, ty) = positions[edge.target as usize];
        let sx = sx + BOX_WIDTH / 2;
        let tx = tx + BOX_WIDTH / 2;
        let start = sy + BOX_HEIGHT;
        let group = svg_element(&document, &svg, "g", &[])?;
        let info = edge.stream_info.as_ref();
        let name = info.map_or("Stream", |info| info.name.as_str());
        let rate = info.and_then(|info| info.sample_rate_hz);
        let stream_type = info.map_or_else(|| "Unknown type".into(), StreamInfo::type_label);
        let text = match rate {
            Some(rate) => format!("{name} · {stream_type} · {rate} Hz"),
            None => format!("{name} · {stream_type}"),
        };
        svg_element(&document, &group, "title", &[])?.set_text_content(Some(&format!(
            "{} → {}: {text}",
            graph.blocks[edge.source as usize], graph.blocks[edge.target as usize]
        )));
        // Route feedback, parallel edges and edges that skip rows around the
        // right side. A short approach above the destination keeps arrows down.
        let (path, lx, ly) = if ty == sy + ROW && pairs.insert((edge.source, edge.target)) {
            let mid = (start + ty) / 2;
            (
                format!("M {sx} {start} C {sx} {mid}, {tx} {mid}, {tx} {ty}"),
                (sx + tx) / 2,
                mid,
            )
        } else {
            lane += 1;
            let x = right + 18 * lane;
            let out = start + 22;
            let input = ty - 10;
            (
                format!("M {sx} {start} V {out} H {x} V {input} H {tx} V {ty}"),
                (sx + x) / 2,
                out + 5,
            )
        };
        svg_element(
            &document,
            &group,
            "path",
            &[("d", &path), ("fill", "none"), ("stroke", "currentColor")],
        )?;
        svg_element(
            &document,
            &group,
            "path",
            &[
                ("d", &format!("M {tx} {ty} l -4 -7 h 8 z")),
                ("fill", "currentColor"),
            ],
        )?;
        label(&document, &group, lx, ly - 14, name, 21)?;
        label(&document, &group, lx, ly, &stream_type, 21)?;
        if let Some(rate) = rate {
            label(&document, &group, lx, ly + 14, &format!("{rate} Hz"), 21)?;
        }
    }

    for (name, (x, y)) in graph.blocks.iter().zip(positions) {
        let group = svg_element(&document, &svg, "g", &[])?;
        svg_element(&document, &group, "title", &[])?.set_text_content(Some(name));
        svg_element(
            &document,
            &group,
            "rect",
            &[
                ("x", &x.to_string()),
                ("y", &y.to_string()),
                ("width", &BOX_WIDTH.to_string()),
                ("height", &BOX_HEIGHT.to_string()),
                ("rx", "6"),
                ("fill", "Canvas"),
                ("stroke", "currentColor"),
            ],
        )?;
        label(&document, &group, x + BOX_WIDTH / 2, y + 26, name, 18)?;
    }

    svg.set_attribute("width", &(right + 18 * lane + MARGIN).to_string())?;
    mount.set_text_content(None);
    mount.append_child(&svg)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_optional_stream_metadata() {
        let graph: GraphSnapshot = serde_json::from_str(
            r#"{"blocks":["Source","Sink"],"connections":[
                {"source":0,"target":1,"stream_info":{"name":"iq","sample_rate_hz":48000,
                    "encoding":{"component_type":1,"layout":2,"byte_order":1}}},
                {"source":0,"target":1}
            ]}"#,
        )
        .unwrap();
        let info = graph.connections[0].stream_info.as_ref().unwrap();
        assert_eq!(info.name, "iq");
        assert_eq!(info.sample_rate_hz, Some(48000.0));
        assert_eq!(info.type_label(), "Complex f32");
        assert!(graph.connections[1].stream_info.is_none());
    }

    #[test]
    fn layers_handle_branching_cycles_and_isolated_blocks() {
        let mut graph = GraphSnapshot {
            blocks: vec!["Block".to_owned(); 5],
            connections: [(0, 1), (0, 2), (1, 3), (2, 3), (3, 0), (3, 3)]
                .into_iter()
                .map(|(source, target)| GraphConnection {
                    source,
                    target,
                    stream_info: None,
                })
                .collect(),
        };
        assert_eq!(layers(&graph), Ok(vec![0, 1, 1, 2, 0]));
        graph.connections[0].target = u64::MAX;
        assert!(layers(&graph).is_err());
    }
}

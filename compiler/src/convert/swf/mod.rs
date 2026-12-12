//! Offline conversion of the static SWF envelopes used by D8/D10 vectorShape
//! XMED and D10 Flash members (tools/director/swf-model.mjs). Static
//! visuals flatten: shapes (solid and gradient fills, line styles, curves),
//! nested sprite timelines, embedded font glyphs and static text. The
//! dynamic surface is recorded, never guessed. Every floating-point
//! expression keeps the reference's evaluation order, so the pixels match.

use std::collections::HashMap;

use serde_json::{Value, json};

use super::js;

pub mod audio;
pub mod filters;
mod helpers;
mod morph;
mod runtime;

type R<T> = Result<T, String>;

mod actions;
mod bits;
mod raster;
mod shapes;
mod text;

use actions::*;
use bits::*;
use raster::*;
use shapes::*;
use text::*;

struct Tag<'a> {
    tag: usize,
    payload: &'a [u8],
}

fn tag_stream(b: &[u8], start: usize) -> R<(Vec<Tag<'_>>, usize)> {
    let mut tags = Vec::new();
    let mut p = start;
    while p < b.len() {
        if p + 2 > b.len() {
            return Err("truncated SWF tag".into());
        }
        let header = u16le(b, p)?;
        let tag = header >> 6;
        p += 2;
        let mut length = header & 63;
        if length == 63 {
            if p + 4 > b.len() {
                return Err("truncated SWF long tag".into());
            }
            length = u32le(b, p)?;
            p += 4;
        }
        if length > b.len() - p {
            return Err("SWF tag exceeds envelope".into());
        }
        tags.push(Tag {
            tag,
            payload: &b[p..p + length],
        });
        p += length;
    }
    Ok((tags, p))
}

fn shape_version(tag: usize) -> Option<u32> {
    match tag {
        2 => Some(1),
        22 => Some(2),
        32 => Some(3),
        83 => Some(4),
        _ => None,
    }
}
const SKIPPED: [usize; 9] = [9, 24, 43, 56, 69, 73, 74, 77, 88];

#[derive(Clone, Debug, PartialEq)]
struct Cxform {
    mult: [f64; 4],
    add: [f64; 4],
}

fn read_color_transform(bits: &mut Bits) -> R<Cxform> {
    let has_add = bits.unsigned(1)? != 0.0;
    let has_mult = bits.unsigned(1)? != 0.0;
    let count = bits.unsigned(4)? as usize;
    let mut mult = [256.0; 4];
    if has_mult {
        for m in &mut mult {
            *m = bits.signed(count)?;
        }
    }
    let mut add = [0.0; 4];
    if has_add {
        for a in &mut add {
            *a = bits.signed(count)?;
        }
    }
    bits.align();
    Ok(Cxform { mult, add })
}

#[derive(Default)]
pub struct Effects {
    pub filters: u32,
    pub applied_filters: u32,
    pub blend_modes: u32,
    pub clip_actions: u32,
}

#[derive(Clone)]
struct Placement {
    id: usize,
    ratio: u16,
    filters: Vec<filters::GradientBevel>,
    matrix: Matrix,
    cxform: Option<Cxform>,
    clip: Option<usize>,
    name: Option<String>,
    placed: Option<usize>,
    generation: u32,
    clip_actions: Vec<u8>,
    blend_mode: u8,
}

fn read_placement(tag: usize, payload: &[u8], depths: &mut Depths, effects: &mut Effects) -> R<()> {
    if tag == 4 {
        if payload.len() < 5 {
            return Err("truncated SWF placement".into());
        }
        let matrix = Bits::new(payload, 4).matrix()?;
        depths.insert(
            u16le(payload, 2)?,
            Placement {
                id: u16le(payload, 0)?,
                ratio: 0,
                filters: Vec::new(),
                matrix,
                cxform: None,
                clip: None,
                name: None,
                placed: None,
                generation: 0,
                clip_actions: Vec::new(),
                blend_mode: 0,
            },
        );
        return Ok(());
    }
    let extended = tag == 70;
    let flags = byte(payload, 0)?;
    let flags2 = if extended { byte(payload, 1)? } else { 0 };
    if extended && flags2 & !3 != 0 {
        return Err("SWF placement extras need explicit conversion".into());
    }
    let mut q = if extended { 4 } else { 3 };
    let depth = u16le(payload, if extended { 2 } else { 1 })?;
    let previous = depths.get(depth).cloned();
    let id = if flags & 2 != 0 {
        Some(u16le(payload, q)?)
    } else {
        previous.as_ref().map(|p| p.id)
    };
    q += if flags & 2 != 0 { 2 } else { 0 };
    let mut matrix = previous.as_ref().map(|p| p.matrix);
    let (mut cxform, mut clip, mut name) = (None, None, None);
    if flags & 4 != 0 {
        let mut m = Bits::new(payload, q);
        matrix = Some(m.matrix()?);
        q = m.align();
    }
    if flags & 8 != 0 {
        let mut m = Bits::new(payload, q);
        cxform = Some(read_color_transform(&mut m)?);
        q = m.align();
    }
    let ratio = if flags & 16 != 0 {
        let value = u16le(payload, q)? as u16;
        q += 2;
        value
    } else {
        previous.as_ref().map_or(0, |p| p.ratio)
    };
    if flags & 32 != 0 {
        let end = index_of(payload, 0, q).ok_or("SWF placement extras need explicit conversion")?;
        name = Some(js::latin1(&payload[q..end]));
        q = end + 1;
    }
    if flags & 64 != 0 {
        clip = Some(u16le(payload, q)?);
        q += 2;
    }
    let filters = if flags2 & 1 != 0 {
        let filters = filters::read_list(payload, &mut q)?;
        effects.applied_filters += filters.len() as u32;
        filters
    } else {
        previous
            .as_ref()
            .map_or_else(Vec::new, |p| p.filters.clone())
    };
    let blend_mode = if flags2 & 2 != 0 {
        effects.blend_modes += 1;
        let mode = byte(payload, q)?;
        q += 1;
        mode
    } else {
        previous.as_ref().map_or(0, |p| p.blend_mode)
    };
    let clip_actions = if flags & 128 != 0 {
        effects.clip_actions += 1;
        let bytes = payload[q..].to_vec();
        q = payload.len();
        bytes
    } else {
        previous
            .as_ref()
            .map_or_else(Vec::new, |p| p.clip_actions.clone())
    };
    if q != payload.len() {
        return Err("SWF placement extras need explicit conversion".into());
    }
    let valid = id.is_some_and(|i| i != 0)
        && matrix.is_some()
        && !((flags & 1 == 0) && previous.is_some())
        && !((flags & 1 != 0) && previous.is_none());
    if !valid {
        return Err("invalid SWF placement sequence".into());
    }
    let id = id.unwrap();
    let restarted = flags & 2 != 0 && previous.as_ref().is_none_or(|p| p.id != id);
    depths.insert(
        depth,
        Placement {
            id,
            ratio,
            filters,
            matrix: matrix.unwrap(),
            cxform: if flags & 8 != 0 {
                cxform
            } else {
                previous.as_ref().and_then(|p| p.cxform.clone())
            },
            clip: if flags & 64 != 0 {
                clip
            } else {
                previous.as_ref().and_then(|p| p.clip)
            },
            name: if flags & 32 != 0 {
                name
            } else {
                previous.as_ref().and_then(|p| p.name.clone())
            },
            placed: if restarted {
                None
            } else {
                previous.as_ref().and_then(|p| p.placed)
            },
            generation: if restarted {
                0
            } else {
                previous.as_ref().map_or(0, |p| p.generation)
            },
            clip_actions,
            blend_mode,
        },
    );
    Ok(())
}

/// A depth table with JS Map semantics: re-setting a depth keeps its
/// position, deleting and re-adding moves it to the end.
#[derive(Clone, Default)]
struct Depths(Vec<(usize, Placement)>, u32);

impl Depths {
    fn get(&self, depth: usize) -> Option<&Placement> {
        self.0.iter().find(|e| e.0 == depth).map(|e| &e.1)
    }
    fn get_mut(&mut self, depth: usize) -> Option<&mut Placement> {
        self.0.iter_mut().find(|e| e.0 == depth).map(|e| &mut e.1)
    }
    fn insert(&mut self, depth: usize, mut value: Placement) {
        if value.generation == 0 {
            self.1 += 1;
            value.generation = self.1;
        }
        match self.get_mut(depth) {
            Some(slot) => *slot = value,
            None => self.0.push((depth, value)),
        }
    }
    fn remove(&mut self, depth: usize) -> bool {
        let before = self.0.len();
        self.0.retain(|e| e.0 != depth);
        self.0.len() != before
    }
    fn sorted(&self) -> Vec<(usize, Placement)> {
        let mut list = self.0.clone();
        list.sort_by_key(|e| e.0);
        list
    }
}

struct Sprite {
    frames: Vec<Depths>,
    hold: Option<usize>,
    evidence: Vec<(usize, Vec<String>)>,
    random_start: u8,
}

#[derive(Default)]
struct Dictionary {
    shapes: HashMap<usize, Shape>,
    morphs: HashMap<usize, morph::Morph>,
    sprites: HashMap<usize, Sprite>,
    fonts: HashMap<usize, Font>,
    texts: HashMap<usize, Text>,
    fields: HashMap<usize, Field>,
    bitmaps: HashMap<usize, std::rc::Rc<Bitmap>>,
    videos: HashMap<usize, Video>,
}

struct Video {
    width: usize,
    height: usize,
    count: usize,
    decoder: super::vp6::Decoder,
    frames: Vec<std::rc::Rc<Bitmap>>,
}
impl Video {
    fn new(b: &[u8]) -> R<(usize, Self)> {
        if b.len() != 10 {
            return Err("invalid SWF video definition length".into());
        }
        let id = u16le(b, 0)?;
        let count = u16le(b, 2)?;
        let width = u16le(b, 4)?;
        let height = u16le(b, 6)?;
        if b[8] & 0xf0 != 0 || b[8] >> 1 > 5 || count == 0 || count > 4096 {
            return Err("invalid SWF video descriptor".into());
        }
        if b[9] != 4 {
            return Err(format!("unsupported SWF video codec {}", b[9]));
        }
        if width
            .checked_mul(height)
            .and_then(|n| n.checked_mul(count * 4))
            .is_none_or(|n| n > 256 * 1024 * 1024)
        {
            return Err("SWF video frames exceed import budget".into());
        }
        Ok((
            id,
            Self {
                width,
                height,
                count,
                decoder: super::vp6::Decoder::new(width, height)?,
                frames: Vec::new(),
            },
        ))
    }
    fn packet(&mut self, b: &[u8]) -> R<()> {
        let index = u16le(b, 2)?;
        if index != self.frames.len() || index >= self.count {
            return Err("SWF video packets are missing, repeated or unordered".into());
        }
        let frame = self
            .decoder
            .decode(b.get(4..).ok_or("truncated SWF video packet")?)?;
        self.frames.push(std::rc::Rc::new(Bitmap {
            width: self.width,
            height: self.height,
            rgba: frame.rgba(),
        }));
        Ok(())
    }
    fn shape(&self, frame: usize) -> R<Shape> {
        let bitmap = self
            .frames
            .get(frame)
            .ok_or("SWF video placement references absent frame")?
            .clone();
        let w = self.width as f64 * 20.0;
        let h = self.height as f64 * 20.0;
        let points = [(0.0, 0.0), (w, 0.0), (w, h), (0.0, h), (0.0, 0.0)];
        let edges = points
            .windows(2)
            .map(|p| Edge {
                x0: p[0].0,
                y0: p[0].1,
                x1: p[1].0,
                y1: p[1].1,
                f0: 0,
                f1: 1,
                ln: 0,
            })
            .collect();
        Ok(Shape {
            fills: vec![Fill::Bitmap(BitmapFill {
                bitmap: Some(bitmap),
                matrix: Matrix {
                    a: 20.0,
                    b: 0.0,
                    c: 0.0,
                    d: 20.0,
                    tx: 0.0,
                    ty: 0.0,
                },
                clipped: true,
            })],
            lines: Vec::new(),
            edges,
        })
    }
}

impl Dictionary {
    fn has(&self, id: usize) -> bool {
        self.videos.contains_key(&id)
            || self.bitmaps.contains_key(&id)
            || self.shapes.contains_key(&id)
            || self.morphs.contains_key(&id)
            || self.sprites.contains_key(&id)
            || self.fonts.contains_key(&id)
            || self.texts.contains_key(&id)
            || self.fields.contains_key(&id)
    }
}

fn parse_sprite(
    payload: &[u8],
    dictionary: &Dictionary,
    effects: &mut Effects,
) -> R<(usize, Sprite)> {
    let id = u16le(payload, 0)?;
    let declared = u16le(payload, 2)?;
    let (tags, _) = tag_stream(payload, 4)?;
    let mut depths = Depths::default();
    let mut frames = Vec::new();
    let mut hold = None;
    let mut playing = None;
    let mut evidence = Vec::new();
    let mut random_start = 0;
    for Tag { tag, payload: body } in tags {
        if tag == 4 || tag == 26 || tag == 70 {
            read_placement(tag, body, &mut depths, effects)?;
        } else if tag == 5 || tag == 28 {
            let depth = u16le(body, if tag == 5 { 2 } else { 0 })?;
            if !depths.remove(depth) {
                return Err("SWF removal references empty depth".into());
            }
        } else if tag == 1 {
            for (_, entry) in &mut depths.0 {
                if entry.placed.is_none() {
                    entry.placed = Some(frames.len());
                }
            }
            if playing == Some(false) && hold.is_none() {
                hold = Some(frames.len());
            }
            playing = None;
            frames.push(depths.clone());
            if frames.len() > 4096 {
                return Err("SWF sprite frame bound".into());
            }
        } else if tag == 12 {
            if let Some(variants) = helpers::random_initial_phase(body) {
                if !frames.is_empty() || random_start != 0 || variants as usize != declared {
                    return Err("SWF random initial phase requires one first-frame initializer over the full child timeline".into());
                }
                random_start = variants;
                continue;
            }
            let (ops, _, _, _) = parse_actions(body)?;
            // Ordered, unconditional timeline controls. A later action on
            // the same frame can resume it; actions on unreachable frames
            // cannot advance a stopped playhead.
            if ops
                .iter()
                .all(|op| matches!(op.as_str(), "0x88" | "0x6" | "0x7"))
            {
                for op in &ops {
                    match op.as_str() {
                        "0x6" => playing = Some(true),
                        "0x7" => playing = Some(false),
                        _ => {}
                    }
                }
            } else {
                evidence.push((frames.len() + 1, ops));
            }
        } else if SKIPPED.contains(&tag) {
        } else if tag != 0 {
            return Err(format!("unsupported SWF sprite tag {tag}"));
        }
        if dictionary.sprites.contains_key(&id) || shape_version(tag).is_some() || tag == 39 {
            return Err("nested SWF sprite definitions need explicit conversion".into());
        }
    }
    if frames.len() != declared || frames.is_empty() {
        return Err("SWF sprite frame count disagrees".into());
    }
    if random_start != 0
        && (hold.is_some()
            || !evidence.is_empty()
            || frames.iter().any(|frame| {
                frame
                    .0
                    .iter()
                    .any(|(_, p)| dictionary.sprites.contains_key(&p.id))
            }))
    {
        return Err("SWF random initial phase with additional child timelines or actions requires explicit conversion".into());
    }
    Ok((
        id,
        Sprite {
            frames,
            hold,
            evidence,
            random_start,
        },
    ))
}

pub struct Timeline {
    pub width: usize,
    pub height: usize,
    pub rate: f64,
    pub frames: Vec<Vec<u8>>,
    pub variant_count: u8,
    pub audio: Option<audio::Audio>,
    pub labels: Vec<Value>,
    pub stop_frames: Vec<Value>,
    pub effects: Effects,
    pub ignored_actions: Vec<Value>,
    pub fields: Vec<Value>,
    pub named_children: Vec<Value>,
    pub helpers: Vec<Value>,
    pub host_fullscreen: bool,
    pub layers: Vec<Value>,
    counts: (usize, usize, usize),
}

struct Renderer<'a> {
    geometric_mask: bool,
    dictionary: &'a Dictionary,
    canvas: Canvas,
    variant: usize,
}

impl Renderer<'_> {
    fn render_mask_entry(
        &self,
        rgba: &mut [u8],
        entry: &mut Placement,
        frame: usize,
        nested: bool,
    ) -> R<()> {
        let renderer = Renderer {
            dictionary: self.dictionary,
            canvas: self.canvas,
            variant: self.variant,
            geometric_mask: true,
        };
        renderer.render_entry(rgba, entry, frame, &None, &[], nested)
    }
    fn paint(
        &self,
        rgba: &mut [u8],
        shape: &Shape,
        matrix: &Matrix,
        color: &Option<Cxform>,
        stencils: Option<&[Vec<u8>]>,
    ) -> R<()> {
        if self.geometric_mask {
            let shape = Shape {
                fills: vec![Fill::Color([255.0; 4]); shape.fills.len()],
                lines: Vec::new(),
                edges: shape
                    .edges
                    .iter()
                    .map(|edge| Edge { ln: 0, ..*edge })
                    .collect(),
            };
            paint_shape(rgba, &self.canvas, &shape, matrix, &None, stencils)
        } else {
            paint_shape(rgba, &self.canvas, shape, matrix, color, stencils)
        }
    }
    fn filtered_live_text(
        &self,
        entry: &Placement,
        nested: bool,
        visiting: &mut Vec<usize>,
    ) -> bool {
        if self.dictionary.fields.get(&entry.id).is_some_and(|field| {
            !field.variable.is_empty()
                || (entry.name.as_ref().is_some_and(|name| !name.is_empty()) && !nested)
        }) {
            return true;
        }
        if visiting.contains(&entry.id) {
            return false;
        }
        visiting.push(entry.id);
        let result = self
            .dictionary
            .sprites
            .get(&entry.id)
            .is_some_and(|sprite| {
                sprite.frames.iter().any(|frame| {
                    frame
                        .sorted()
                        .iter()
                        .any(|(_, child)| self.filtered_live_text(child, true, visiting))
                })
            });
        visiting.pop();
        result
    }
    fn render_list(
        &self,
        rgba: &mut [u8],
        list: &mut [(usize, Placement)],
        frame: usize,
        cxform: &Option<Cxform>,
        stencils: &[Vec<u8>],
        nested: bool,
    ) -> R<()> {
        let mut clips: Vec<(usize, Vec<u8>)> = Vec::new();
        for (depth, entry) in list.iter_mut() {
            clips.retain(|(until, _)| *until >= *depth);
            if let Some(until) = entry.clip {
                let mut scratch = vec![0u8; self.canvas.width * self.canvas.height * 4];
                let mut copy = entry.clone();
                copy.clip = None;
                self.render_mask_entry(&mut scratch, &mut copy, frame, nested)?;
                let stencil: Vec<u8> = scratch.chunks(4).map(|p| u8::from(p[3] > 0)).collect();
                clips.push((until, stencil));
                continue;
            }
            let mut active: Vec<Vec<u8>> = stencils.to_vec();
            active.extend(clips.iter().map(|c| c.1.clone()));
            self.render_entry(rgba, entry, frame, cxform, &active, nested)?;
        }
        Ok(())
    }

    fn render_entry(
        &self,
        rgba: &mut [u8],
        entry: &mut Placement,
        frame: usize,
        cxform: &Option<Cxform>,
        stencils: &[Vec<u8>],
        nested: bool,
    ) -> R<()> {
        let d = self.dictionary;
        if !self.geometric_mask && entry.filters.iter().any(|filter| !filter.identity()) {
            if self.filtered_live_text(entry, nested, &mut Vec::new()) {
                return Err("SWF filtered live text needs runtime filtering".into());
            }
            let (pad_x, pad_y) = entry
                .filters
                .iter()
                .map(filters::GradientBevel::padding)
                .fold((0usize, 0usize), |(x, y), (dx, dy)| (x + dx, y + dy));
            let width = self.canvas.width + pad_x * 2;
            let height = self.canvas.height + pad_y * 2;
            if width
                .checked_mul(height)
                .is_none_or(|n| n > 16 * 1024 * 1024)
            {
                return Err("SWF filter scratch surface exceeds bound".into());
            }
            let renderer = Renderer {
                geometric_mask: self.geometric_mask,
                dictionary: d,
                canvas: Canvas {
                    width,
                    height,
                    origin_x: self.canvas.origin_x - pad_x as f64 * 20.0,
                    origin_y: self.canvas.origin_y - pad_y as f64 * 20.0,
                },
                variant: self.variant,
            };
            let mut isolated = vec![0; width * height * 4];
            let mut plain = entry.clone();
            plain.filters.clear();
            renderer.render_entry(&mut isolated, &mut plain, frame, cxform, &[], nested)?;
            entry.placed = plain.placed;
            for filter in &entry.filters {
                filters::apply(filter, width, height, &mut isolated)?;
            }
            for y in 0..self.canvas.height {
                for x in 0..self.canvas.width {
                    let index = y * self.canvas.width + x;
                    if stencils.iter().any(|stencil| stencil[index] == 0) {
                        continue;
                    }
                    let at = ((y + pad_y) * width + x + pad_x) * 4;
                    let pixel = &isolated[at..at + 4];
                    blend(
                        rgba,
                        index * 4,
                        [
                            pixel[0] as f64,
                            pixel[1] as f64,
                            pixel[2] as f64,
                            pixel[3] as f64,
                        ],
                    );
                }
            }
            return Ok(());
        }
        let combined = if self.geometric_mask {
            None
        } else {
            compose(cxform, &entry.cxform)
        };
        let stencils = if stencils.is_empty() {
            None
        } else {
            Some(stencils)
        };
        if let Some(shape) = d.shapes.get(&entry.id) {
            return self.paint(rgba, shape, &entry.matrix, &combined, stencils);
        }
        if let Some(video) = d.videos.get(&entry.id) {
            return self.paint(
                rgba,
                &video.shape(entry.ratio as usize)?,
                &entry.matrix,
                &combined,
                stencils,
            );
        }
        if let Some(morph) = d.morphs.get(&entry.id) {
            return self.paint(
                rgba,
                &morph.at(entry.ratio)?,
                &entry.matrix,
                &combined,
                stencils,
            );
        }
        if let Some(text) = d.texts.get(&entry.id) {
            for record in &text.records {
                let font = record
                    .font
                    .and_then(|f| d.fonts.get(&f))
                    .ok_or("SWF text references absent font")?;
                let scale = record.height / font.em;
                for &(index, x, y) in &record.glyphs {
                    let glyph = font
                        .glyphs
                        .get(index)
                        .ok_or("SWF text references absent glyph")?;
                    let m = multiply(
                        &entry.matrix,
                        &multiply(
                            &text.matrix,
                            &Matrix {
                                a: scale,
                                b: 0.0,
                                c: 0.0,
                                d: scale,
                                tx: x,
                                ty: y,
                            },
                        ),
                    );
                    let shape = Shape {
                        fills: vec![Fill::Color(record.color)],
                        lines: Vec::new(),
                        edges: glyph.edges.clone(),
                    };
                    self.paint(rgba, &shape, &m, &combined, stencils)?;
                }
            }
            return Ok(());
        }
        if let Some(field) = d.fields.get(&entry.id) {
            if self.geometric_mask && !field.embed_fonts {
                return Ok(());
            }
            if !field.variable.is_empty()
                || (entry.name.as_ref().is_some_and(|n| !n.is_empty()) && !nested)
                || field.text.is_empty()
            {
                return Ok(());
            }
            let (text, attributes) = if field.html {
                parse_field_html(&field.text)?
            } else {
                (field.text.clone(), HashMap::new())
            };
            let font = field
                .font
                .and_then(|f| d.fonts.get(&f))
                .ok_or("SWF field references absent font")?;
            let align = match attributes.get("align").map(String::as_str) {
                Some("left") => 0.0,
                Some("right") => 1.0,
                Some("center") => 2.0,
                _ => field.align,
            };
            let color = match attributes.get("color").filter(|v| !v.is_empty()) {
                Some(value) => {
                    let mut parts: Vec<f64> = Vec::new();
                    let bytes = value.as_bytes();
                    let mut i = 0;
                    while i + 1 < bytes.len() {
                        if bytes[i].is_ascii_hexdigit() && bytes[i + 1].is_ascii_hexdigit() {
                            parts.push(u8::from_str_radix(&value[i..i + 2], 16).unwrap() as f64);
                            i += 2;
                        } else {
                            i += 1;
                        }
                    }
                    parts.push(255.0);
                    parts.truncate(4);
                    let mut c = [0.0; 4];
                    for (k, v) in parts.iter().enumerate() {
                        c[k] = *v;
                    }
                    if parts.len() < 4 {
                        c[parts.len()..].fill(f64::NAN);
                    }
                    c
                }
                None => field.color,
            };
            let size = match attributes.get("size").filter(|v| !v.is_empty()) {
                Some(s) => parse_int(s) * 20.0,
                None => field.font_height,
            };
            let mut laid = field.clone();
            laid.align = align;
            laid.font_height = size;
            for (index, x, y) in layout_field(&laid, font, &text)? {
                let scale = size / font.em;
                let glyph = index
                    .and_then(|i| font.glyphs.get(i))
                    .ok_or("SWF field glyph unavailable")?;
                let m = multiply(
                    &entry.matrix,
                    &Matrix {
                        a: scale,
                        b: 0.0,
                        c: 0.0,
                        d: scale,
                        tx: x,
                        ty: y,
                    },
                );
                let shape = Shape {
                    fills: vec![Fill::Color(color)],
                    lines: Vec::new(),
                    edges: glyph.edges.clone(),
                };
                self.paint(rgba, &shape, &m, &combined, stencils)?;
            }
            return Ok(());
        }
        if let Some(sprite) = d.sprites.get(&entry.id) {
            if entry.placed.is_none() {
                entry.placed = Some(frame);
            }
            if sprite.random_start != 0 && nested {
                return Err(
                    "nested SWF random initial phase requires an independent instance clock".into(),
                );
            }
            let elapsed = frame - entry.placed.unwrap()
                + if sprite.random_start != 0 {
                    self.variant
                } else {
                    0
                };
            let (local, cycle) = match sprite.hold {
                Some(hold) if elapsed >= hold => (hold, 0),
                _ => (
                    elapsed % sprite.frames.len(),
                    elapsed / sprite.frames.len() * sprite.frames.len(),
                ),
            };
            let mut list: Vec<(usize, Placement)> = sprite.frames[local]
                .sorted()
                .into_iter()
                .map(|(depth, inner)| {
                    let mut child = inner.clone();
                    child.matrix = multiply(&entry.matrix, &inner.matrix);
                    child.placed = Some(cycle + inner.placed.unwrap_or(0));
                    (depth, child)
                })
                .collect();
            // Stopping this playhead does not stop the timelines of its
            // children. Their clocks retain their own placement origins.
            return self.render_list(
                rgba,
                &mut list,
                elapsed,
                &combined,
                stencils.unwrap_or(&[]),
                true,
            );
        }
        Err("SWF placement references absent character".into())
    }
}

type FrameSink<'a> = dyn FnMut(usize, usize, &[u8]) -> R<()> + 'a;

/// One root depth's cropped pixels. Translation is independent of the crop,
/// so moving an object exposes what was behind its original placement.
pub struct RasterLayer {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}
type LayerSink<'a> = dyn FnMut(&RasterLayer) -> R<String> + 'a;

fn timeline(
    b: &[u8],
    mut sink: Option<&mut FrameSink<'_>>,
    mut layer_sink: Option<&mut LayerSink<'_>>,
) -> R<Timeline> {
    if b.len() < 8 || &b[..3] != b"FWS" || u32le(b, 4)? != b.len() {
        return Err("unsupported static SWF envelope".into());
    }
    let utf8 = b[3] >= 6;
    let mut bits = Bits::new(b, 8);
    let bounds = bits.rect()?;
    let p = bits.align();
    if p + 4 > b.len() {
        return Err("truncated SWF header".into());
    }
    let rate = u16le(b, p)? as f64 / 256.0;
    let declared_frames = u16le(b, p + 2)?;
    if declared_frames == 0 || declared_frames > 4096 {
        return Err("SWF frame count exceeds conversion bounds".into());
    }
    let width = (bounds[1] - bounds[0]) / 20.0;
    let height = (bounds[3] - bounds[2]) / 20.0;
    let empty_stage = width == 0.0 && height == 0.0;
    if width.fract() != 0.0
        || height.fract() != 0.0
        || (!empty_stage && (width < 1.0 || height < 1.0))
        || width > 2048.0
        || height > 2048.0
    {
        return Err("unsupported SWF stage bounds".into());
    }
    let (tags, end) = tag_stream(b, p + 4)?;
    if end != b.len()
        || !tags
            .last()
            .is_some_and(|t| t.tag == 0 && t.payload.is_empty())
    {
        return Err("unterminated SWF timeline".into());
    }
    // The raster representation of an authored empty vector is a single
    // transparent pixel. Validate its display list below before accepting it.
    let (width, height) = ((width as usize).max(1), (height as usize).max(1));
    // Keep every depth if any root placement is named, including placements
    // before its first appearance and unnamed foreground/background objects.
    let separate_layers = layer_sink.is_some()
        && tags
            .iter()
            .any(|t| matches!(t.tag, 26 | 70) && t.payload.first().is_some_and(|f| f & 32 != 0));
    let mut dictionary = Dictionary::default();
    let mut depths = Depths::default();
    let mut frames = Vec::new();
    let mut frame_count = 0;
    let mut variant_count = 1u8;
    let mut random_identity = None;
    let mut labels = Vec::new();
    let mut stop_frames = Vec::new();
    let mut evidence: Vec<Value> = Vec::new();
    let mut field_placements: Vec<(usize, usize, Matrix, Option<String>, usize)> = Vec::new();
    let mut named: Vec<Value> = Vec::new();
    let mut helpers = Vec::new();
    let mut host_fullscreen = false;
    let mut layers = Vec::new();
    let mut effects = Effects::default();
    let mut jpeg_tables: Option<&[u8]> = None;
    let mut audio_stream = None;
    let define = |dictionary: &Dictionary, id: usize| -> R<()> {
        if dictionary.has(id) {
            Err("duplicate SWF character".into())
        } else {
            Ok(())
        }
    };
    for Tag { tag, payload } in &tags {
        let (tag, payload) = (*tag, *payload);
        if let Some(version) = shape_version(tag) {
            let (id, shape) = parse_shape(payload, version, &dictionary.bitmaps)?;
            define(&dictionary, id)?;
            dictionary.shapes.insert(id, shape);
        } else if tag == 46 {
            let (id, morph) = morph::parse(payload, &dictionary.bitmaps)?;
            define(&dictionary, id)?;
            dictionary.morphs.insert(id, morph);
        } else if tag == 8 {
            jpeg_tables = Some(payload);
        } else if matches!(tag, 6 | 21 | 35 | 20 | 36) {
            let id = u16le(payload, 0)?;
            define(&dictionary, id)?;
            let bitmap = parse_bitmap(tag, payload, jpeg_tables)?;
            dictionary.bitmaps.insert(id, std::rc::Rc::new(bitmap));
        } else if tag == 39 {
            let (id, sprite) = parse_sprite(payload, &dictionary, &mut effects)?;
            define(&dictionary, id)?;
            dictionary.sprites.insert(id, sprite);
        } else if tag == 10 || tag == 48 || tag == 75 {
            let (id, font) = parse_font(payload, tag)?;
            define(&dictionary, id)?;
            dictionary.fonts.insert(id, font);
        } else if tag == 13 {
            let font_id = u16le(payload, 0)?;
            let font = dictionary
                .fonts
                .get_mut(&font_id)
                .filter(|f| f.codes.is_none())
                .ok_or("SWF font info without its font")?;
            let name_length = byte(payload, 2)? as usize;
            let wide = byte(payload, 3 + name_length)? & 1 != 0;
            let mut codes = Vec::new();
            let mut q = 4 + name_length;
            while q < payload.len() {
                codes.push(if wide {
                    u16le(payload, q)?
                } else {
                    payload[q] as usize
                });
                q += if wide { 2 } else { 1 };
            }
            font.codes = Some(codes);
        } else if tag == 11 || tag == 33 {
            let (id, text) = parse_define_text(payload, if tag == 33 { 2 } else { 1 })?;
            define(&dictionary, id)?;
            dictionary.texts.insert(id, text);
        } else if tag == 37 {
            let (id, field) = parse_edit_text(payload, utf8)?;
            define(&dictionary, id)?;
            dictionary.fields.insert(id, field);
        } else if tag == 60 {
            let (id, video) = Video::new(payload)?;
            define(&dictionary, id)?;
            dictionary.videos.insert(id, video);
        } else if tag == 61 {
            dictionary
                .videos
                .get_mut(&u16le(payload, 0)?)
                .ok_or("SWF video packet without definition")?
                .packet(payload)?;
        } else if tag == 18 || tag == 45 {
            if audio_stream.is_some() {
                return Err("multiple SWF sound stream headers require explicit conversion".into());
            }
            audio_stream = Some(audio::Stream::new(payload)?);
        } else if tag == 19 {
            audio_stream
                .as_mut()
                .ok_or("SWF sound block without header")?
                .block(frame_count, payload)?;
        } else if tag == 4 || tag == 26 || tag == 70 {
            read_placement(tag, payload, &mut depths, &mut effects)?;
        } else if tag == 5 || tag == 28 {
            let depth = u16le(payload, if tag == 5 { 2 } else { 0 })?;
            if !depths.remove(depth) {
                return Err("SWF removal references empty depth".into());
            }
        } else if tag == 12 || tag == 59 {
            let (ops, stop, functions, fullscreen) = parse_actions(payload)?;
            helpers.extend(functions);
            host_fullscreen |= fullscreen;
            if stop {
                stop_frames.push(json!(frame_count + 1));
            }
            if ops.iter().any(|op| {
                !matches!(
                    op.as_str(),
                    "0x88" | "0x7" | "ConvertedFunction" | "HostFullscreen"
                )
            }) {
                evidence.push(json!({"frame": frame_count + 1, "ops": ops}));
            }
        } else if tag == 43 {
            labels.push(json!({"frame": frame_count + 1, "name": js::latin1(payload).trim_end_matches('\0')}));
        } else if tag == 1 || (tag == 0 && b[3] == 1 && frame_count + 1 == declared_frames
            && tags.iter().rposition(|t| t.tag == 1).is_some_and(|i|
                i + 2 < tags.len() && tags[i + 1..tags.len() - 1].iter().all(|t| t.tag == 9))) {
            // Flash 1 publications can terminate their final declared frame
            // at End, after only background-colour tags. Keep that final
            // display-list pose; do not relax counts for truncated timelines.
            if !payload.is_empty() {
                return Err("unsupported SWF frame payload".into());
            }
            if frame_count >= declared_frames {
                return Err("SWF timeline frame count disagrees: more frames than declared".into());
            }
            let random: Vec<_> = dictionary
                .sprites
                .iter()
                .filter(|(_, s)| s.random_start != 0)
                .collect();
            if !random.is_empty() {
                if random.len() != 1 || !dictionary.fields.is_empty() {
                    return Err("SWF random initial phase requires one stable root child without live fields".into());
                }
                let (&id, sprite) = random[0];
                let placements: Vec<_> = depths.0.iter().filter(|(_, p)| p.id == id).collect();
                if placements.len() != 1 || placements[0].1.placed.unwrap_or(frame_count) != 0 {
                    return Err("SWF random initial phase child is removed, replaced or starts after the root".into());
                }
                let identity = (id, placements[0].0);
                if frame_count == 0 {
                    random_identity = Some(identity);
                    variant_count = sprite.random_start;
                }
                if random_identity != Some(identity) {
                    return Err(
                        "SWF random initial phase child identity changes across root frames".into(),
                    );
                }
            } else if random_identity.is_some() {
                return Err("SWF random initial phase child is absent".into());
            }
            if sink.is_none()
                && (frame_count + 1) * variant_count as usize * width * height * 4
                    > 256 * 1024 * 1024
            {
                return Err(
                    "SWF collected frames exceed memory bound; use streamed conversion".into(),
                );
            }
            for variant in 0..variant_count as usize {
                let mut rgba = vec![0u8; width * height * 4];
                let renderer = Renderer {
                    geometric_mask: false,
                    dictionary: &dictionary,
                    canvas: Canvas {
                        width,
                        height,
                        origin_x: bounds[0],
                        origin_y: bounds[2],
                    },
                    variant,
                };
                let mut list = depths.sorted();
                renderer.render_list(&mut rgba, &mut list, frame_count, &None, &[], false)?;
                if empty_stage
                    && (rgba.chunks_exact(4).any(|p| p[3] != 0) || !dictionary.fields.is_empty())
                {
                    return Err("zero-area SWF stage contains visual or live text content".into());
                }
                if separate_layers {
                    let mut frame_layers = Vec::new();
                    let mut clips: Vec<(usize, Placement)> = Vec::new();
                    for (depth, entry) in &list {
                        clips.retain(|(until, _)| *until >= *depth);
                        if let Some(until) = entry.clip {
                            clips.push((until, entry.clone()));
                            continue;
                        }
                        if *depth == 0 || *depth >= 1000 {
                            return Err("Flash layer depth exceeds runtime profile".into());
                        }
                        let name = entry.name.as_deref().unwrap_or("");
                        let origin_x = ((entry.matrix.tx - bounds[0]) / 20.0 * 65536.0).round();
                        let origin_y = ((entry.matrix.ty - bounds[2]) / 20.0 * 65536.0).round();
                        if [origin_x, origin_y]
                            .iter()
                            .any(|&v| !v.is_finite() || v < i32::MIN as f64 || v > i32::MAX as f64)
                        {
                            return Err("Flash object origin exceeds fixed-point geometry".into());
                        }
                        let dynamic = dictionary
                            .fields
                            .get(&entry.id)
                            .filter(|f| !f.variable.is_empty() || !name.is_empty());
                        if let Some(field) = dynamic {
                            if !clips.is_empty() {
                                return Err(format!(
                                    "clipped live Flash text requires explicit conversion: field {name:?}, {} clips",
                                    clips.len()
                                ));
                            }
                            let x =
                                ((entry.matrix.tx + field.bounds[0] - bounds[0]) / 20.0).floor();
                            let y =
                                ((entry.matrix.ty + field.bounds[2] - bounds[2]) / 20.0).floor();
                            let w = ((field.bounds[1] - field.bounds[0]) / 20.0).ceil().max(1.0);
                            let h = ((field.bounds[3] - field.bounds[2]) / 20.0).ceil().max(1.0);
                            let field_name = if name.is_empty() {
                                format!("@field_{depth}")
                            } else {
                                name.to_string()
                            };
                            frame_layers.push(json!({"channel": depth, "name": field_name, "x": x as i64, "y": y as i64,
                            "width": w as usize, "height": h as usize, "originX": origin_x as i32, "originY": origin_y as i32,
                            "affine": true, "matrix": [js::num(entry.matrix.a), js::num(entry.matrix.b),
                                js::num(entry.matrix.c), js::num(entry.matrix.d),
                                js::num((entry.matrix.tx - bounds[0]) / 20.0), js::num((entry.matrix.ty - bounds[2]) / 20.0)]}));
                        } else {
                            let mut pixels = vec![0u8; width * height * 4];
                            let mut isolated: Vec<(usize, Placement)> = clips
                                .iter()
                                .enumerate()
                                .map(|(i, (_, p))| (i, p.clone()))
                                .collect();
                            isolated.push((*depth, entry.clone()));
                            renderer.render_list(
                                &mut pixels,
                                &mut isolated,
                                frame_count,
                                &None,
                                &[],
                                false,
                            )?;
                            let (mut left, mut top, mut right, mut bottom) = (width, height, 0, 0);
                            for (i, p) in pixels.chunks_exact(4).enumerate() {
                                if p[3] != 0 {
                                    left = left.min(i % width);
                                    top = top.min(i / width);
                                    right = right.max(i % width + 1);
                                    bottom = bottom.max(i / width + 1);
                                }
                            }
                            if right == 0 {
                                if name.is_empty() {
                                    continue;
                                }
                                left = 0;
                                top = 0;
                                right = 1;
                                bottom = 1;
                            }
                            let mut cropped =
                                Vec::with_capacity((right - left) * (bottom - top) * 4);
                            for y in top..bottom {
                                cropped.extend_from_slice(
                                    &pixels[(y * width + left) * 4..(y * width + right) * 4],
                                );
                            }
                            let plane = RasterLayer {
                                width: right - left,
                                height: bottom - top,
                                rgba: cropped,
                            };
                            let asset = layer_sink.as_deref_mut().unwrap()(&plane)?;
                            frame_layers.push(
                                json!({"channel": depth, "name": name, "asset": asset,
                            "x": left, "y": top, "width": plane.width, "height": plane.height,
                            "originX": origin_x as i32, "originY": origin_y as i32}),
                            );
                        }
                    }
                    layers.push(json!(frame_layers));
                }
                // Sprite first-placement frames persist on the live depth table.
                for (depth, placement) in list {
                    if let Some(live) = depths.get_mut(depth) {
                        live.placed = placement.placed;
                    }
                }
                for (depth, entry) in &depths.0 {
                    let depth = *depth;
                    if !dictionary.fields.contains_key(&entry.id) {
                        if let Some(name) = entry.name.as_ref().filter(|n| !n.is_empty()) {
                            if !named.iter().any(|c| c["name"] == name.as_str()) {
                                named.push(json!({"name": name, "depth": depth,
                                "kind": if dictionary.sprites.contains_key(&entry.id) { "sprite" } else { "shape" }}));
                            }
                        }
                        continue;
                    }
                    if !field_placements
                        .iter()
                        .any(|f| f.0 == depth && f.1 == entry.id)
                    {
                        field_placements.push((
                            depth,
                            entry.id,
                            entry.matrix,
                            entry.name.clone(),
                            frame_count + 1,
                        ));
                    }
                }
                if let Some(write) = sink.as_deref_mut() {
                    write(width, height, &rgba)?;
                } else {
                    frames.push(rgba);
                }
            } // Frame-major root poses and phase variants, including live layers.
            frame_count += 1;
        } else if SKIPPED.contains(&tag) {
        } else if tag != 0 {
            return Err(format!("unsupported static SWF tag {tag}"));
        }
    }
    if frame_count == 0 || frame_count != declared_frames {
        return Err("SWF timeline frame count disagrees".into());
    }
    let color_json = |c: [f64; 4]| Value::Array(c.iter().map(|&v| js::num(v)).collect());
    let fields = field_placements
        .iter()
        .map(|(depth, id, matrix, name, frame)| {
            let field = &dictionary.fields[id];
            let font = field.font.and_then(|f| dictionary.fonts.get(&f));
            json!({
                "frame": frame, "name": if separate_layers && name.as_ref().is_none_or(String::is_empty) && !field.variable.is_empty()
                    { Some(format!("@field_{depth}")) } else { name.clone() },
                "variable": field.variable, "text": field.text, "html": field.html,
                "fontName": font.map(|f| json!(f.name)).unwrap_or(Value::Null),
                "fontHeight": js::num(field.font_height / 20.0), "color": color_json(field.color),
                "align": js::num(field.align), "wordWrap": field.word_wrap, "multiline": field.multiline, "embedFonts": field.embed_fonts,
                "leading": js::num(field.leading / 20.0), "leftMargin": js::num(field.left_margin / 20.0),
                "rightMargin": js::num(field.right_margin / 20.0), "indent": js::num(field.indent / 20.0),
                "matrix": [js::num(matrix.a), js::num(matrix.b), js::num(matrix.c), js::num(matrix.d),
                    js::num((matrix.tx - bounds[0]) / 20.0), js::num((matrix.ty - bounds[2]) / 20.0)],
                "localBounds": {"left": js::num(field.bounds[0] / 20.0), "top": js::num(field.bounds[2] / 20.0),
                    "width": js::num((field.bounds[1] - field.bounds[0]) / 20.0),
                    "height": js::num((field.bounds[3] - field.bounds[2]) / 20.0)},
                "bounds": {
                    "left": js::num((matrix.tx + field.bounds[0] - bounds[0]) / 20.0),
                    "top": js::num((matrix.ty + field.bounds[2] - bounds[2]) / 20.0),
                    "width": js::num((field.bounds[1] - field.bounds[0]) / 20.0),
                    "height": js::num((field.bounds[3] - field.bounds[2]) / 20.0),
                },
            })
        })
        .collect();
    // Map iteration order: sprites in definition order.
    let mut sprite_ids: Vec<usize> = Vec::new();
    for Tag { tag, payload } in &tags {
        if *tag == 39 {
            sprite_ids.push(u16le(payload, 0)?);
        }
    }
    for id in sprite_ids {
        for (frame, ops) in &dictionary.sprites[&id].evidence {
            evidence.push(json!({"sprite": id, "frame": frame, "ops": ops}));
        }
    }
    let counts = (
        dictionary.sprites.len(),
        dictionary.fonts.len(),
        dictionary.fields.len(),
    );
    if dictionary
        .videos
        .values()
        .any(|v| v.frames.len() != v.count)
    {
        return Err("SWF video frame count disagrees".into());
    }
    let audio = match audio_stream {
        Some(stream) => stream.finish(frame_count)?,
        None => None,
    };
    Ok(Timeline {
        width,
        height,
        rate,
        frames,
        variant_count,
        audio,
        labels,
        stop_frames,
        effects,
        ignored_actions: evidence,
        fields,
        named_children: named,
        helpers,
        host_fullscreen,
        layers,
        counts,
    })
}

pub struct VectorShape {
    pub width: usize,
    pub height: usize,
    pub reg_x: i64,
    pub reg_y: i64,
    pub pixels: Vec<u8>,
}

pub fn vector_shape_pixels(envelope: &[u8]) -> R<VectorShape> {
    let be32 = |at: usize| u32::from_be_bytes(envelope[at..at + 4].try_into().unwrap()) as usize;
    if envelope.len() < 20
        || be32(0) != envelope.len()
        || be32(4) != 1
        || be32(8) != envelope.len() - 12
    {
        return Err("unsupported vectorShape XMED envelope".into());
    }
    let scene = timeline(&envelope[12..], None, None)?;
    if scene.frames.is_empty() || scene.frames.iter().any(|f| f != &scene.frames[0]) {
        return Err("vectorShape must have one static SWF pose".into());
    }
    if scene.counts != (0, 0, 0)
        || scene.audio.is_some()
        || !scene.helpers.is_empty()
        || scene.host_fullscreen
        || !scene.ignored_actions.is_empty()
        || !scene.stop_frames.is_empty()
        || scene.effects.filters != 0
        || scene.effects.blend_modes != 0
        || scene.effects.clip_actions != 0
    {
        return Err("vectorShape timeline needs explicit conversion".into());
    }
    let (width, height) = (scene.width, scene.height);
    let rgba = &scene.frames[0];
    let mut pixels = vec![255u8; width * height * 2];
    for i in (1..pixels.len()).step_by(2) {
        pixels[i] = 254;
    }
    for i in 0..width * height {
        if rgba[i * 4 + 3] < 128 {
            continue;
        }
        let word = ((rgba[i * 4] >> 3) as u16) << 11
            | ((rgba[i * 4 + 1] >> 3) as u16) << 6
            | ((rgba[i * 4 + 2] >> 3) as u16) << 1
            | 1;
        pixels[i * 2..i * 2 + 2].copy_from_slice(&word.to_be_bytes());
    }
    Ok(VectorShape {
        width,
        height,
        reg_x: (width / 2) as i64,
        reg_y: (height / 2) as i64,
        pixels,
    })
}

pub struct FlashFrames {
    pub version: u8,
    pub width: usize,
    pub height: usize,
    pub reg_x: i64,
    pub reg_y: i64,
    pub rate: f64,
    pub frames: Vec<Vec<u8>>,
    pub variant_count: u8,
    pub audio: Option<audio::Audio>,
    pub labels: Vec<Value>,
    pub stop_frames: Vec<Value>,
    pub ignored_actions: Vec<Value>,
    pub fields: Vec<Value>,
    pub named_children: Vec<Value>,
    pub helpers: Vec<Value>,
    pub host_fullscreen: bool,
    pub layers: Vec<Value>,
    pub effects: Effects,
    pub runtime: Option<Value>,
    pub sounds: Vec<(usize, crate::convert::d5media::Sound)>,
}

mod font_uses;
/// Proven finite AVM1 font uses; dynamic unknowns remain strict runtime lookups.
pub fn action_font_uses(value: &Value) -> R<Vec<Value>> {
    font_uses::actions(value)
}

mod fonts;
/// Original, untessellated quadratic outlines for exact system-font matching.
pub fn font_outlines(swf: &[u8]) -> R<Vec<Value>> {
    fonts::outlines(swf)
}

pub fn flash_frames(swf: &[u8]) -> R<FlashFrames> {
    flash_frames_into(swf, None)
}

/// Render and consume each frame before allocating the next. Returned frames
/// are empty when a sink is supplied; timeline metadata remains complete.
pub fn flash_frames_into(swf: &[u8], sink: Option<&mut FrameSink<'_>>) -> R<FlashFrames> {
    flash_frames_with_layers(swf, sink, None)
}

pub fn flash_frames_with_layers(
    swf: &[u8],
    sink: Option<&mut FrameSink<'_>>,
    layers: Option<&mut LayerSink<'_>>,
) -> R<FlashFrames> {
    if runtime::required(swf)? {
        let layers = layers.ok_or("interactive SWF requires a retained-layer asset sink")?;
        let result = runtime::convert(swf, layers)?;
        let pixels = vec![0; result.width * result.height * 4];
        let mut frames = Vec::new();
        if let Some(sink) = sink {
            for _ in 0..result.frames {
                sink(result.width, result.height, &pixels)?;
            }
        } else {
            frames.resize(result.frames, pixels);
        }
        return Ok(FlashFrames {
            version: swf[3],
            width: result.width,
            height: result.height,
            reg_x: (result.width / 2) as i64,
            reg_y: (result.height / 2) as i64,
            rate: result.rate,
            frames,
            variant_count: 1,
            audio: result.audio,
            labels: Vec::new(),
            stop_frames: Vec::new(),
            ignored_actions: Vec::new(),
            fields: result.fields,
            named_children: Vec::new(),
            helpers: Vec::new(),
            host_fullscreen: false,
            layers: result.layers,
            effects: Effects::default(),
            sounds: result.sounds,
            runtime: Some(
                json!({"clips":result.clips,"buttons":result.buttons,"exports":result.exports,"initializers":result.initializers}),
            ),
        });
    }
    let scene = timeline(swf, sink, layers)?;
    Ok(FlashFrames {
        version: swf[3],
        width: scene.width,
        height: scene.height,
        reg_x: (scene.width / 2) as i64,
        reg_y: (scene.height / 2) as i64,
        rate: scene.rate,
        frames: scene.frames,
        variant_count: scene.variant_count,
        audio: scene.audio,
        labels: scene.labels,
        stop_frames: scene.stop_frames,
        ignored_actions: scene.ignored_actions,
        fields: scene.fields,
        named_children: scene.named_children,
        helpers: scene.helpers,
        host_fullscreen: scene.host_fullscreen,
        layers: scene.layers,
        effects: scene.effects,
        runtime: None,
        sounds: Vec::new(),
    })
}

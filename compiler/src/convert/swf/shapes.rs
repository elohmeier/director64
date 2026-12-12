use super::*;

pub(super) const CURVE_SEGMENTS: usize = 8;

#[derive(Clone)]
pub(super) struct Gradient {
    pub(super) matrix: Matrix,
    pub(super) stops: Vec<(f64, [f64; 4])>,
    pub(super) radial: bool,
}

#[derive(Clone)]
pub(super) enum Fill {
    Color([f64; 4]),
    Gradient(Gradient),
    Bitmap(BitmapFill),
}

/// A decoded SWF bitmap character, straight (not premultiplied) RGBA.
pub(super) struct Bitmap {
    pub(super) width: usize,
    pub(super) height: usize,
    pub(super) rgba: Vec<[u8; 4]>,
}

#[derive(Clone)]
pub(super) struct BitmapFill {
    pub(super) bitmap: Option<std::rc::Rc<Bitmap>>,
    pub(super) matrix: Matrix,
    pub(super) clipped: bool,
}

#[derive(Clone)]
pub(super) struct Line {
    pub(super) width: f64,
    pub(super) color: [f64; 4],
}

#[derive(Clone, Copy)]
pub(super) struct Edge {
    pub(super) x0: f64,
    pub(super) y0: f64,
    pub(super) x1: f64,
    pub(super) y1: f64,
    pub(super) f0: usize,
    pub(super) f1: usize,
    pub(super) ln: usize,
}

#[derive(Clone)]
pub(super) struct Shape {
    pub(super) fills: Vec<Fill>,
    pub(super) lines: Vec<Line>,
    pub(super) edges: Vec<Edge>,
}

pub(super) struct Styles<'a> {
    pub(super) p: usize,
    pub(super) fills: Vec<Fill>,
    pub(super) lines: Vec<Line>,
    pub(super) bitmaps: &'a HashMap<usize, std::rc::Rc<Bitmap>>,
}

pub(super) fn color(b: &[u8], p: usize, alpha: bool) -> R<[f64; 4]> {
    Ok([
        byte(b, p)? as f64,
        byte(b, p + 1)? as f64,
        byte(b, p + 2)? as f64,
        if alpha { byte(b, p + 3)? as f64 } else { 255.0 },
    ])
}

pub(super) fn gradient_style(
    b: &[u8],
    state: &mut Styles,
    version: u32,
    radial: bool,
    focal: bool,
) -> R<Fill> {
    let mut bits = Bits::new(b, state.p);
    let matrix = bits.matrix()?;
    let mut p = bits.align();
    let head = byte(b, p)?;
    p += 1;
    let count = head & 15;
    if count == 0 {
        return Err("empty SWF gradient".into());
    }
    let mut stops = Vec::new();
    for _ in 0..count {
        let ratio = byte(b, p)? as f64;
        p += 1;
        stops.push((ratio, color(b, p, version >= 3)?));
        p += if version >= 3 { 4 } else { 3 };
    }
    if focal {
        let _focus = i16le(b, p)? as f64 / 256.0;
        p += 2;
    }
    state.p = p;
    Ok(Fill::Gradient(Gradient {
        matrix,
        stops,
        radial,
    }))
}

pub(super) fn style_tables(b: &[u8], state: &mut Styles, version: u32) -> R<(usize, usize)> {
    let mut p = state.p;
    let read_count = |p: &mut usize| -> R<usize> {
        let mut n = byte(b, *p)? as usize;
        *p += 1;
        if n == 255 {
            n = u16le(b, *p)?;
            *p += 2;
        }
        Ok(n)
    };
    let (fill_base, line_base) = (state.fills.len(), state.lines.len());
    let fill_count = read_count(&mut p)?;
    for _ in 0..fill_count {
        let kind = byte(b, p)?;
        p += 1;
        if kind == 0 {
            state.fills.push(Fill::Color(color(b, p, version >= 3)?));
            p += if version >= 3 { 4 } else { 3 };
        } else if kind == 0x10 || kind == 0x12 || kind == 0x13 {
            state.p = p;
            let fill = gradient_style(b, state, version, kind != 0x10, kind == 0x13)?;
            state.fills.push(fill);
            p = state.p;
        } else if (0x40..=0x43).contains(&kind) {
            let id = u16le(b, p)?;
            let mut bits = Bits::new(b, p + 2);
            let matrix = bits.matrix()?;
            p = bits.align();
            let bitmap = match state.bitmaps.get(&id) {
                Some(found) => Some(found.clone()),
                None if id == 0xFFFF => None,
                None => return Err("SWF bitmap fill references absent bitmap".into()),
            };
            state.fills.push(Fill::Bitmap(BitmapFill {
                bitmap,
                matrix,
                clipped: kind & 1 != 0,
            }));
        } else {
            return Err(format!("unsupported SWF fill style {kind:#x}"));
        }
    }
    let line_count = read_count(&mut p)?;
    for _ in 0..line_count {
        let width = u16le(b, p)? as f64;
        p += 2;
        if version == 4 {
            let first = byte(b, p)?;
            let join = (first >> 4) & 3;
            p += 2;
            if first & 8 != 0 {
                return Err("SWF stroke fill needs explicit conversion".into());
            }
            if join == 2 {
                p += 2;
            }
        }
        let alpha = version >= 3 || version == 4;
        state.lines.push(Line {
            width,
            color: color(b, p, alpha)?,
        });
        p += if alpha { 4 } else { 3 };
    }
    state.p = p;
    Ok((fill_base, line_base))
}

pub(super) struct Collector {
    pub(super) x: f64,
    pub(super) y: f64,
    pub(super) fill0: usize,
    pub(super) fill1: usize,
    pub(super) line: usize,
    pub(super) fill_base: usize,
    pub(super) line_base: usize,
    pub(super) edges: Vec<Edge>,
}

impl Collector {
    pub(super) fn new() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            fill0: 0,
            fill1: 0,
            line: 0,
            fill_base: 0,
            line_base: 0,
            edges: Vec::new(),
        }
    }
    pub(super) fn push(&mut self, nx: f64, ny: f64) -> R<()> {
        let annotate = |style: usize, base: usize| if style != 0 { base + style } else { 0 };
        self.edges.push(Edge {
            x0: self.x,
            y0: self.y,
            x1: nx,
            y1: ny,
            f0: annotate(self.fill0, self.fill_base),
            f1: annotate(self.fill1, self.fill_base),
            ln: annotate(self.line, self.line_base),
        });
        self.x = nx;
        self.y = ny;
        if self.edges.len() > 262144 {
            return Err("SWF edge count exceeds conversion bounds".into());
        }
        Ok(())
    }
    pub(super) fn curve(&mut self, cx: f64, cy: f64, ax: f64, ay: f64) -> R<()> {
        let (qx, qy) = (self.x + cx, self.y + cy);
        let (ex, ey) = (qx + ax, qy + ay);
        let (sx, sy) = (self.x, self.y);
        for i in 1..=CURVE_SEGMENTS {
            let t = i as f64 / CURVE_SEGMENTS as f64;
            let u = 1.0 - t;
            self.push(
                u * u * sx + 2.0 * u * t * qx + t * t * ex,
                u * u * sy + 2.0 * u * t * qy + t * t * ey,
            )?;
        }
        Ok(())
    }
}

pub(super) fn shape_records(
    bits: &mut Bits,
    collector: &mut Collector,
    on_style: &mut Option<&mut dyn FnMut(usize, &mut Collector) -> R<usize>>,
) -> R<()> {
    let mut fill_bits = bits.unsigned(4)? as usize;
    let mut line_bits = bits.unsigned(4)? as usize;
    loop {
        if bits.unsigned(1)? != 0.0 {
            let straight = bits.unsigned(1)? != 0.0;
            let count = bits.unsigned(4)? as usize + 2;
            if straight {
                let (mut dx, mut dy) = (0.0, 0.0);
                if bits.unsigned(1)? != 0.0 {
                    dx = bits.signed(count)?;
                    dy = bits.signed(count)?;
                } else if bits.unsigned(1)? != 0.0 {
                    dy = bits.signed(count)?;
                } else {
                    dx = bits.signed(count)?;
                }
                let (x, y) = (collector.x + dx, collector.y + dy);
                collector.push(x, y)?;
            } else {
                let (cx, cy) = (bits.signed(count)?, bits.signed(count)?);
                let (ax, ay) = (bits.signed(count)?, bits.signed(count)?);
                collector.curve(cx, cy, ax, ay)?;
            }
        } else {
            let flags = bits.unsigned(5)? as u32;
            if flags == 0 {
                break;
            }
            let (mut mv, mut f0, mut f1, mut line) = (None, None, None, None);
            if flags & 1 != 0 {
                let count = bits.unsigned(5)? as usize;
                mv = Some((bits.signed(count)?, bits.signed(count)?));
            }
            if flags & 2 != 0 {
                f0 = Some(bits.unsigned(fill_bits)? as usize);
            }
            if flags & 4 != 0 {
                f1 = Some(bits.unsigned(fill_bits)? as usize);
            }
            if flags & 8 != 0 {
                line = Some(bits.unsigned(line_bits)? as usize);
            }
            if flags & 16 != 0 {
                let Some(callback) = on_style.as_mut() else {
                    return Err("SWF glyph style table".into());
                };
                let p = bits.align();
                let next = callback(p, collector)?;
                bits.bit = next * 8;
                fill_bits = bits.unsigned(4)? as usize;
                line_bits = bits.unsigned(4)? as usize;
                collector.fill0 = 0;
                collector.fill1 = 0;
                collector.line = 0;
            }
            if let Some((x, y)) = mv {
                collector.x = x;
                collector.y = y;
            }
            if let Some(v) = f0 {
                collector.fill0 = v;
            }
            if let Some(v) = f1 {
                collector.fill1 = v;
            }
            if let Some(v) = line {
                collector.line = v;
            }
        }
    }
    Ok(())
}

pub(super) fn parse_shape(
    b: &[u8],
    version: u32,
    bitmaps: &HashMap<usize, std::rc::Rc<Bitmap>>,
) -> R<(usize, Shape)> {
    if b.len() < 4 {
        return Err("truncated SWF shape".into());
    }
    let id = u16le(b, 0)?;
    // Empty authoring shapes can use a zero-padded 18-byte RECT slot,
    // followed by empty fill/line tables and an empty edge stream.
    if version < 4 && b.len() == 24 && b[2] == 8 && b[3..].iter().all(|&v| v == 0) {
        return Ok((
            id,
            Shape {
                fills: Vec::new(),
                lines: Vec::new(),
                edges: Vec::new(),
            },
        ));
    }
    let mut bits = Bits::new(b, 2);
    bits.rect()?;
    if version == 4 {
        bits.rect()?;
        if (bits.unsigned(8)? as u32) & !3 != 0 {
            return Err("SWF shape4 winding/reserved flags need explicit conversion".into());
        }
    }
    let mut state = Styles {
        p: bits.align(),
        fills: Vec::new(),
        lines: Vec::new(),
        bitmaps,
    };
    let mut collector = Collector::new();
    let (fb, lb) = style_tables(b, &mut state, version)?;
    collector.fill_base = fb;
    collector.line_base = lb;
    bits.bit = state.p * 8;
    let state_cell = std::cell::RefCell::new(state);
    {
        let mut callback = |p: usize, collector: &mut Collector| -> R<usize> {
            let mut state = state_cell.borrow_mut();
            state.p = p;
            let (fb, lb) = style_tables(b, &mut state, version)?;
            collector.fill_base = fb;
            collector.line_base = lb;
            Ok(state.p)
        };
        let mut on_style: Option<&mut dyn FnMut(usize, &mut Collector) -> R<usize>> =
            Some(&mut callback);
        shape_records(&mut bits, &mut collector, &mut on_style)?;
    }
    let state = state_cell.into_inner();
    if bits.align() != b.len() {
        return Err("unconsumed SWF shape data".into());
    }
    for e in &collector.edges {
        if e.f0 > state.fills.len() || e.f1 > state.fills.len() || e.ln > state.lines.len() {
            return Err("SWF edge references absent style".into());
        }
    }
    Ok((
        id,
        Shape {
            fills: state.fills,
            lines: state.lines,
            edges: collector.edges,
        },
    ))
}

pub(super) fn parse_glyph(b: &[u8], start: usize, end: usize) -> R<Shape> {
    let mut collector = Collector::new();
    let mut bits = Bits::new(b, start);
    shape_records(&mut bits, &mut collector, &mut None)?;
    if bits.align() > end {
        return Err("SWF glyph exceeds its extent".into());
    }
    Ok(Shape {
        fills: vec![Fill::Color([0.0, 0.0, 0.0, 255.0])],
        lines: Vec::new(),
        edges: collector.edges,
    })
}


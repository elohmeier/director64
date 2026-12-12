use super::*;

pub(super) fn parse_bitmap(tag: usize, payload: &[u8], tables: Option<&[u8]>) -> R<Bitmap> {
    if tag == 20 || tag == 36 {
        let format = byte(payload, 2)?;
        let (width, height) = (u16le(payload, 3)?, u16le(payload, 5)?);
        let (colors, start) = if format == 3 {
            (byte(payload, 7)? as usize + 1, 8)
        } else {
            (0, 7)
        };
        let alpha = tag == 36;
        let entry = if alpha { 4 } else { 3 };
        let (pixel, stride) = match format {
            3 => (1, (width + 3) & !3),
            4 => (2, (width * 2 + 3) & !3),
            5 => (4, width * 4),
            _ => return Err(format!("unsupported SWF lossless format {format}")),
        };
        let data = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(
            &payload[start..],
            colors * entry + stride * height,
        )
        .map_err(|_| "corrupt SWF lossless bitmap")?;
        if data.len() < colors * entry + stride * height {
            return Err("truncated SWF lossless bitmap".into());
        }
        let (table, pixels) = data.split_at(colors * entry);
        // Lossless2 colors are premultiplied by their alpha.
        let straight = |r: u8, g: u8, b: u8, a: u8| -> [u8; 4] {
            if !alpha || a == 255 {
                [r, g, b, a]
            } else if a == 0 {
                [0, 0, 0, 0]
            } else {
                let un = |v: u8| ((v as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8;
                [un(r), un(g), un(b), a]
            }
        };
        let mut rgba = Vec::with_capacity(width * height);
        for y in 0..height {
            for x in 0..width {
                let at = y * stride + x * pixel;
                rgba.push(match format {
                    3 => {
                        let i = pixels[at] as usize;
                        if i >= colors {
                            [0, 0, 0, 0]
                        } else {
                            let c = &table[i * entry..];
                            straight(c[0], c[1], c[2], if alpha { c[3] } else { 255 })
                        }
                    }
                    4 => {
                        let v = u16::from_be_bytes([pixels[at], pixels[at + 1]]);
                        let five = |s: u16| (((v >> s) & 31) * 255 / 31) as u8;
                        [five(10), five(5), five(0), 255]
                    }
                    _ => straight(
                        pixels[at + 1],
                        pixels[at + 2],
                        pixels[at + 3],
                        if alpha { pixels[at] } else { 255 },
                    ),
                });
            }
        }
        return Ok(Bitmap {
            width,
            height,
            rgba,
        });
    }
    let (jpeg, alpha) = if tag == 35 {
        let offset = u32le(payload, 2)?;
        let jpeg = payload.get(6..6 + offset).ok_or("truncated SWF JPEG3")?;
        (jpeg, Some(&payload[6 + offset..]))
    } else {
        (&payload[2..], None)
    };
    let parts: Vec<&[u8]> = match (tag, tables) {
        (6, Some(tables)) => vec![tables, jpeg],
        (6, None) => return Err("SWF DefineBits without JPEGTables".into()),
        _ => vec![jpeg],
    };
    let (width, height, rgb) =
        crate::convert::bitmap::decode_jpeg(&parts).map_err(|e| format!("SWF JPEG: {e}"))?;
    let plane = match alpha {
        Some(z) if !z.is_empty() => {
            let plane = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(z, width * height)
                .map_err(|_| "corrupt SWF JPEG3 alpha")?;
            if plane.len() != width * height {
                return Err("SWF JPEG3 alpha size differs".into());
            }
            Some(plane)
        }
        _ => None,
    };
    let rgba = rgb
        .iter()
        .enumerate()
        .map(|(i, c)| [c[0], c[1], c[2], plane.as_ref().map_or(255, |a| a[i])])
        .collect();
    Ok(Bitmap {
        width,
        height,
        rgba,
    })
}

/// Nearest-neighbour sample of a bitmap fill; clipped fills repeat their
/// edge pixels, the others tile.
pub(super) fn bitmap_color(f: &BitmapFill, sx: f64, sy: f64) -> R<[f64; 4]> {
    let Some(bitmap) = f.bitmap.as_ref().filter(|b| b.width > 0 && b.height > 0) else {
        return Ok([0.0; 4]);
    };
    let m = &f.matrix;
    let det = m.a * m.d - m.b * m.c;
    if det == 0.0 {
        return Err("degenerate SWF bitmap matrix".into());
    }
    let (px, py) = (sx - m.tx, sy - m.ty);
    let u = ((m.d * px - m.c * py) / det).floor();
    let v = ((m.a * py - m.b * px) / det).floor();
    let (w, h) = (bitmap.width as f64, bitmap.height as f64);
    let (u, v) = if f.clipped {
        (u.max(0.0).min(w - 1.0), v.max(0.0).min(h - 1.0))
    } else {
        (u.rem_euclid(w), v.rem_euclid(h))
    };
    let c = bitmap.rgba[v as usize * bitmap.width + u as usize];
    Ok([c[0] as f64, c[1] as f64, c[2] as f64, c[3] as f64])
}

pub(super) fn gradient_color(g: &Gradient, sx: f64, sy: f64) -> R<[f64; 4]> {
    let m = &g.matrix;
    let det = m.a * m.d - m.b * m.c;
    if det == 0.0 {
        return Err("degenerate SWF gradient matrix".into());
    }
    let (px, py) = (sx - m.tx, sy - m.ty);
    let gx = (m.d * px - m.c * py) / det;
    let gy = (m.a * py - m.b * px) / det;
    let mut t = if g.radial {
        (gx * gx + gy * gy).sqrt() / 16384.0
    } else {
        (gx + 16384.0) / 32768.0
    };
    t = t.max(0.0).min(1.0) * 255.0;
    let stops = &g.stops;
    if t <= stops[0].0 {
        return Ok(stops[0].1);
    }
    for i in 1..stops.len() {
        if t <= stops[i].0 {
            let span = if stops[i].0 - stops[i - 1].0 != 0.0 {
                stops[i].0 - stops[i - 1].0
            } else {
                1.0
            };
            let mix = (t - stops[i - 1].0) / span;
            let a = stops[i - 1].1;
            let b = stops[i].1;
            return Ok([0, 1, 2, 3].map(|c| js::round(a[c] + (b[c] - a[c]) * mix)));
        }
    }
    Ok(stops[stops.len() - 1].1)
}

pub(super) fn blend(rgba: &mut [u8], i: usize, color: [f64; 4]) {
    let alpha = color[3];
    if alpha == 0.0 || alpha.is_nan() {
        return;
    }
    let dst_alpha = rgba[i + 3] as f64;
    let out = alpha + dst_alpha * (255.0 - alpha) / 255.0;
    for c in 0..3 {
        rgba[i + c] = js::round(
            (color[c] * alpha + rgba[i + c] as f64 * dst_alpha * (255.0 - alpha) / 255.0) / out,
        ) as u8;
    }
    rgba[i + 3] = js::round(out) as u8;
}

pub(super) fn transform_color(cxform: &Option<Cxform>, color: [f64; 4]) -> [f64; 4] {
    match cxform {
        None => color,
        Some(x) => [0, 1, 2, 3].map(|c| {
            jmin(
                255.0,
                jmax(0.0, js::round(color[c] * x.mult[c] / 256.0 + x.add[c])),
            )
        }),
    }
}

pub(super) fn compose(outer: &Option<Cxform>, inner: &Option<Cxform>) -> Option<Cxform> {
    match (outer, inner) {
        (None, i) => i.clone(),
        (o, None) => o.clone(),
        (Some(o), Some(i)) => Some(Cxform {
            mult: [0, 1, 2, 3].map(|c| o.mult[c] * i.mult[c] / 256.0),
            add: [0, 1, 2, 3].map(|c| o.add[c] + o.mult[c] * i.add[c] / 256.0),
        }),
    }
}

#[derive(Clone, Copy)]
pub(super) struct Canvas {
    pub(super) width: usize,
    pub(super) height: usize,
    pub(super) origin_x: f64,
    pub(super) origin_y: f64,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn paint_shape(
    rgba: &mut [u8],
    canvas: &Canvas,
    shape: &Shape,
    m: &Matrix,
    cxform: &Option<Cxform>,
    stencils: Option<&[Vec<u8>]>,
) -> R<()> {
    let det = m.a * m.d - m.b * m.c;
    if det == 0.0 {
        return Err("degenerate SWF placement matrix".into());
    }
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    );
    let margin = shape
        .lines
        .iter()
        .fold(20.0f64, |most, l| most.max(l.width));
    for e in &shape.edges {
        for (ex, ey) in [(e.x0, e.y0), (e.x1, e.y1)] {
            let tx = m.a * ex + m.c * ey + m.tx;
            let ty = m.b * ex + m.d * ey + m.ty;
            min_x = min_x.min(tx);
            max_x = max_x.max(tx);
            min_y = min_y.min(ty);
            max_y = max_y.max(ty);
        }
    }
    let (w, h) = (canvas.width as f64, canvas.height as f64);
    let x0 = ((min_x - margin - canvas.origin_x) / 20.0).floor().max(0.0);
    let x1 = ((max_x + margin - canvas.origin_x) / 20.0)
        .ceil()
        .min(w - 1.0);
    let y0 = ((min_y - margin - canvas.origin_y) / 20.0).floor().max(0.0);
    let y1 = ((max_y + margin - canvas.origin_y) / 20.0)
        .ceil()
        .min(h - 1.0);
    // Axis-aligned placements keep sy constant along a row: each row's edge
    // crossings are tabulated once, with the per-pixel test's arithmetic.
    let aligned = m.b == 0.0 && m.c == 0.0;
    let mut y = y0;
    while y <= y1 {
        let row = aligned.then(|| {
            let px = canvas.origin_x + (x0 + 0.5) * 20.0 - m.tx;
            let py = canvas.origin_y + (y + 0.5) * 20.0 - m.ty;
            RowTable::new(shape, (m.a * py - m.b * px) / det)
        });
        let mut x = x0;
        while x <= x1 {
            let px = canvas.origin_x + (x + 0.5) * 20.0 - m.tx;
            let py = canvas.origin_y + (y + 0.5) * 20.0 - m.ty;
            let sx = (m.d * px - m.c * py) / det;
            let sy = (m.a * py - m.b * px) / det;
            let mut paint: Option<[f64; 4]> = None;
            for s in 1..=shape.fills.len() {
                let winding = match &row {
                    Some(table) => table.winding(s, sx),
                    None => edge_winding(shape, s, sx, sy),
                };
                if winding != 0 {
                    paint = Some(match &shape.fills[s - 1] {
                        Fill::Gradient(g) => gradient_color(g, sx, sy)?,
                        Fill::Bitmap(f) => bitmap_color(f, sx, sy)?,
                        Fill::Color(c) => *c,
                    });
                }
            }
            for s in 1..=shape.lines.len() {
                let radius = shape.lines[s - 1].width.max(20.0) / 2.0;
                let limit = radius * radius;
                let near = |e: &Edge| {
                    let (dx, dy) = (e.x1 - e.x0, e.y1 - e.y0);
                    let length_sq = dx * dx + dy * dy;
                    let t = if length_sq != 0.0 {
                        (((sx - e.x0) * dx + (sy - e.y0) * dy) / length_sq)
                            .max(0.0)
                            .min(1.0)
                    } else {
                        0.0
                    };
                    let qx = e.x0 + t * dx - sx;
                    let qy = e.y0 + t * dy - sy;
                    qx * qx + qy * qy <= limit
                };
                let hit = match &row {
                    Some(table) => table.lines[s - 1].iter().any(|&i| near(&shape.edges[i])),
                    None => shape.edges.iter().any(|e| e.ln == s && near(e)),
                };
                if hit {
                    paint = Some(shape.lines[s - 1].color);
                }
            }
            if let Some(color) = paint {
                let index = y as usize * canvas.width + x as usize;
                if !stencils.is_some_and(|all| all.iter().any(|st| st[index] == 0)) {
                    blend(rgba, index * 4, transform_color(cxform, color));
                }
            }
            x += 1.0;
        }
        y += 1.0;
    }
    Ok(())
}

pub(super) fn crossing(e: &Edge, s: usize, sy: f64) -> Option<(f64, i64)> {
    let down = e.f1 == s;
    let (ax, ay, bx, by) = if down {
        (e.x0, e.y0, e.x1, e.y1)
    } else {
        (e.x1, e.y1, e.x0, e.y0)
    };
    ((ay > sy) != (by > sy)).then(|| {
        (
            ax + (sy - ay) * (bx - ax) / (by - ay),
            if by > ay { 1 } else { -1 },
        )
    })
}

pub(super) fn edge_winding(shape: &Shape, s: usize, sx: f64, sy: f64) -> i64 {
    shape
        .edges
        .iter()
        .filter(|e| e.f1 == s || e.f0 == s)
        .filter_map(|e| crossing(e, s, sy))
        .filter(|&(at, _)| sx < at)
        .map(|(_, sign)| sign)
        .sum()
}

/// One scanline's crossings per fill (sorted, with suffix winding sums) and
/// the stroke edges whose padded y-range reaches it.
pub(super) struct RowTable {
    pub(super) fills: Vec<(Vec<f64>, Vec<i64>)>,
    pub(super) lines: Vec<Vec<usize>>,
}

impl RowTable {
    pub(super) fn new(shape: &Shape, sy: f64) -> Self {
        // One pass over the edges: an edge counts for each fill it bounds,
        // once only when both sides name the same fill.
        let mut hits: Vec<Vec<(f64, i64)>> = vec![Vec::new(); shape.fills.len() + 1];
        let mut lines: Vec<Vec<usize>> = vec![Vec::new(); shape.lines.len() + 1];
        for (i, e) in shape.edges.iter().enumerate() {
            let (lo, hi) = (e.y0.min(e.y1), e.y0.max(e.y1));
            if e.ln != 0 {
                let radius = shape.lines[e.ln - 1].width.max(20.0) / 2.0;
                let pad = radius + 1e-6 * (lo.abs() + hi.abs() + radius) + 1e-6;
                if sy >= lo - pad && sy <= hi + pad {
                    lines[e.ln].push(i);
                }
            }
            if sy < lo || sy > hi {
                continue;
            }
            for s in [e.f1, e.f0] {
                if s != 0 {
                    if let Some(hit) = crossing(e, s, sy) {
                        hits[s].push(hit);
                    }
                }
                if e.f0 == e.f1 {
                    break;
                }
            }
        }
        let fills = hits
            .into_iter()
            .skip(1)
            .map(|mut hits| {
                hits.sort_by(|a, b| a.0.total_cmp(&b.0));
                let mut suffix = vec![0i64; hits.len() + 1];
                for i in (0..hits.len()).rev() {
                    suffix[i] = suffix[i + 1] + hits[i].1;
                }
                (hits.into_iter().map(|h| h.0).collect(), suffix)
            })
            .collect();
        RowTable {
            fills,
            lines: lines.into_iter().skip(1).collect(),
        }
    }

    pub(super) fn winding(&self, s: usize, sx: f64) -> i64 {
        let (at, suffix) = &self.fills[s - 1];
        suffix[at.partition_point(|&c| c <= sx)]
    }
}

pub(super) fn glyph_for(font: &Font, code: usize) -> Option<usize> {
    font.codes.as_ref()?.iter().position(|&c| c == code)
}

pub(super) fn layout_field(field: &Field, font: &Font, text: &str) -> R<Vec<(Option<usize>, f64, f64)>> {
    let scale = field.font_height / font.em;
    let ascent = font.ascent.unwrap_or(font.em * 0.8) * scale;
    let leading = field.font_height + field.leading;
    let inner_left = field.bounds[0] + 40.0 + field.left_margin + field.indent;
    let inner_right = field.bounds[1] - 40.0 - field.right_margin;
    let advance = |index: usize| font.advances.as_ref().map(|a| a[index]).unwrap_or(font.em);
    let advance_of = |index: Option<usize>| match &font.advances {
        None => font.em,
        Some(a) => index.map(|i| a[i]).unwrap_or(f64::NAN),
    };
    let width_of = |value: &str| -> R<f64> {
        let mut total = 0.0;
        for ch in value.chars() {
            let index = glyph_for(font, ch as usize)
                .ok_or_else(|| format!("SWF field glyph {} unavailable", ch as u32))?;
            total += advance(index) * scale;
        }
        Ok(total)
    };
    let mut lines: Vec<String> = Vec::new();
    for paragraph in text.split('\r') {
        // split(/(?<= )/): break after every space.
        let words: Vec<String> = if field.word_wrap {
            let mut out = Vec::new();
            let mut current = String::new();
            for ch in paragraph.chars() {
                current.push(ch);
                if ch == ' ' {
                    out.push(std::mem::take(&mut current));
                }
            }
            if !current.is_empty() || out.is_empty() {
                out.push(current);
            }
            out
        } else {
            vec![paragraph.to_string()]
        };
        let mut current = String::new();
        for word in words {
            let candidate = format!(
                "{current}{}",
                word.trim_end_matches(crate::convert::source::js_space)
            );
            if !current.is_empty()
                && field.word_wrap
                && width_of(&candidate)? > inner_right - inner_left
            {
                lines.push(std::mem::replace(&mut current, word));
            } else {
                current.push_str(&word);
            }
        }
        lines.push(current);
    }
    let mut placed = Vec::new();
    let mut baseline = field.bounds[2] + 40.0 + ascent;
    for line in lines {
        let trimmed = line.trim_end_matches(' ');
        let mut line_width = 0.0;
        for ch in trimmed.chars() {
            line_width += advance_of(glyph_for(font, ch as usize)) * scale;
        }
        let mut pen = if field.align == 2.0 {
            inner_left + (inner_right - inner_left - line_width) / 2.0
        } else if field.align == 1.0 {
            inner_right - line_width
        } else {
            inner_left
        };
        for ch in trimmed.chars() {
            let index = glyph_for(font, ch as usize);
            placed.push((index, pen, baseline));
            pen += advance_of(index) * scale;
        }
        baseline += leading;
    }
    Ok(placed)
}


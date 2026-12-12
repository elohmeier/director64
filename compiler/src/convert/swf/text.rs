use std::collections::HashMap;

use super::*;

pub(super) struct Font {
    pub(super) name: String,
    pub(super) glyphs: Vec<Shape>,
    pub(super) codes: Option<Vec<usize>>,
    pub(super) advances: Option<Vec<f64>>,
    pub(super) ascent: Option<f64>,
    pub(super) em: f64,
}

pub(super) fn parse_font(b: &[u8], tag: usize) -> R<(usize, Font)> {
    let id = u16le(b, 0)?;
    if tag == 10 {
        let first = u16le(b, 2)?;
        let count = first / 2;
        let mut offsets = Vec::new();
        for i in 0..count {
            offsets.push(2 + u16le(b, 2 + i * 2)?);
        }
        offsets.push(b.len());
        let glyphs = (0..count)
            .map(|i| parse_glyph(b, offsets[i], offsets[i + 1]))
            .collect::<R<_>>()?;
        return Ok((
            id,
            Font {
                name: String::new(),
                glyphs,
                codes: None,
                advances: None,
                ascent: None,
                em: 1024.0,
            },
        ));
    }
    let flags = byte(b, 2)?;
    let wide_offsets = flags & 8 != 0;
    let wide_codes = tag == 75 || flags & 4 != 0;
    let has_layout = flags & 0x80 != 0;
    let name_length = byte(b, 4)? as usize;
    let name = js::latin1(b.get(5..5 + name_length).ok_or("truncated SWF font")?)
        .trim_end_matches('\0')
        .to_string();
    let mut p = 5 + name_length;
    let count = u16le(b, p)?;
    p += 2;
    let table = p;
    let mut offsets = Vec::new();
    for i in 0..=count {
        offsets.push(
            table
                + if wide_offsets {
                    u32le(b, table + i * 4)?
                } else {
                    u16le(b, table + i * 2)?
                },
        );
    }
    let glyphs = (0..count)
        .map(|i| parse_glyph(b, offsets[i], offsets[i + 1]))
        .collect::<R<_>>()?;
    p = offsets[count];
    let mut codes = Vec::new();
    for _ in 0..count {
        codes.push(if wide_codes {
            u16le(b, p)?
        } else {
            byte(b, p)? as usize
        });
        p += if wide_codes { 2 } else { 1 };
    }
    let (mut ascent, mut advances) = (None, None);
    if has_layout {
        ascent = Some(i16le(b, p)? as f64);
        p += 6;
        let mut list = Vec::new();
        for _ in 0..count {
            list.push(i16le(b, p)? as f64);
            p += 2;
        }
        advances = Some(list);
    }
    Ok((
        id,
        Font {
            name,
            glyphs,
            codes: Some(codes),
            advances,
            ascent,
            em: if tag == 75 { 20480.0 } else { 1024.0 },
        },
    ))
}

pub(super) struct TextRecord {
    pub(super) font: Option<usize>,
    pub(super) color: [f64; 4],
    pub(super) height: f64,
    pub(super) glyphs: Vec<(usize, f64, f64)>,
}
pub(super) struct Text {
    pub(super) matrix: Matrix,
    pub(super) records: Vec<TextRecord>,
}

pub(super) fn parse_define_text(b: &[u8], version: u32) -> R<(usize, Text)> {
    let id = u16le(b, 0)?;
    let mut bits = Bits::new(b, 2);
    bits.rect()?;
    let matrix = bits.matrix()?;
    let mut p = bits.align();
    let glyph_bits = byte(b, p)? as usize;
    let advance_bits = byte(b, p + 1)? as usize;
    p += 2;
    let mut records = Vec::new();
    let (mut font, mut color_value, mut x, mut y, mut height) =
        (None, [0.0, 0.0, 0.0, 255.0], 0.0, 0.0, 240.0);
    while b.get(p).is_some_and(|&v| v != 0) {
        let flags = byte(b, p)?;
        p += 1;
        if flags & 0x80 == 0 {
            return Err("unsupported SWF text record".into());
        }
        if flags & 8 != 0 {
            font = Some(u16le(b, p)?);
            p += 2;
        }
        if flags & 4 != 0 {
            color_value = color(b, p, version == 2)?;
            p += if version == 2 { 4 } else { 3 };
        }
        if flags & 1 != 0 {
            x = i16le(b, p)? as f64;
            p += 2;
        }
        if flags & 2 != 0 {
            y = i16le(b, p)? as f64;
            p += 2;
        }
        if flags & 8 != 0 {
            height = u16le(b, p)? as f64;
            p += 2;
        }
        let glyph_count = byte(b, p)? as usize;
        p += 1;
        let mut entry = Bits::new(b, p);
        let mut glyphs = Vec::new();
        let mut pen = x;
        for _ in 0..glyph_count {
            let index = entry.unsigned(glyph_bits)? as usize;
            let advance = entry.signed(advance_bits)?;
            glyphs.push((index, pen, y));
            pen += advance;
        }
        x = pen;
        p = entry.align();
        records.push(TextRecord {
            font,
            color: color_value,
            height,
            glyphs,
        });
    }
    Ok((id, Text { matrix, records }))
}

#[derive(Clone)]
pub(super) struct Field {
    pub(super) embed_fonts: bool,
    pub(super) bounds: [f64; 4],
    pub(super) word_wrap: bool,
    pub(super) multiline: bool,
    pub(super) html: bool,
    pub(super) font: Option<usize>,
    pub(super) font_height: f64,
    pub(super) color: [f64; 4],
    pub(super) align: f64,
    pub(super) left_margin: f64,
    pub(super) right_margin: f64,
    pub(super) indent: f64,
    pub(super) leading: f64,
    pub(super) variable: String,
    pub(super) text: String,
}

pub(super) fn decode_text(bytes: &[u8], utf8: bool) -> String {
    if utf8 {
        String::from_utf8_lossy(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes)).into_owned()
    } else {
        js::windows_1252(bytes)
    }
}

pub(super) fn parse_edit_text(b: &[u8], utf8: bool) -> R<(usize, Field)> {
    let id = u16le(b, 0)?;
    let mut bits = Bits::new(b, 2);
    let bounds = bits.rect()?;
    let mut p = bits.align();
    let flags = u16le(b, p)?;
    p += 2;
    let mut field = Field {
        embed_fonts: flags & 0x100 != 0,
        bounds,
        word_wrap: flags & 0x40 != 0,
        multiline: flags & 0x20 != 0,
        html: flags & 0x200 != 0,
        font: None,
        font_height: 240.0,
        color: [0.0, 0.0, 0.0, 255.0],
        align: 0.0,
        left_margin: 0.0,
        right_margin: 0.0,
        indent: 0.0,
        leading: 0.0,
        variable: String::new(),
        text: String::new(),
    };
    if flags & 0x10 != 0 {
        return Err("SWF password field needs explicit conversion".into());
    }
    if flags & 1 != 0 {
        field.font = Some(u16le(b, p)?);
        field.font_height = u16le(b, p + 2)? as f64;
        p += 4;
    }
    if flags & 0x8000 != 0 {
        let end = index_of(b, 0, p).ok_or("truncated SWF field")?;
        p = end + 1;
    }
    if flags & 4 != 0 {
        field.color = color(b, p, true)?;
        p += 4;
    }
    if flags & 2 != 0 {
        p += 2;
    }
    if flags & 0x2000 != 0 {
        field.align = byte(b, p)? as f64;
        field.left_margin = u16le(b, p + 1)? as f64;
        field.right_margin = u16le(b, p + 3)? as f64;
        field.indent = u16le(b, p + 5)? as f64;
        field.leading = i16le(b, p + 7)? as f64;
        p += 9;
    }
    let end = index_of(b, 0, p).unwrap_or(b.len());
    field.variable = decode_text(&b[p.min(b.len())..end], utf8);
    p = end + 1;
    if flags & 0x80 != 0 {
        let end = index_of(b, 0, p).unwrap_or(b.len());
        field.text = decode_text(&b[p.min(b.len())..end.max(p.min(b.len()))], utf8);
    }
    Ok((id, field))
}

/// The fixed HTML subset of authored field text, stripped to runs.
pub(super) fn parse_field_html(html: &str) -> R<(String, HashMap<String, String>)> {
    let mut attributes = HashMap::new();
    let mut out = String::new();
    let chars: Vec<char> = html.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '<' {
            let mut j = i + 1;
            if j < chars.len() && chars[j] == '/' {
                j += 1;
            }
            let start = j;
            while j < chars.len() && chars[j].is_ascii_alphabetic() {
                j += 1;
            }
            let tag: String = chars[start..j].iter().collect::<String>().to_lowercase();
            // `\b` after the tag name, then [^>]* and '>'.
            let boundary =
                j >= chars.len() || !(chars[j].is_ascii_alphanumeric() || chars[j] == '_');
            if matches!(tag.as_str(), "p" | "font" | "br") && boundary {
                if let Some(close) = chars[j..].iter().position(|&c| c == '>') {
                    let attrs: String = chars[j..j + close].iter().collect();
                    let mut rest = attrs.as_str();
                    while let Some(eq) = rest.find("=\"") {
                        let key_start = rest[..eq]
                            .rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                            .map(|k| k + 1)
                            .unwrap_or(0);
                        let key = &rest[key_start..eq];
                        let value_start = eq + 2;
                        let Some(value_end) = rest[value_start..].find('"') else {
                            break;
                        };
                        if !key.is_empty() {
                            attributes.insert(
                                key.to_lowercase(),
                                rest[value_start..value_start + value_end].to_string(),
                            );
                        }
                        rest = &rest[value_start + value_end + 1..];
                    }
                    if tag == "br" {
                        out.push('\r');
                    }
                    i = j + close + 1;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    if out.contains(['<', '>']) {
        return Err("unsupported SWF field markup".into());
    }
    Ok((out, attributes))
}


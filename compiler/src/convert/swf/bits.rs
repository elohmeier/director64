use super::R;

pub(super) fn u16le(b: &[u8], at: usize) -> R<usize> {
    b.get(at..at + 2)
        .map(|s| u16::from_le_bytes([s[0], s[1]]) as usize)
        .ok_or_else(|| "truncated SWF record".into())
}
pub(super) fn i16le(b: &[u8], at: usize) -> R<i64> {
    b.get(at..at + 2)
        .map(|s| i16::from_le_bytes([s[0], s[1]]) as i64)
        .ok_or_else(|| "truncated SWF record".into())
}
pub(super) fn u32le(b: &[u8], at: usize) -> R<usize> {
    b.get(at..at + 4)
        .map(|s| u32::from_le_bytes(s.try_into().unwrap()) as usize)
        .ok_or_else(|| "truncated SWF record".into())
}
pub(super) fn byte(b: &[u8], at: usize) -> R<u8> {
    b.get(at)
        .copied()
        .ok_or_else(|| "truncated SWF record".into())
}
pub(super) fn jmax(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.max(b)
    }
}
pub(super) fn jmin(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.min(b)
    }
}
/// `parseInt(value, 10)`: leading whitespace, a sign, then digits.
pub(super) fn parse_int(value: &str) -> f64 {
    let t = value.trim_start_matches(crate::convert::source::js_space);
    let (sign, digits) = match t.as_bytes().first() {
        Some(b'-') => (-1.0, &t[1..]),
        Some(b'+') => (1.0, &t[1..]),
        _ => (1.0, t),
    };
    let end = digits
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(digits.len());
    if end == 0 {
        f64::NAN
    } else {
        sign * digits[..end].parse::<f64>().unwrap()
    }
}
pub(super) fn index_of(b: &[u8], value: u8, from: usize) -> Option<usize> {
    b.get(from..)?
        .iter()
        .position(|&x| x == value)
        .map(|i| i + from)
}

pub(super) struct Bits<'a> {
    pub(super) bytes: &'a [u8],
    pub(super) bit: usize,
}

impl<'a> Bits<'a> {
    pub(super) fn new(bytes: &'a [u8], offset: usize) -> Self {
        Self {
            bytes,
            bit: offset * 8,
        }
    }
    pub(super) fn unsigned(&mut self, count: usize) -> R<f64> {
        if count > 32 || self.bit + count > self.bytes.len() * 8 {
            return Err("truncated SWF bit field".into());
        }
        let mut value = 0f64;
        for _ in 0..count {
            value = value * 2.0 + ((self.bytes[self.bit >> 3] >> (7 - (self.bit & 7))) & 1) as f64;
            self.bit += 1;
        }
        Ok(value)
    }
    pub(super) fn signed(&mut self, count: usize) -> R<f64> {
        let value = self.unsigned(count)?;
        Ok(if count > 0 && value >= 2f64.powi(count as i32 - 1) {
            value - 2f64.powi(count as i32)
        } else {
            value
        })
    }
    pub(super) fn fixed16(&mut self, count: usize) -> R<f64> {
        Ok(self.signed(count)? / 65536.0)
    }
    pub(super) fn align(&mut self) -> usize {
        self.bit = self.bit.div_ceil(8) * 8;
        self.bit / 8
    }
    pub(super) fn rect(&mut self) -> R<[f64; 4]> {
        let count = self.unsigned(5)? as usize;
        let r = [
            self.signed(count)?,
            self.signed(count)?,
            self.signed(count)?,
            self.signed(count)?,
        ];
        self.align();
        Ok(r)
    }
    pub(super) fn matrix(&mut self) -> R<Matrix> {
        let (mut a, mut d, mut b, mut c) = (1.0, 1.0, 0.0, 0.0);
        if self.unsigned(1)? != 0.0 {
            let n = self.unsigned(5)? as usize;
            a = self.fixed16(n)?;
            d = self.fixed16(n)?;
        }
        if self.unsigned(1)? != 0.0 {
            let n = self.unsigned(5)? as usize;
            b = self.fixed16(n)?;
            c = self.fixed16(n)?;
        }
        let n = self.unsigned(5)? as usize;
        let tx = self.signed(n)?;
        let ty = self.signed(n)?;
        self.align();
        Ok(Matrix { a, b, c, d, tx, ty })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Matrix {
    pub(super) a: f64,
    pub(super) b: f64,
    pub(super) c: f64,
    pub(super) d: f64,
    pub(super) tx: f64,
    pub(super) ty: f64,
}

pub(super) fn multiply(o: &Matrix, i: &Matrix) -> Matrix {
    Matrix {
        a: o.a * i.a + o.c * i.b,
        b: o.b * i.a + o.d * i.b,
        c: o.a * i.c + o.c * i.d,
        d: o.b * i.c + o.d * i.d,
        tx: o.a * i.tx + o.c * i.ty + o.tx,
        ty: o.b * i.tx + o.d * i.ty + o.ty,
    }
}


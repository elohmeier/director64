use serde_json::{Value, json};

use super::*;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum HelperValue {
    Text(String),
    Variable(String),
    Member(String, String),
    Add(Box<HelperValue>, Box<HelperValue>),
}

// Translate only a completely understood straight-line function. This is a
// semantic recognizer, not a name/hash exception: unrecognized operations
// remain in conversion evidence and therefore fail the capability check.
pub(super) fn numeric_helper(
    name: &str,
    parameters: &[String],
    body: &[u8],
    pool: &[String],
) -> Option<Value> {
    let mut p = 0;
    let mut stack = Vec::<HelperValue>::new();
    let mut result = None;
    while p < body.len() {
        let code = body[p];
        p += 1;
        if code == 0 {
            if p != body.len() {
                return None;
            }
            break;
        }
        let end = if code >= 128 {
            let n = u16le(body, p).ok()?;
            p += 2;
            p.checked_add(n)?
        } else {
            p
        };
        if end > body.len() {
            return None;
        }
        match code {
            0x96 => {
                while p < end {
                    let kind = body[p];
                    p += 1;
                    let text = match kind {
                        0 => {
                            let end_text = index_of(body, 0, p)?;
                            if end_text >= end {
                                return None;
                            }
                            let text = js::latin1(&body[p..end_text]);
                            p = end_text + 1;
                            text
                        }
                        8 => {
                            let index = *body.get(p)? as usize;
                            p += 1;
                            pool.get(index)?.clone()
                        }
                        9 => {
                            let index = u16le(body, p).ok()?;
                            p += 2;
                            pool.get(index)?.clone()
                        }
                        _ => return None,
                    };
                    if p > end {
                        return None;
                    }
                    stack.push(HelperValue::Text(text));
                }
            }
            0x1c => {
                let HelperValue::Text(name) = stack.pop()? else {
                    return None;
                };
                stack.push(HelperValue::Variable(name));
            }
            0x4e => {
                let HelperValue::Text(property) = stack.pop()? else {
                    return None;
                };
                let HelperValue::Variable(target) = stack.pop()? else {
                    return None;
                };
                stack.push(HelperValue::Member(target, property));
            }
            0x47 => {
                let right = stack.pop()?;
                let left = stack.pop()?;
                stack.push(HelperValue::Add(Box::new(left), Box::new(right)));
            }
            0x4f => {
                if result.is_some() {
                    return None;
                }
                let value = stack.pop()?;
                let HelperValue::Text(property) = stack.pop()? else {
                    return None;
                };
                let HelperValue::Variable(target) = stack.pop()? else {
                    return None;
                };
                let (operation, parameter) = match value {
                    HelperValue::Add(left, right) => {
                        if *left != HelperValue::Member(target.clone(), property.clone()) {
                            return None;
                        }
                        let HelperValue::Variable(parameter) = *right else {
                            return None;
                        };
                        (1, parameter)
                    }
                    HelperValue::Variable(parameter) => (2, parameter),
                    _ => return None,
                };
                let argument = parameters.iter().position(|p| p == &parameter)?;
                if argument > 255
                    || !matches!(
                        property.as_str(),
                        "_x" | "_y" | "_width" | "_height" | "_alpha" | "_rotation"
                    )
                {
                    return None;
                }
                result = Some(
                    json!({"name": name, "target": target, "property": property, "operation": operation, "argument": argument}),
                );
            }
            _ => return None,
        }
        p = end;
    }
    if stack.is_empty() { result } else { None }
}

pub(super) fn parse_actions(payload: &[u8]) -> R<(Vec<String>, bool, Vec<Value>, bool)> {
    if let Some((helpers, stop)) = helpers::lower(payload) {
        return Ok((vec!["ConvertedFunction".into()], stop, helpers, false));
    }
    let mut ops = Vec::new();
    let mut helpers = Vec::new();
    let mut pool = Vec::new();
    let (mut p, mut stop, mut top_level, mut fullscreen) = (0usize, false, true, false);
    while p < payload.len() {
        let code = payload[p];
        p += 1;
        if code == 0 {
            break;
        }
        let length = if code >= 0x80 {
            let n = u16le(payload, p)?;
            p += 2;
            n
        } else {
            0
        };
        let end = p
            .checked_add(length)
            .filter(|&end| end <= payload.len())
            .ok_or("truncated SWF action")?;
        if code == 0x07 && top_level {
            stop = true;
        }
        if code == 0x88 {
            let count = u16le(payload, p)?;
            let mut q = p + 2;
            pool.clear();
            for _ in 0..count {
                let z = index_of(payload, 0, q)
                    .filter(|&z| z < end)
                    .ok_or("truncated SWF constant pool")?;
                pool.push(js::latin1(&payload[q..z]));
                q = z + 1;
            }
            if q != end {
                return Err("trailing SWF constant pool bytes".into());
            }
        }
        if code == 0x9b || code == 0x8e {
            if length < 2 {
                return Err("truncated SWF function header".into());
            }
            let size = u16le(payload, end - 2)?;
            let body_end = end
                .checked_add(size)
                .filter(|&end| end <= payload.len())
                .ok_or("truncated SWF function body")?;
            let mut converted = false;
            if code == 0x9b && top_level {
                let z = index_of(payload, 0, p)
                    .filter(|&z| z + 3 <= end)
                    .ok_or("truncated SWF function name")?;
                let name = js::latin1(&payload[p..z]);
                let count = u16le(payload, z + 1)?;
                let mut q = z + 3;
                let mut parameters = Vec::new();
                for _ in 0..count {
                    let z = index_of(payload, 0, q)
                        .filter(|&z| z < end - 2)
                        .ok_or("truncated SWF function parameter")?;
                    parameters.push(js::latin1(&payload[q..z]));
                    q = z + 1;
                }
                if q != end - 2 {
                    return Err("trailing SWF function header bytes".into());
                }
                if !name.is_empty() {
                    if let Some(helper) =
                        numeric_helper(&name, &parameters, &payload[end..body_end], &pool)
                    {
                        helpers.push(helper);
                        converted = true;
                    }
                }
            }
            p = body_end;
            ops.push(
                if converted {
                    "ConvertedFunction"
                } else if code == 0x8e {
                    "DefineFunction2"
                } else {
                    "DefineFunction"
                }
                .to_string(),
            );
            continue;
        }
        if code == 0x83 && top_level && &payload[p..end] == b"FSCommand:fullscreen\0true\0" {
            fullscreen = true;
            ops.push("HostFullscreen".into());
        } else {
            ops.push(format!("0x{code:x}"));
        }
        if code == 0x9d || code == 0x99 {
            top_level = false;
        }
        p = end;
    }
    Ok((ops, stop, helpers, fullscreen))
}


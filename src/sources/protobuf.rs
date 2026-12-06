//! Leitura dos tipos de campo usados nos bancos locais do Antigravity.

pub enum Value<'a> {
    Integer(u64),
    Bytes(&'a [u8]),
    Fixed,
}

pub fn fields(mut buf: &[u8]) -> impl Iterator<Item = (u64, Value<'_>)> {
    std::iter::from_fn(move || {
        let (field, rest) = read_field(std::mem::take(&mut buf))?;
        buf = rest;
        Some(field)
    })
}

fn read_field(mut buf: &[u8]) -> Option<((u64, Value<'_>), &[u8])> {
    let key = varint(&mut buf)?;
    if key >> 3 == 0 {
        return None;
    }
    let value = match key & 7 {
        0 => Value::Integer(varint(&mut buf)?),
        2 => {
            let len = usize::try_from(varint(&mut buf)?).ok()?;
            let (bytes, rest) = buf.split_at_checked(len)?;
            buf = rest;
            Value::Bytes(bytes)
        }
        1 | 5 => {
            buf = buf.get(if key & 7 == 1 { 8.. } else { 4.. })?;
            Value::Fixed
        }
        _ => return None,
    };
    Some(((key >> 3, value), buf))
}

fn varint(buf: &mut &[u8]) -> Option<u64> {
    let mut value = 0;
    for shift in (0..64).step_by(7) {
        let (&byte, rest) = buf.split_first()?;
        *buf = rest;
        if shift == 63 && byte > 1 {
            return None;
        }
        value |= u64::from(byte & 0x7f) << shift;
        if byte < 0x80 {
            return Some(value);
        }
    }
    None
}

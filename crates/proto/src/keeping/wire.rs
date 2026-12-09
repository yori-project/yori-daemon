//! A message's fields as they are on the wire: each field's number and the
//! bytes it took, so what a release keeps whole, or doesn't know, is
//! written back as the very bytes it read.

/// One field of an encoded message.
pub(super) struct RawField<'a> {
    pub number: u32,
    /// The whole field: its tag, and its value as encoded.
    pub span: &'a [u8],
    /// A length-delimited field's contents (a message, a string, bytes or
    /// packed numbers); none for any other wire type.
    pub contents: Option<&'a [u8]>,
}

const VARINT: u64 = 0;
const SIXTY_FOUR_BIT: u64 = 1;
const LENGTH_DELIMITED: u64 = 2;
const THIRTY_TWO_BIT: u64 = 5;

/// Every field of `bytes`, in order. Groups, which proto3 never writes,
/// are refused.
pub(super) fn raw_fields(bytes: &[u8]) -> Result<Vec<RawField<'_>>, String> {
    let mut fields = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let start = at;
        let tag = read_varint(bytes, &mut at)?;
        let number = u32::try_from(tag >> 3).map_err(|_| "a field number past 32 bits".to_string())?;
        let contents = match tag & 0b111 {
            VARINT => read_varint(bytes, &mut at).map(|_| None)?,
            SIXTY_FOUR_BIT => take(bytes, &mut at, 8).map(|_| None)?,
            THIRTY_TWO_BIT => take(bytes, &mut at, 4).map(|_| None)?,
            LENGTH_DELIMITED => {
                let length = usize::try_from(read_varint(bytes, &mut at)?).map_err(|_| "a length past memory")?;
                Some(take(bytes, &mut at, length)?)
            }
            other => return Err(format!("field {number} has wire type {other}, which proto3 never writes")),
        };
        fields.push(RawField { number, span: &bytes[start..at], contents });
    }
    Ok(fields)
}

/// A length-delimited field: `number`'s tag, the length, then `contents`.
pub(super) fn delimited(number: u32, contents: &[u8]) -> Vec<u8> {
    let mut field = Vec::with_capacity(contents.len() + 10);
    write_varint(&mut field, (u64::from(number) << 3) | LENGTH_DELIMITED);
    write_varint(&mut field, contents.len() as u64);
    field.extend_from_slice(contents);
    field
}

fn read_varint(bytes: &[u8], at: &mut usize) -> Result<u64, String> {
    let mut value = 0u64;
    for shift in (0..64).step_by(7) {
        let byte = *bytes.get(*at).ok_or("cut short inside a number")?;
        *at += 1;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
    }
    Err("a number longer than ten bytes".to_string())
}

fn take<'a>(bytes: &'a [u8], at: &mut usize, length: usize) -> Result<&'a [u8], String> {
    let end = at.checked_add(length).filter(|end| *end <= bytes.len()).ok_or("cut short inside a field")?;
    let taken = &bytes[*at..end];
    *at = end;
    Ok(taken)
}

fn write_varint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push((value as u8 & 0x7f) | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

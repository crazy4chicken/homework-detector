//! Small dependency-free JSON decoder for canonical package artifacts.

use std::collections::BTreeMap;

use crate::DatasetError;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum JsonValue {
    Null,
    Bool(bool),
    Number(String),
    String(String),
    Array(Vec<JsonValue>),
    Object(BTreeMap<String, JsonValue>),
}

impl JsonValue {
    pub(crate) fn as_object(&self) -> Option<&BTreeMap<String, JsonValue>> {
        match self {
            Self::Object(value) => Some(value),
            _ => None,
        }
    }

    pub(crate) fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(value) => Some(value),
            _ => None,
        }
    }
}

fn invalid() -> DatasetError {
    DatasetError::InvalidInput("invalid_json")
}

struct Parser<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> Parser<'a> {
    fn skip_ws(&mut self) {
        while matches!(
            self.bytes.get(self.position),
            Some(b' ' | b'\n' | b'\r' | b'\t')
        ) {
            self.position += 1;
        }
    }

    fn byte(&self) -> Option<u8> {
        self.bytes.get(self.position).copied()
    }

    fn literal(&mut self, expected: &[u8]) -> Result<(), DatasetError> {
        if self
            .bytes
            .get(self.position..self.position + expected.len())
            != Some(expected)
        {
            return Err(invalid());
        }
        self.position += expected.len();
        Ok(())
    }

    fn hex4(&mut self) -> Result<u16, DatasetError> {
        let digits = self
            .bytes
            .get(self.position..self.position + 4)
            .ok_or_else(invalid)?;
        let digits = std::str::from_utf8(digits).map_err(|_| invalid())?;
        let value = u16::from_str_radix(digits, 16).map_err(|_| invalid())?;
        self.position += 4;
        Ok(value)
    }

    fn string(&mut self) -> Result<String, DatasetError> {
        if self.byte() != Some(b'"') {
            return Err(invalid());
        }
        self.position += 1;
        let mut output = Vec::new();
        loop {
            let byte = self.byte().ok_or_else(invalid)?;
            self.position += 1;
            match byte {
                b'"' => {
                    return String::from_utf8(output).map_err(|_| invalid());
                }
                b'\\' => {
                    let escaped = self.byte().ok_or_else(invalid)?;
                    self.position += 1;
                    match escaped {
                        b'"' | b'\\' | b'/' => output.push(escaped),
                        b'b' => output.push(8),
                        b'f' => output.push(12),
                        b'n' => output.push(b'\n'),
                        b'r' => output.push(b'\r'),
                        b't' => output.push(b'\t'),
                        b'u' => {
                            let first = self.hex4()?;
                            let scalar = if (0xD800..=0xDBFF).contains(&first) {
                                if self.byte() != Some(b'\\') {
                                    return Err(invalid());
                                }
                                self.position += 1;
                                if self.byte() != Some(b'u') {
                                    return Err(invalid());
                                }
                                self.position += 1;
                                let second = self.hex4()?;
                                if !(0xDC00..=0xDFFF).contains(&second) {
                                    return Err(invalid());
                                }
                                0x10000
                                    + ((u32::from(first) - 0xD800) << 10)
                                    + (u32::from(second) - 0xDC00)
                            } else {
                                u32::from(first)
                            };
                            let character = char::from_u32(scalar).ok_or_else(invalid)?;
                            let mut buffer = [0u8; 4];
                            output.extend_from_slice(character.encode_utf8(&mut buffer).as_bytes());
                        }
                        _ => return Err(invalid()),
                    }
                }
                0x00..=0x1F => return Err(invalid()),
                _ => output.push(byte),
            }
        }
    }

    fn number(&mut self) -> Result<String, DatasetError> {
        let start = self.position;
        if self.byte() == Some(b'-') {
            self.position += 1;
        }
        match self.byte() {
            Some(b'0') => self.position += 1,
            Some(b'1'..=b'9') => {
                while matches!(self.byte(), Some(b'0'..=b'9')) {
                    self.position += 1;
                }
            }
            _ => return Err(invalid()),
        }
        if self.byte() == Some(b'.') {
            self.position += 1;
            if !matches!(self.byte(), Some(b'0'..=b'9')) {
                return Err(invalid());
            }
            while matches!(self.byte(), Some(b'0'..=b'9')) {
                self.position += 1;
            }
        }
        if matches!(self.byte(), Some(b'e' | b'E')) {
            self.position += 1;
            if matches!(self.byte(), Some(b'+' | b'-')) {
                self.position += 1;
            }
            if !matches!(self.byte(), Some(b'0'..=b'9')) {
                return Err(invalid());
            }
            while matches!(self.byte(), Some(b'0'..=b'9')) {
                self.position += 1;
            }
        }
        std::str::from_utf8(&self.bytes[start..self.position])
            .map(str::to_owned)
            .map_err(|_| invalid())
    }

    fn value(&mut self, depth: usize) -> Result<JsonValue, DatasetError> {
        if depth > 64 {
            return Err(invalid());
        }
        self.skip_ws();
        match self.byte().ok_or_else(invalid)? {
            b'n' => {
                self.literal(b"null")?;
                Ok(JsonValue::Null)
            }
            b't' => {
                self.literal(b"true")?;
                Ok(JsonValue::Bool(true))
            }
            b'f' => {
                self.literal(b"false")?;
                Ok(JsonValue::Bool(false))
            }
            b'"' => Ok(JsonValue::String(self.string()?)),
            b'-' | b'0'..=b'9' => Ok(JsonValue::Number(self.number()?)),
            b'[' => {
                self.position += 1;
                let mut values = Vec::new();
                self.skip_ws();
                if self.byte() == Some(b']') {
                    self.position += 1;
                    return Ok(JsonValue::Array(values));
                }
                loop {
                    values.push(self.value(depth + 1)?);
                    self.skip_ws();
                    let separator = self.byte().ok_or_else(invalid)?;
                    self.position += 1;
                    match separator {
                        b',' => {}
                        b']' => return Ok(JsonValue::Array(values)),
                        _ => return Err(invalid()),
                    }
                }
            }
            b'{' => {
                self.position += 1;
                let mut object = BTreeMap::new();
                self.skip_ws();
                if self.byte() == Some(b'}') {
                    self.position += 1;
                    return Ok(JsonValue::Object(object));
                }
                loop {
                    self.skip_ws();
                    let key = self.string()?;
                    self.skip_ws();
                    if self.byte() != Some(b':') {
                        return Err(invalid());
                    }
                    self.position += 1;
                    let value = self.value(depth + 1)?;
                    if object.insert(key, value).is_some() {
                        return Err(invalid());
                    }
                    self.skip_ws();
                    let separator = self.byte().ok_or_else(invalid)?;
                    self.position += 1;
                    match separator {
                        b',' => {}
                        b'}' => return Ok(JsonValue::Object(object)),
                        _ => return Err(invalid()),
                    }
                }
            }
            _ => Err(invalid()),
        }
    }
}

pub(crate) fn parse_json_bytes(bytes: &[u8]) -> Result<JsonValue, DatasetError> {
    if std::str::from_utf8(bytes).is_err() {
        return Err(DatasetError::InvalidInput("invalid_utf8"));
    }
    let mut parser = Parser { bytes, position: 0 };
    let value = parser.value(0)?;
    parser.skip_ws();
    if parser.position != bytes.len() {
        return Err(invalid());
    }
    Ok(value)
}

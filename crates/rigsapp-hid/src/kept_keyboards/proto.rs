//! Just enough of Protocol Buffers for Wooting's messages: a message is a list of numbered
//! fields. Those Rigsapp does not know are kept, in their order.

use crate::logitech_hidpp20::Error;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Number(u64),
    Bytes(Vec<u8>),
    /// A number of a fixed size, with its wire type: Rigsapp uses none.
    Fixed(u8, Vec<u8>),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Message(pub Vec<(u32, Value)>);

const TOO_SHORT: Error = Error::Malformed("a message of the keyboard is cut short");

/// A number of variable length, and what follows it.
fn varint(bytes: &[u8]) -> Result<(u64, &[u8]), Error> {
    let mut value = 0u64;
    for (at, byte) in bytes.iter().enumerate().take(10) {
        value |= u64::from(byte & 0x7F) << (7 * at);
        if byte & 0x80 == 0 {
            return Ok((value, &bytes[at + 1..]));
        }
    }
    Err(TOO_SHORT)
}

fn put_varint(bytes: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        bytes.push(value.to_le_bytes()[0] | 0x80);
        value >>= 7;
    }
    bytes.push(value.to_le_bytes()[0]);
}

impl Message {
    pub fn read(mut bytes: &[u8]) -> Result<Self, Error> {
        let mut fields = Vec::new();
        while !bytes.is_empty() {
            let (tag, rest) = varint(bytes)?;
            let number = u32::try_from(tag >> 3).map_err(|_| TOO_SHORT)?;
            let wire = tag.to_le_bytes()[0] & 7;
            let (len, rest) = match wire {
                0 => {
                    let (value, rest) = varint(rest)?;
                    fields.push((number, Value::Number(value)));
                    bytes = rest;
                    continue;
                }
                1 => (8, rest),
                2 => {
                    let (len, rest) = varint(rest)?;
                    (usize::try_from(len).map_err(|_| TOO_SHORT)?, rest)
                }
                5 => (4, rest),
                _ => {
                    return Err(Error::Malformed(
                        "a message of the keyboard has a field of unknown shape",
                    ));
                }
            };
            let (value, rest) = rest.split_at_checked(len).ok_or(TOO_SHORT)?;
            fields.push((
                number,
                if wire == 2 {
                    Value::Bytes(value.to_vec())
                } else {
                    Value::Fixed(wire, value.to_vec())
                },
            ));
            bytes = rest;
        }
        Ok(Self(fields))
    }

    pub fn bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        for (number, value) in &self.0 {
            let tag = |wire: u8| u64::from(*number) << 3 | u64::from(wire);
            match value {
                Value::Number(value) => {
                    put_varint(&mut bytes, tag(0));
                    put_varint(&mut bytes, *value);
                }
                Value::Bytes(value) => {
                    put_varint(&mut bytes, tag(2));
                    put_varint(&mut bytes, value.len() as u64);
                    bytes.extend(value);
                }
                Value::Fixed(wire, value) => {
                    put_varint(&mut bytes, tag(*wire));
                    bytes.extend(value);
                }
            }
        }
        bytes
    }

    /// A number; one that is 0 may be absent.
    pub fn number(&self, field: u32) -> Option<u64> {
        self.0.iter().rev().find_map(|(number, value)| match value {
            Value::Number(value) if *number == field => Some(*value),
            _ => None,
        })
    }

    pub fn number_or_zero(&self, field: u32) -> u64 {
        self.number(field).unwrap_or(0)
    }

    pub fn is_on(&self, field: u32) -> bool {
        self.number_or_zero(field) != 0
    }

    pub fn has(&self, field: u32) -> bool {
        self.0.iter().any(|(number, _)| *number == field)
    }

    /// The messages in this field, in order.
    pub fn messages(&self, field: u32) -> Result<Vec<Self>, Error> {
        self.0
            .iter()
            .filter_map(|(number, value)| match value {
                Value::Bytes(bytes) if *number == field => Some(Self::read(bytes)),
                _ => None,
            })
            .collect()
    }

    pub fn message(&self, field: u32) -> Result<Option<Self>, Error> {
        Ok(self.messages(field)?.pop())
    }

    /// The numbers of a repeated field, together or one by one.
    pub fn numbers(&self, field: u32) -> Result<Vec<u64>, Error> {
        let mut numbers = Vec::new();
        for (number, value) in &self.0 {
            match value {
                Value::Number(value) if *number == field => numbers.push(*value),
                Value::Bytes(bytes) if *number == field => {
                    let mut bytes = bytes.as_slice();
                    while !bytes.is_empty() {
                        let (value, rest) = varint(bytes)?;
                        numbers.push(value);
                        bytes = rest;
                    }
                }
                _ => {}
            }
        }
        Ok(numbers)
    }

    /// Sets a field that is there once, at its place.
    pub fn set(&mut self, field: u32, value: Value) {
        match self.0.iter_mut().find(|(number, _)| *number == field) {
            Some((_, known)) => *known = value,
            None => {
                let at = self.0.iter().position(|(number, _)| *number > field);
                self.0.insert(at.unwrap_or(self.0.len()), (field, value));
            }
        }
    }

    pub fn set_number(&mut self, field: u32, value: u64) {
        self.set(field, Value::Number(value));
    }

    pub fn set_message(&mut self, field: u32, message: &Self) {
        self.set(field, Value::Bytes(message.bytes()));
    }

    pub fn push_message(&mut self, field: u32, message: &Self) {
        self.0.push((field, Value::Bytes(message.bytes())));
    }

    pub fn remove(&mut self, field: u32) {
        self.0.retain(|(number, _)| *number != field);
    }

    /// A message made of these numbers.
    pub fn of_numbers(numbers: &[(u32, u64)]) -> Self {
        Self(
            numbers
                .iter()
                .map(|&(field, value)| (field, Value::Number(value)))
                .collect(),
        )
    }

    /// The numbers of a repeated field, together.
    pub fn push_packed(&mut self, field: u32, numbers: impl IntoIterator<Item = u64>) {
        let mut bytes = Vec::new();
        for number in numbers {
            put_varint(&mut bytes, number);
        }
        self.0.push((field, Value::Bytes(bytes)));
    }
}

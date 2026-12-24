//! Talking to the dish and the router: gRPC-web over plain HTTP, with just
//! enough protobuf to read the fields that are used.
//!
//! SpaceX publishes neither the protocol nor any promises about it. The field
//! numbers come from the devices' own reflection service, as collected by
//! Dishylink (<https://github.com/DaveyHert/dishylink>, MIT). Anything missing
//! or unknown reads as empty.

use std::time::Duration;

use reqwest::Client;

const TIMEOUT: Duration = Duration::from_secs(5);
/// The longest reply, the router's history, has about 360 kB.
const MAX_REPLY: usize = 4 << 20;

/// Requests, by their field number in `SpaceX.API.Device.Request`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    Status = 1004,
    History = 1007,
    RadioStats = 1036,
    ObstructionMap = 2008,
}

#[derive(Debug, Clone, Copy)]
enum Value<'a> {
    Number(u64),
    Fixed32(u32),
    Fixed64(u64),
    Bytes(&'a [u8]),
}

/// A decoded message that can be asked for its fields by number.
#[derive(Debug, Clone, Default)]
pub struct Message<'a>(Vec<(u32, Value<'a>)>);

fn varint(bytes: &mut &[u8]) -> Option<u64> {
    let mut value = 0u64;
    for shift in (0..64).step_by(7) {
        let (first, rest) = bytes.split_first()?;
        *bytes = rest;
        value |= u64::from(first & 0x7f) << shift;
        if first & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

fn take<'a>(bytes: &mut &'a [u8], count: usize) -> Option<&'a [u8]> {
    if bytes.len() < count {
        return None;
    }
    let (head, rest) = bytes.split_at(count);
    *bytes = rest;
    Some(head)
}

impl<'a> Message<'a> {
    pub fn parse(mut bytes: &'a [u8]) -> Option<Self> {
        let mut fields = Vec::new();
        while !bytes.is_empty() {
            let key = varint(&mut bytes)?;
            let value = match key & 7 {
                0 => Value::Number(varint(&mut bytes)?),
                1 => Value::Fixed64(u64::from_le_bytes(take(&mut bytes, 8)?.try_into().ok()?)),
                2 => {
                    let length = usize::try_from(varint(&mut bytes)?).ok()?;
                    Value::Bytes(take(&mut bytes, length)?)
                }
                5 => Value::Fixed32(u32::from_le_bytes(take(&mut bytes, 4)?.try_into().ok()?)),
                _ => return None,
            };
            fields.push((u32::try_from(key >> 3).ok()?, value));
        }
        Some(Self(fields))
    }

    fn last(&self, field: u32) -> Option<Value<'a>> {
        let found = self.0.iter().rev().find(|(number, _)| *number == field);
        found.map(|(_, value)| *value)
    }

    pub fn has(&self, field: u32) -> bool {
        self.last(field).is_some()
    }

    pub fn number(&self, field: u32) -> u64 {
        match self.last(field) {
            Some(Value::Number(value) | Value::Fixed64(value)) => value,
            Some(Value::Fixed32(value)) => value.into(),
            _ => 0,
        }
    }

    pub fn flag(&self, field: u32) -> bool {
        self.number(field) != 0
    }

    /// A float or double, unless it is missing or not a number.
    pub fn real(&self, field: u32) -> Option<f64> {
        let value = match self.last(field)? {
            Value::Fixed32(bits) => f64::from(f32::from_bits(bits)),
            Value::Fixed64(bits) => f64::from_bits(bits),
            _ => return None,
        };
        value.is_finite().then_some(value)
    }

    pub fn text(&self, field: u32) -> String {
        match self.last(field) {
            Some(Value::Bytes(bytes)) => String::from_utf8_lossy(bytes).into_owned(),
            _ => String::new(),
        }
    }

    pub fn message(&self, field: u32) -> Message<'a> {
        match self.last(field) {
            Some(Value::Bytes(bytes)) => Self::parse(bytes).unwrap_or_default(),
            _ => Self::default(),
        }
    }

    pub fn messages(&self, field: u32) -> Vec<Message<'a>> {
        self.0
            .iter()
            .filter(|(number, _)| *number == field)
            .filter_map(|(_, value)| match value {
                Value::Bytes(bytes) => Self::parse(bytes),
                _ => None,
            })
            .collect()
    }

    /// A list of floats, whichever way it was packed.
    pub fn reals(&self, field: u32) -> Vec<f32> {
        let mut out = Vec::new();
        for (number, value) in &self.0 {
            match value {
                Value::Bytes(bytes) if *number == field => out.extend(
                    bytes
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|chunk| f32::from_le_bytes(*chunk)),
                ),
                Value::Fixed32(bits) if *number == field => out.push(f32::from_bits(*bits)),
                _ => {}
            }
        }
        out
    }

    /// The numbers of the flags that are set.
    pub fn flags(&self) -> Vec<u32> {
        self.0
            .iter()
            .filter(|(_, value)| matches!(value, Value::Number(1)))
            .map(|(number, _)| *number)
            .collect()
    }
}

/// Ask a device something. Returns the bytes of its `Response` message.
pub async fn ask(client: &Client, address: &str, ask: Ask) -> Option<Vec<u8>> {
    // An empty submessage under the request's number.
    let mut key = (u64::from(ask as u32) << 3) | 2;
    let mut message = Vec::new();
    while key > 0x7f {
        message.push(key as u8 | 0x80);
        key >>= 7;
    }
    message.extend([key as u8, 0]);
    let mut body = vec![0, 0, 0, 0, message.len() as u8];
    body.extend(message);
    let mut response = client
        .post(format!("http://{address}/SpaceX.API.Device.Device/Handle"))
        .header("content-type", "application/grpc-web+proto")
        .header("x-grpc-web", "1")
        .timeout(TIMEOUT)
        .body(body)
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?;
    let mut reply = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        reply.extend_from_slice(&chunk);
        if reply.len() > MAX_REPLY {
            return None;
        }
    }
    first_frame(&reply).map(<[u8]>::to_vec)
}

/// The first data frame of a gRPC-web body; trailers have the top bit set.
fn first_frame(mut body: &[u8]) -> Option<&[u8]> {
    while body.len() >= 5 {
        let head = take(&mut body, 5)?;
        let length = u32::from_be_bytes(head[1..5].try_into().ok()?) as usize;
        let frame = take(&mut body, length)?;
        if head[0] & 0x80 == 0 {
            return Some(frame);
        }
    }
    None
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Builds messages for tests.
    #[derive(Default, Clone)]
    pub struct Build(pub Vec<u8>);

    impl Build {
        fn raw(&mut self, mut value: u64) {
            while value > 0x7f {
                self.0.push(value as u8 | 0x80);
                value >>= 7;
            }
            self.0.push(value as u8);
        }

        pub fn number(mut self, field: u32, value: u64) -> Self {
            self.raw(u64::from(field) << 3);
            self.raw(value);
            self
        }

        pub fn real(mut self, field: u32, value: f32) -> Self {
            self.raw((u64::from(field) << 3) | 5);
            self.0.extend(value.to_le_bytes());
            self
        }

        pub fn bytes(mut self, field: u32, value: &[u8]) -> Self {
            self.raw((u64::from(field) << 3) | 2);
            self.raw(value.len() as u64);
            self.0.extend(value);
            self
        }

        pub fn message(self, field: u32, value: Build) -> Self {
            self.bytes(field, &value.0)
        }

        pub fn reals(self, field: u32, values: &[f32]) -> Self {
            let bytes = values.iter().flat_map(|v| v.to_le_bytes());
            let bytes = bytes.collect::<Vec<_>>();
            self.bytes(field, &bytes)
        }
    }

    #[test]
    fn reads_fields_and_forgives_what_is_missing() {
        let built = Build::default()
            .number(1, 300)
            .real(2, 1.5)
            .bytes(3, b"hi")
            .message(1004, Build::default().number(7, 1).number(9, 0))
            .reals(5, &[1.0, 2.0])
            .real(6, f32::NAN);
        let message = Message::parse(&built.0).unwrap();
        assert_eq!(message.number(1), 300);
        assert_eq!(message.real(2), Some(1.5));
        assert_eq!(message.text(3), "hi");
        assert_eq!(message.message(1004).flags(), [7]);
        assert_eq!(message.reals(5), [1.0, 2.0]);
        assert_eq!(message.real(6), None);
        assert_eq!(message.number(99), 0);
        assert!(message.message(99).text(1).is_empty());
    }

    #[test]
    fn broken_bytes_are_refused() {
        assert!(Message::parse(&[0x0a, 0xff]).is_none());
        assert!(Message::parse(&[0xff; 12]).is_none());
        assert!(first_frame(&[0, 0, 0, 0, 9, 1]).is_none());
        assert_eq!(
            first_frame(&[0x80, 0, 0, 0, 1, 7, 0, 0, 0, 0, 1, 8]),
            Some(&[8u8][..])
        );
    }
}

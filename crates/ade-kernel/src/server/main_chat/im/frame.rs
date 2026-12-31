//! Frames of the Feishu long connection (`pbbp2.Frame`), as in the official SDK.

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Frame {
    pub(super) seq_id: u64,
    pub(super) log_id: u64,
    pub(super) service: u64,
    /// 0 is control (ping, pong), 1 is data.
    pub(super) method: u64,
    pub(super) headers: Vec<(String, String)>,
    pub(super) payload_encoding: Option<String>,
    pub(super) payload_type: Option<String>,
    pub(super) payload: Vec<u8>,
    pub(super) log_id_new: Option<String>,
}

fn put_varint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push((value as u8 & 0x7f) | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

fn put_number(out: &mut Vec<u8>, field: u64, value: u64) {
    put_varint(out, field << 3);
    put_varint(out, value);
}

fn put_bytes(out: &mut Vec<u8>, field: u64, value: &[u8]) {
    put_varint(out, field << 3 | 2);
    put_varint(out, value.len() as u64);
    out.extend_from_slice(value);
}

fn take_varint(raw: &mut &[u8]) -> Option<u64> {
    let mut value = 0u64;
    for shift in (0..64).step_by(7) {
        let (first, rest) = raw.split_first()?;
        *raw = rest;
        value |= u64::from(first & 0x7f) << shift;
        if first & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

enum Value<'a> {
    Number(u64),
    Bytes(&'a [u8]),
    Fixed,
}

fn take_field<'a>(raw: &mut &'a [u8]) -> Option<(u64, Value<'a>)> {
    let tag = take_varint(raw)?;
    let mut cut = |len: usize| {
        let (head, rest) = raw.split_at_checked(len)?;
        *raw = rest;
        Some(head)
    };
    let value = match tag & 7 {
        0 => Value::Number(take_varint(raw)?),
        1 => cut(8).map(|_| Value::Fixed)?,
        2 => {
            let len = usize::try_from(take_varint(raw)?).ok()?;
            let (head, rest) = raw.split_at_checked(len)?;
            *raw = rest;
            Value::Bytes(head)
        }
        5 => cut(4).map(|_| Value::Fixed)?,
        _ => return None,
    };
    Some((tag >> 3, value))
}

fn text(raw: &[u8]) -> String {
    String::from_utf8_lossy(raw).into_owned()
}

impl Frame {
    pub(super) fn ping(service: u64) -> Self {
        Self {
            service,
            headers: vec![("type".to_string(), "ping".to_string())],
            ..Self::default()
        }
    }

    pub(super) fn header(&self, key: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    pub(super) fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        put_number(&mut out, 1, self.seq_id);
        put_number(&mut out, 2, self.log_id);
        put_number(&mut out, 3, self.service);
        put_number(&mut out, 4, self.method);
        for (key, value) in &self.headers {
            let mut header = Vec::new();
            put_bytes(&mut header, 1, key.as_bytes());
            put_bytes(&mut header, 2, value.as_bytes());
            put_bytes(&mut out, 5, &header);
        }
        if let Some(v) = &self.payload_encoding {
            put_bytes(&mut out, 6, v.as_bytes());
        }
        if let Some(v) = &self.payload_type {
            put_bytes(&mut out, 7, v.as_bytes());
        }
        if !self.payload.is_empty() {
            put_bytes(&mut out, 8, &self.payload);
        }
        if let Some(v) = &self.log_id_new {
            put_bytes(&mut out, 9, v.as_bytes());
        }
        out
    }

    /// `None` when `raw` is not a frame.
    pub(super) fn decode(mut raw: &[u8]) -> Option<Self> {
        let mut frame = Self::default();
        while !raw.is_empty() {
            match take_field(&mut raw)? {
                (1, Value::Number(v)) => frame.seq_id = v,
                (2, Value::Number(v)) => frame.log_id = v,
                (3, Value::Number(v)) => frame.service = v,
                (4, Value::Number(v)) => frame.method = v,
                (5, Value::Bytes(mut header)) => {
                    let (mut key, mut value) = (String::new(), String::new());
                    while !header.is_empty() {
                        match take_field(&mut header)? {
                            (1, Value::Bytes(v)) => key = text(v),
                            (2, Value::Bytes(v)) => value = text(v),
                            _ => {}
                        }
                    }
                    frame.headers.push((key, value));
                }
                (6, Value::Bytes(v)) => frame.payload_encoding = Some(text(v)),
                (7, Value::Bytes(v)) => frame.payload_type = Some(text(v)),
                (8, Value::Bytes(v)) => frame.payload = v.to_vec(),
                (9, Value::Bytes(v)) => frame.log_id_new = Some(text(v)),
                _ => {}
            }
        }
        Some(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_survives_the_way_there_and_back() {
        let frame = Frame {
            seq_id: 7,
            log_id: u64::MAX,
            service: 33_554_678,
            method: 1,
            headers: vec![("type".into(), "event".into()), ("message_id".into(), "消息".into())],
            payload_encoding: None,
            payload_type: Some("json".into()),
            payload: vec![0, 255, 128],
            log_id_new: Some("x".into()),
        };
        assert_eq!(Frame::decode(&frame.encode()).unwrap(), frame);
        // Bytes of the official encoder for a ping of service 1.
        let ping = [
            8, 0, 16, 0, 24, 1, 32, 0, 42, 12, 10, 4, b't', b'y', b'p', b'e', 18, 4, b'p', b'i',
            b'n', b'g',
        ];
        assert_eq!(Frame::ping(1).encode(), ping);
    }

    #[test]
    fn broken_input_is_refused() {
        assert_eq!(Frame::decode(&[0x42, 0xff]), None);
        assert_eq!(Frame::decode(&[0xff; 12]), None);
        assert_eq!(Frame::decode(&[0x0b]), None);
    }
}

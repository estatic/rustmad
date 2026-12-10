//! Serial framing of the Meshtastic stream API: `0x94 0xC3`, the length as u16 big-endian
//! (at most 512), then the protobuf. The firmware also prints its log on the same line:
//! bytes outside a frame are skipped.

pub const START1: u8 = 0x94;
pub const START2: u8 = 0xC3;
/// Largest payload the firmware sends or accepts.
pub const MAX_LEN: usize = 512;

pub fn encode(payload: &[u8]) -> Vec<u8> {
    let n = payload.len().min(MAX_LEN) as u16;
    let mut out = Vec::with_capacity(4 + payload.len());
    out.extend_from_slice(&[START1, START2, (n >> 8) as u8, n as u8]);
    out.extend_from_slice(&payload[..n as usize]);
    out
}

/// Finds frames in a byte stream.
#[derive(Default)]
pub struct Decoder {
    buf: Vec<u8>,
}

impl Decoder {
    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// Bytes held for a frame not complete yet.
    pub fn buffered(&self) -> usize {
        self.buf.len()
    }

    /// The next whole frame, if there is one. Log text and false headers are dropped.
    pub fn next_frame(&mut self) -> Option<Vec<u8>> {
        loop {
            match self.buf.windows(2).position(|w| w == [START1, START2]) {
                None => {
                    // Keep a last 0x94: it may start a header.
                    let keep = usize::from(self.buf.last() == Some(&START1));
                    self.buf.drain(..self.buf.len() - keep);
                    return None;
                }
                Some(i) => {
                    self.buf.drain(..i);
                }
            }
            if self.buf.len() < 4 {
                return None;
            }
            let n = usize::from(self.buf[2]) << 8 | usize::from(self.buf[3]);
            if n > MAX_LEN {
                // Not a real header: look for the next one after it.
                self.buf.drain(..2);
                continue;
            }
            if self.buf.len() < 4 + n {
                return None;
            }
            let frame = self.buf[4..4 + n].to_vec();
            self.buf.drain(..4 + n);
            return Some(frame);
        }
    }
}

//! NVKV, the key/value encoding GSP-RM 620 uses for its init handshake.
//!
//! `GMCAPI_CMD_GSP_INIT` sends the system info as NVKV and gets the static info back as NVKV
//! (reports/r620-gsp-ada/PLAN.md, M2). This is NVIDIA's encoder (the inline helpers of
//! `src/nvidia/inc/libraries/nvkv/nvkv.h`) and decoder (`src/nvidia/src/libraries/nvkv/nvkv.c`) at
//! open-gpu-kernel-modules 620.73.04, word for word. `nvkv_tests.rs` replays what that code, compiled
//! unmodified, wrote and decoded (`tools/oracle_nvkv620.py` -> `nvkv_vectors.rs`).
//!
//! The stream is little-endian 64-bit words. An instruction word is
//! `count/imm32 [63:32] | opcode [31:28] | index [27:16] | key [15:0]`; SEQ and ARRAY instructions are
//! followed by their values, padded with zeros to the next word.
//!
//! Two deliberate differences from the C, both where the C would touch memory outside its buffer: the encoder
//! limit is clamped to the buffer, and the decoder refuses a buffer shorter than `max_count` words.

use core::hint::black_box;

pub const OPCODE_IMM32: u64 = 0x0;
pub const OPCODE_SEQ32: u64 = 0x1;
pub const OPCODE_SEQ64: u64 = 0x2;
pub const OPCODE_ARRAY8: u64 = 0x3;
pub const OPCODE_ARRAY32: u64 = 0x4;
pub const OPCODE_ARRAY64: u64 = 0x5;

/// `NVKV_VALUE_TYPE_*`.
pub const VALUE_TYPE_U8: u32 = 0;
pub const VALUE_TYPE_U32: u32 = 2;
pub const VALUE_TYPE_U64: u32 = 3;

/// `NVKV_KEY_COUNT` / `NVKV_KEY_IMM32`: every field masked to its width (`REF_NUM64`).
pub const fn instruction(opcode: u64, idx: u64, key: u64, count: u64) -> u64 {
    ((count & 0xffff_ffff) << 32) | ((opcode & 0xf) << 28) | ((idx & 0xfff) << 16) | (key & 0xffff)
}

fn word_at(b: &[u8], w: u64) -> Option<u64> {
    let off = usize::try_from(w).ok()?.checked_mul(8)?;
    let s = b.get(off..off.checked_add(8)?)?;
    let mut x = 0u64;
    for (i, &v) in s.iter().enumerate() {
        x |= u64::from(v) << (8 * i);
    }
    Some(x)
}

/// An encoding context (`NVKVContext`): `NVKV_BEGIN` .. `NVKV_END`.
pub struct Encoder<'a> {
    buf: Option<&'a mut [u8]>,
    index: u64,
    limit: u64,
}

/// A SEQ32/SEQ64 op with a value count other than 1 to 4 (the `NVKV_SET_SEQ*_nU` macros that exist).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BadSeqLen;

impl<'a> Encoder<'a> {
    /// `nvkvBegin`: `buf` None counts words without writing (the C passes NULL). `limit` is in words.
    pub fn begin(buf: Option<&'a mut [u8]>, start: u64, limit: u64) -> Self {
        let limit = match &buf {
            Some(b) => limit.min((b.len() / 8) as u64),
            None => 0,
        };
        Self {
            buf,
            index: start,
            limit,
        }
    }

    /// `nvkvEnd`: the word index after the last instruction, whether or not it fitted.
    pub fn end(self) -> u64 {
        self.index
    }

    /// The current word index.
    pub fn index(&self) -> u64 {
        self.index
    }

    /// Whether every instruction so far was written (the index never passed the limit).
    pub fn fitted(&self) -> bool {
        self.index <= self.limit
    }

    fn fits(&self, words: u64) -> bool {
        self.index.wrapping_add(words) <= self.limit
    }

    fn put(&mut self, at: u64, w: u64) {
        let Some(b) = self.buf.as_deref_mut() else {
            return;
        };
        let Some(off) = usize::try_from(at).ok().and_then(|a| a.checked_mul(8)) else {
            return;
        };
        let Some(s) = off.checked_add(8).and_then(|e| b.get_mut(off..e)) else {
            return;
        };
        for (i, d) in s.iter_mut().enumerate() {
            *d = black_box((w >> (8 * i)) as u8);
        }
    }

    /// Writes `bytes` from word `at`, then zeros to the end of `words` words.
    fn put_bytes(&mut self, at: u64, bytes: impl Iterator<Item = u8>, words: u64) {
        let Some(b) = self.buf.as_deref_mut() else {
            return;
        };
        let Some(off) = usize::try_from(at).ok().and_then(|a| a.checked_mul(8)) else {
            return;
        };
        let Some(len) = usize::try_from(words).ok().and_then(|w| w.checked_mul(8)) else {
            return;
        };
        let Some(s) = off.checked_add(len).and_then(|e| b.get_mut(off..e)) else {
            return;
        };
        let mut src = bytes;
        for d in s.iter_mut() {
            *d = black_box(src.next().unwrap_or(0));
        }
    }

    /// `NVKV_SET_DATA` (`nvkvSetData`).
    pub fn set_data(&mut self, data: u64) {
        if self.fits(1) {
            self.put(self.index, data);
        }
        self.index = self.index.wrapping_add(1);
    }

    /// `NVKV_SET_SEQ32_{1,2,3,4}U` with keys `key`, `key + 1`, ...: one value is an IMM32, three values a SEQ32
    /// of count 3 with a zero fourth slot.
    pub fn set_seq32(&mut self, idx: u64, key: u64, d: &[u32]) -> Result<(), BadSeqLen> {
        let v = |i: usize| d.get(i).copied().map_or(0, u64::from);
        let (head, words) = match d.len() {
            1 => (instruction(OPCODE_IMM32, idx, key, v(0)), 1),
            2 => (instruction(OPCODE_SEQ32, idx, key, 2), 2),
            3 => (instruction(OPCODE_SEQ32, idx, key, 3), 3),
            4 => (instruction(OPCODE_SEQ32, idx, key, 4), 3),
            _ => return Err(BadSeqLen),
        };
        if self.fits(words) {
            self.put(self.index, head);
            if words > 1 {
                self.put(self.index.wrapping_add(1), v(0) | v(1) << 32);
            }
            if words > 2 {
                self.put(self.index.wrapping_add(2), v(2) | v(3) << 32);
            }
        }
        self.index = self.index.wrapping_add(words);
        Ok(())
    }

    /// `NVKV_SET_SEQ64_{1,2,3,4}U` with keys `key`, `key + 1`, ...
    pub fn set_seq64(&mut self, idx: u64, key: u64, d: &[u64]) -> Result<(), BadSeqLen> {
        if !(1..=4).contains(&d.len()) {
            return Err(BadSeqLen);
        }
        let n = d.len() as u64;
        if self.fits(1 + n) {
            self.put(self.index, instruction(OPCODE_SEQ64, idx, key, n));
            for (i, &x) in d.iter().enumerate() {
                self.put(self.index.wrapping_add(1 + i as u64), x);
            }
        }
        self.index = self.index.wrapping_add(1 + n);
        Ok(())
    }

    /// `NVKV_SET_ARRAY64`.
    pub fn set_array64(&mut self, idx: u64, key: u64, a: &[u64]) {
        let n = a.len() as u64;
        if self.fits(n.wrapping_add(1)) {
            self.put(self.index, instruction(OPCODE_ARRAY64, idx, key, n));
            for (i, &x) in a.iter().enumerate() {
                self.put(self.index.wrapping_add(1 + i as u64), x);
            }
        }
        self.index = self.index.wrapping_add(1).wrapping_add(n);
    }

    /// `NVKV_SET_ARRAY32`: the values, then zeros to the next word.
    pub fn set_array32(&mut self, idx: u64, key: u64, a: &[u32]) {
        let n = a.len() as u64;
        let words = (n * 4).div_ceil(8);
        if self.fits(words.wrapping_add(1)) {
            self.put(self.index, instruction(OPCODE_ARRAY32, idx, key, n));
            self.put_bytes(
                self.index.wrapping_add(1),
                a.iter().flat_map(|x| x.to_le_bytes()),
                words,
            );
        }
        self.index = self.index.wrapping_add(1).wrapping_add(words);
    }

    /// `NVKV_SET_ARRAY8` and `NVKV_SET_VALUE`: the bytes, then zeros to the next word.
    pub fn set_array8(&mut self, idx: u64, key: u64, a: &[u8]) {
        let n = a.len() as u64;
        let words = n.div_ceil(8);
        if self.fits(words.wrapping_add(1)) {
            self.put(self.index, instruction(OPCODE_ARRAY8, idx, key, n));
            self.put_bytes(self.index.wrapping_add(1), a.iter().copied(), words);
        }
        self.index = self.index.wrapping_add(1).wrapping_add(words);
    }

    /// `NVKV_SET_STRING8` / `NVKV_SET_STRING8_LEN` with `maxLength = s.len()`: an ARRAY8 of the string up to its
    /// first NUL (or all of `s`) plus one NUL, which the count includes.
    pub fn set_string8(&mut self, idx: u64, key: u64, s: &[u8]) {
        let len = s.iter().position(|&c| c == 0).unwrap_or(s.len());
        let size = len as u64 + 1;
        let words = size.div_ceil(8);
        if self.fits(words.wrapping_add(1)) {
            self.put(self.index, instruction(OPCODE_ARRAY8, idx, key, size));
            self.put_bytes(
                self.index.wrapping_add(1),
                s.iter().take(len).copied(),
                words,
            );
        }
        self.index = self.index.wrapping_add(1).wrapping_add(words);
    }
}

/// The values passed to the key handler (`NVKVValue`).
#[derive(Clone, Copy, Debug)]
pub struct Value<'a> {
    /// `VALUE_TYPE_U8`, `VALUE_TYPE_U32` or `VALUE_TYPE_U64`.
    pub ty: u32,
    /// 1 for IMM32 / SEQ32 / SEQ64, the element count for the ARRAY opcodes (may be 0).
    pub count: u32,
    /// Word index of the instruction being decoded.
    pub decode_index: u64,
    single: u64,
    data: &'a [u8],
}

impl<'a> Value<'a> {
    /// Element `i` widened to u64, whatever the type; None past `count`.
    pub fn get(&self, i: u32) -> Option<u64> {
        if i >= self.count {
            return None;
        }
        if self.data.is_empty() {
            return Some(self.single);
        }
        let i = i as usize;
        match self.ty {
            VALUE_TYPE_U8 => self.data.get(i).copied().map(u64::from),
            VALUE_TYPE_U32 => {
                word_at(self.data, i as u64 / 2).map(|x| (x >> (32 * (i % 2))) & 0xffff_ffff)
            }
            _ => word_at(self.data, i as u64),
        }
    }

    /// The single value of a scalar key (`_NVKV_VALIDATE_SINGLE_VALUE` minus the index check): count 1 and the
    /// expected type.
    pub fn single(&self, ty: u32) -> Option<u64> {
        if self.count != 1 || self.ty != ty {
            return None;
        }
        self.get(0)
    }

    /// The raw bytes of an ARRAY8 (`count` bytes), empty for the other types.
    pub fn bytes(&self) -> &'a [u8] {
        if self.ty == VALUE_TYPE_U8 {
            self.data.get(..self.count as usize).unwrap_or(&[])
        } else {
            &[]
        }
    }
}

/// Why `decode` stopped, with NVIDIA's status for each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeError {
    /// `NV_ERR_INVALID_ARGUMENT`: the buffer is shorter than `max_count` words.
    InvalidArgument,
    /// `NV_ERR_OUT_OF_RANGE`: an instruction's values run past `max_count`.
    OutOfRange,
    /// `NV_ERR_INVALID_COMMAND`: an opcode above ARRAY64.
    InvalidCommand,
}

impl DecodeError {
    pub const fn nv_status(self) -> u32 {
        match self {
            Self::InvalidArgument => 0x1f,
            Self::OutOfRange => 0x5b,
            Self::InvalidCommand => 0x24,
        }
    }
}

/// `nvkvDecode`: calls `handler(index, key, value)` for every key, in order; a handler that returns false ends
/// decoding with Ok. SEQ instructions call it once per value, with the key counting up.
pub fn decode(
    kv: &[u8],
    max_count: u32,
    mut handler: impl FnMut(u64, u64, &Value<'_>) -> bool,
) -> Result<(), DecodeError> {
    let max = u64::from(max_count);
    if ((kv.len() / 8) as u64) < max {
        return Err(DecodeError::InvalidArgument);
    }
    let words_from = |at: u64, n: u64| -> &[u8] {
        let off = at as usize * 8;
        kv.get(off..off + n as usize * 8).unwrap_or(&[])
    };
    let mut at = 0u64;
    while at < max {
        let decode_index = at;
        let w = word_at(kv, at).ok_or(DecodeError::InvalidArgument)?;
        at += 1;
        let mut key = w & 0xffff;
        let opcode = (w >> 28) & 0xf;
        let index = (w >> 16) & 0xfff;
        let count = w >> 32;
        let mut v = Value {
            ty: VALUE_TYPE_U32,
            count: 1,
            decode_index,
            single: 0,
            data: &[],
        };
        match opcode {
            OPCODE_IMM32 => {
                v.single = count;
                if !handler(index, key, &v) {
                    return Ok(());
                }
            }
            OPCODE_SEQ32 | OPCODE_SEQ64 => {
                let words = if opcode == OPCODE_SEQ32 {
                    (count * 4).div_ceil(8)
                } else {
                    count
                };
                if at + words > max {
                    return Err(DecodeError::OutOfRange);
                }
                let vals = words_from(at, words);
                if opcode == OPCODE_SEQ64 {
                    v.ty = VALUE_TYPE_U64;
                }
                for i in 0..count {
                    v.single = if opcode == OPCODE_SEQ32 {
                        word_at(vals, i / 2).map_or(0, |x| (x >> (32 * (i % 2))) & 0xffff_ffff)
                    } else {
                        word_at(vals, i).unwrap_or(0)
                    };
                    if !handler(index, key, &v) {
                        return Ok(());
                    }
                    key += 1;
                }
                at += words;
            }
            OPCODE_ARRAY8 | OPCODE_ARRAY32 | OPCODE_ARRAY64 => {
                let (ty, words) = match opcode {
                    OPCODE_ARRAY8 => (VALUE_TYPE_U8, count.div_ceil(8)),
                    OPCODE_ARRAY32 => (VALUE_TYPE_U32, (count * 4).div_ceil(8)),
                    _ => (VALUE_TYPE_U64, count),
                };
                if at + words > max {
                    return Err(DecodeError::OutOfRange);
                }
                v.ty = ty;
                v.count = count as u32;
                v.data = words_from(at, words);
                if !handler(index, key, &v) {
                    return Ok(());
                }
                at += words;
            }
            _ => return Err(DecodeError::InvalidCommand),
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "nvkv_vectors.rs"]
mod vectors;

#[cfg(test)]
#[path = "nvkv_tests.rs"]
mod tests;
